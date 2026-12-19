# MMC1 (Mapper 1) Implementation Plan

## Why

`tmp/Tetris (USA).nes` is genuine Tetris: iNES mapper 1 (MMC1), 32 KB PRG + 16 KB
CHR, horizontal mirroring. `Cartridge::from_ines` rejects every mapper ≠ 0, so the
ROM never loads; the web shell swallows the error and shows a black screen. MMC1 is
the first mapper worth building because it unlocks Tetris and ~390 licensed titles
(Zelda, Mega Man 2, Dr. Mario, …). MMC1 has **no IRQ counter**, so no interrupt work
is needed.

Spec source: https://www.nesdev.org/wiki/MMC1 (register map below is from it — the
commonly repeated "$A000 = PRG bank" is wrong).

## Scope

In: standard SxROM MMC1 — serial control register, 16 KB/32 KB PRG banking with all
four modes, 8 KB/4 KB CHR banking, CHR-RAM, H/V/one-screen mirroring, optional 8 KB
PRG-RAM, reset write.

Out (explicitly deferred): MMC1 IRQ (doesn't exist), board variants that repurpose
CHR bits (SNROM/SOROM/SXROM/SZROM/2ME-EEPROM, 512 KB PRG, >8 KB PRG-RAM), mappers
105/155, NES 2.0 submappers, consecutive-cycle write-ignore (only Bill & Ted's and
Shinsenden need it — revisit if a target game requires), every other mapper.

## Hardware summary

One 5-bit serial shift register is shared by all four registers at $8000-$FFFF.
Each write with bit 7 clear shifts in bit 0 (LSB first). On the **fifth** write the
shifted bits + the fifth write's bit 0 are copied to the register selected by address
bits 14/13, and the shift register clears. A write with bit 7 set clears the shift
register and ORs `$0C` into Control (locks last PRG bank at $C000-$FFFF); CHR mode and
mirroring are untouched.

| Range | Register | Bits |
| --- | --- | --- |
| $8000-$9FFF | Control | 0-1 nametable arrangement, 2-3 PRG mode, 4 CHR mode |
| $A000-$BFFF | CHR bank 0 | 0-4: 4 KB/8 KB bank at PPU $0000 (low bit ignored in 8 KB mode) |
| $C000-$DFFF | CHR bank 1 | 0-4: 4 KB bank at PPU $1000 (ignored in 8 KB mode) |
| $E000-$FFFF | PRG bank | 0-4: 16 KB bank; bit 4 = PRG-RAM disable (MMC1B) |

Control register after five shifts:

| Bits | Meaning |
| --- | --- |
| 0-1 | Nametable arrangement: 0 = one-screen A, 1 = one-screen B, 2 = "vertical mirroring" (side-by-side), 3 = "horizontal mirroring" (stacked) |
| 2-3 | PRG mode: 0/1 = switch 32 KB at $8000 (low bank bit ignored), 2 = fix first at $8000 + switch $C000, 3 = fix last at $C000 + switch $8000 |
| 4 | CHR mode: 0 = switch 8 KB pairs, 1 = switch two 4 KB banks |

PRG-RAM (MMC1B bit 4 of $E000) and the SNROM disable bit are **not emulated**: the
wiki calls the disable "not strictly required for compatible emulation", two games
rely on RAM always being enabled (MMC1A behavior), and the 8 KB window is already
wired in the bus.

## Design decisions

1. **State lives in `cartridge.rs`** as a private `Mmc1` struct behind a mapper
   enum on `Cartridge`. PLAN.md already assigns "mapper behavior" to `Cartridge`;
   AGENTS.md says avoid new modules without a concrete use. Split to `mmc1.rs`
   later only if the file gets unwieldy.
2. **`Mirroring` grows `OneScreenA` / `OneScreenB`** (nesdev terms): all four
   nametable slots show NT0 (A) or NT1 (B). Mapping to the existing enum, verified
   against `ppu.rs::nametable_index` (`table` = ($2000..)/0x400):
   - arrangement 0 → `OneScreenA` (always index 0), 1 → `OneScreenB` (always 1)
   - arrangement 2 → `Mirroring::Vertical` (repo name follows the iNES flag; physics
     = side-by-side = `table & 1`) — **matches Tetris's header**
   - arrangement 3 → `Mirroring::Horizontal` (`table >> 1`)
   - MMC1 cannot do four-screen; a four-screen header flag on mapper 1 is meaningless.
3. **Power-on / reset state: Control = $0C, all banks 0.** Wiki: MMC1 "reliably
   powers on" with PRG mode 3 (last bank fixed at $C000-$FFFF) — that is exactly why
   Tetris's reset vector sits at $FF00 (inside the fixed last bank) and its BRK sled
   lands at $804A (switchable bank 0). `Nes::reset()` does **not** clear mapper
   state (a CPU reset is not a mapper reset on hardware); `load_rom` builds a fresh
   cartridge, which resets it.
4. **32 KB PRG ⇒ unbanked (SEROM rule).** The only mapper-1 boards with 32 KB PRG
   (SEROM/SHROM/SH1ROM, e.g. Dr. Mario) wire PRG A14 straight to the edge connector,
   so $E000 must be a no-op. Detect via `prg_pages == 2` and ignore PRG bank writes
   (modes 0/1 already degenerate to this; modes 2/3 must not switch).
5. **Bank wrapping by address lines, not clamping**: `bank & (banks - 1)` after the
   mode-specific low-bit masking — PRG/CHR sizes are powers of two.
6. **`prg_write` stops being a no-op `const fn`; `mirroring()` stops being `const`.**
   No bus or PPU plumbing changes: all MMC1 registers live in $8000-$FFFF, which the
   bus already routes to `cartridge.prg_write`, and CHR/nametable reads already go
   through `chr_read`/`mirroring()`.

## Changes by file

### `nes-core/src/cartridge.rs` (bulk of the work)

- Header: accept mapper 1 (parse like today); require ≥ 2 PRG pages (MMC1 needs
  32 KB); keep rejecting mappers ≥ 2 and NROM-only size limits move behind the
  mapper match (NROM keeps 1/2 PRG pages, ≤ 1 CHR page).
- `Mmc1 { shift: u8, shift_count: u8, control: u8, chr0: u8, chr1: u8, prg_bank: u8 }`
  plus the mapper enum; `Cartridge::empty()` stays NROM.
- `prg_write(addr, value)`: bit 7 set → clear shift register, `control |= 0x0C`
  (any address in $8000-$FFFF); else shift in bit 0, and on the fifth write latch
  into the register chosen by bits 14/13. PRG bank writes no-op when 32 KB (rule 4).
- `prg_read(addr)`: window per PRG mode (32 KB switch / fix-first / fix-last),
  SEROM flat. Reads in the register ranges return PRG bytes, as on hardware.
- `chr_read(addr)`: 8 KB mode → `((bank0 >> 1) % chr_banks8) * 0x2000 + (addr &
  0x1FFF)`; 4 KB mode → chr0/chr1 select $0000/$1000 4 KB pages; CHR-RAM stays flat.
- `mirroring()`: from control bits 0-1 per the mapping table.

### `nes-core/src/ppu.rs`

- `nametable_index`: two new match arms (`OneScreenA` → 0, `OneScreenB` → 1).

### Tests (generated data, per repo convention)

- `cartridge.rs` unit tests: mapper-1 header acceptance/rejection (incl. the
  Tetris shape and CHR-RAM); five-write latch per register; shift register shared
  across addresses (fifth write's address picks the destination); bit-7 reset clears
  a partial shift and ORs $0C; all four PRG modes incl. 32 KB low-bit ignore and the
  SEROM no-op; bank wrapping; 8 KB vs 4 KB CHR banking; arrangement → `Mirroring`
  mapping; PRG-RAM window unaffected.
- **Fix `rejects_other_mappers`: it currently uses `flags6 = 0x10`, which is
  mapper 1 — switch it to a genuinely unsupported mapper (e.g. `0x20`).**
- New `nes-core/tests/mmc1_rom.rs` integration ROM (same generated-ROM pattern as
  `controller_rom.rs`): program writes control/bank registers, reads marker bytes
  from each PRG bank, stores results in zero page; assert through `Nes::run_frame()`.
- PPU: extend the mirroring unit test with the two one-screen modes.

### Docs

- `AGENTS.md`: mapper line ("accepts iNES mapper 0/NROM only") → 0 and 1.
- `PLAN.md`: phase 5 status + verification counts; pointer to this plan.
- `README.md` supported-ROMs section if it mentions mapper 0 only.

## Verification

1. `just final-check` (fmt, Clippy, all tests).
2. Headless: `cargo run --bin nes-rs -- "tmp/Tetris (USA).nes" 120` — frames must
   advance with changing, non-blank hashes (today: `unsupported mapper 1`).
3. `cargo run --example dump_frame -- "tmp/Tetris (USA).nes" /tmp/tetris.ppm 60` and
   eyeball the title screen. The ROM cannot be committed (copyright) — manual step.
4. `just build-web && just test-web`, then load Tetris in the browser shell.
5. Regression spot-check: SMB and the Blargg ROMs still pass (they exercise the
   NROM path that `rejects_other_mappers` currently fakes as mapper 1).

## Risks / open questions

- **Mirroring naming is treacherous** (iNES "vertical" = MMC1 arrangement 2 = repo
  `Vertical` = side-by-side). The unit test pins the mapping; don't trust intuition.
- Consecutive-cycle writes (RMW `INC $8000`-style resets) are not emulated; known
  to break Bill & Ted's and Shinsenden only. Tetris uses discrete `STA` chains.
- Power-on bank 0 / mode 3 is an emulator convention for undefined hardware state;
  if a game misbehaves at boot, revisit against the wiki forum threads.
- 512 KB PRG boards (SUROM/SXROM) will be rejected with a size error, not silently
  mistranslated — make the error message say so.