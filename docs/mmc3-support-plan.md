# MMC3 (Mapper 4) Support Plan

Status: Phases 1 and 2 implemented (banking, mirroring, and
fetch-dot A12 IRQ timing; all five Blargg `mmc3_test_2` ROMs pass,
including `4-scanline_timing`). Phase 3 (chip/board variants) is
deferred until a target ROM shows it is needed.

## Motivation

`tmp/Indivisible.nes` does not run because it uses iNES mapper 4 (MMC3)
and the core only supports mappers 0 (NROM), 1 (MMC1), and 5 (MMC5):

```sh
cargo run --quiet --bin nes-rs -- tmp/Indivisible.nes 1
# could not load ROM: unsupported mapper 4
```

The ROM itself is well-formed: 8 PRG pages (128 KiB) + 16 CHR pages
(128 KiB) + 16-byte plain iNES header = 262,160 bytes, exactly the file
size. It is not NES 2.0 (`flags7 = 0x00`), so the header carries no
submapper or board information — the board is assumed to be a standard
MMC3, an assumption only running it can confirm. Its reset vector,
`$E84B`, lives in the fixed last 8 KiB window (`$E000-$FFFF`), so the
deterministic power-on state chosen in decision 6 does not break the
reset fetch. The rejection happens in `nes-core/src/cartridge.rs:259-261`,
before any execution. The ROM lives in the gitignored `tmp/` directory
and must not be committed.

Primary source: NESDev wiki, "MMC3"
(<https://www.nesdev.org/wiki/MMC3>), plus "Programming MMC3",
"INES Mapper 004", and goroh's `mmc3.txt`, linked from the same page.
None of these are vendored, consistent with how `nes-core/roms/README.md`
links test-ROM sources instead of copying documentation.

## Shape of the change

MMC3 fits the existing `Mapper` enum pattern (as MMC1 and MMC5 do), but
it is not contained in `cartridge.rs` alone — it also needs the
`Bus::clock` scanline hook and IRQ forwarding in `Nes::step`. No PPU
signature change is needed for Phase 1, and no new module is needed (per
`AGENTS.md`).

| Area | Current state | MMC3 change |
|---|---|---|
| `nes-core/src/cartridge.rs:88-92` | `Mapper::{Nrom, Mmc1, Mmc5}` | Add `Mapper::Mmc3(Mmc3)` — state only |
| `cartridge.rs:165-228` | `validate_sizes` for 0/1/5 | Accept 4; PRG 1–32 pages (16 KiB), CHR 0–32 pages (8 KiB) |
| `cartridge.rs:289-302` | Power-on state for 0/1/5 | `Mapper::Mmc3(Mmc3::power_on())` |
| `cartridge.rs:317-360` | `prg_read` for 0/1/5 | MMC3 arm: 8 KiB switchable + fixed last/second-last banks |
| `cartridge.rs:467-504` | `prg_write` dispatches MMC5, then MMC1 only | Dispatch on mapper; MMC3 arm decodes even/odd `$8000-$FFFF` register pairs |
| `cartridge.rs:581-599` | `chr_read`/`chr_write` for 0/1/5 | MMC3 arm via a new `mmc3_chr_index`; `sprite` param ignored |
| `cartridge.rs:602-615` | `mirroring()` from header/MMC1 control | MMC3 arm from the `$A000` bit |
| `cartridge.rs:620-643` | `$6000-$7FFF` fixed 8 KiB RAM for non-MMC5 | Unchanged — already correct for MMC3 (see decision 2) |
| `nes-core/src/bus.rs:169-202` | Dot-at-a-time clock; MMC5 dot-4 hook at 181-191 | Add a parallel `mmc3_scanline()` call at the same dot |
| `nes-core/src/nes.rs:76` | IRQ forwarding: APU or MMC5 | OR in `mmc3_irq_asserted()` |
| `README.md` / `nes-wasm/src/lib.rs:36` | "mappers 0, 1, and 5" | Add mapper 4 (Phase 1 checklist) |

## Register map (Phase 1)

All registers are write-only, selected by the even/odd address bit in
each `$8000-$9FFF`, `$A000-$BFFF`, `$C000-$DFFF`, `$E000-$FFFF` pair.

- `$8000` (even): bank select — bits 0–2 choose register R0–R7, bit 6
  swaps the PRG windows at `$8000-$9FFF` and `$C000-$DFFF`, bit 7 inverts
  the CHR A12 mapping. Bits 3–5 ignored.
- `$8001` (odd): bank data for the last-selected register. R6/R7 ignore
  the top two bits (6-bit banks); R0/R1 ignore the low bit (even banks
  only, in 1 KiB units).
- `$A000` (even): bit 0 = nametable arrangement (0 horizontal, 1 vertical).
- `$A001` (odd): PRG RAM protect — **skipped** (decision 2).
- `$C000` (even): IRQ latch (reload value).
- `$C001` (odd): IRQ reload request.
- `$E000` (even): IRQ disable + acknowledge.
- `$E001` (odd): IRQ enable.

Windows: `$8000-$9FFF` and `$C000-$DFFF` are 8 KiB switchable (R6, or
fixed second-last bank depending on the `$8000` bit 6), `$A000-$BFFF` is
8 KiB switchable (R7), `$E000-$FFFF` is fixed to the last bank.
PPU `$0000-$07FF`/`$0800-$0FFF` are 2 KiB (R0/R1) and `$1000-$1FFF` is
four 1 KiB banks (R2–R5); bit 7 of `$8000` swaps the 2 KiB and 1 KiB
groups between `$0000` and `$1000`. CHR-RAM carts (`chr_pages == 0`)
use the same index math over the 8 KiB buffer, so `chr_write` must go
through the same helper.

## Design decisions

These are the non-obvious parts; get them right before writing code.

1. **Bank math masks by hardware width, then by actual ROM size.**
   Switchable PRG bank is `(reg & 0x3F) % (prg.len() / 0x2000)`;
   fixed banks are `bank_count - 1` (last) and `bank_count - 2`
   (second-last), which is safe because `validate_sizes` requires at
   least 1 PRG page (2 banks). CHR bank is the 1 KiB register value
   (R0/R1 cleared of the low bit first) modulo `chr.len() / 0x400`.
   This follows the MMC5 modulo approach and cannot index out of
   bounds on non-power-of-two carts; romhacks that abuse the top two
   bits of R6/R7 to exceed 512 KiB are not supported.
2. **PRG RAM needs no new state in Phase 1.** The spec's 8 KiB
   `$6000-$7FFF` window is exactly what `prg_ram_read`/`prg_ram_write`
   already do for non-MMC5 mappers, so the existing fallback arms
   cover it. `$A001` write-protect/chip-enable is skipped: RAM stays
   always writable and reads always return RAM, matching the many
   mapper-4 implementations that omit protect to stay MMC6-compatible.
   The cost is no open-bus behaviour when RAM is "disabled".
3. **Mirroring comes from `$A000`, not the header.** `mirroring()`
   returns Horizontal/Vertical from the stored bit for MMC3. The
   header four-screen bit is ignored for mapper 4 (this ROM's bit is
   0, and 4-screen CIRAM is not modelled for any mapper anyway).
4. **IRQ is a once-per-scanline approximation, like MMC5's dot-4 hook.**
   Hardware clocks the counter on the filtered PPU A12 rising edge,
   which depends on which pattern table background vs. sprites use,
   on 8×16 sprite fetches, and on `$2006`/`$2007` accesses in vblank.
   The current PPU has no A12 signal to hook: `read_memory` takes
   `&Cartridge` (immutable, `ppu.rs:330`) and sprite patterns are
   fetched in bulk at dot 257 (`ppu.rs:743`). Phase 1 therefore ticks
   the counter once per visible/pre-render scanline from the existing
   `Bus::clock` dot-4 site (`bus.rs:184-191`) whenever
   `ppu.is_rendering()`, and does not touch the counter when rendering
   is off (unlike `mmc5_clear_frame`). Tick count per frame is right;
   the IRQ fires up to ~256 dots earlier than hardware. This is a
   `shortcut:` — upgrade path is Phase 2.
5. **Submapper 0 ("new") IRQ behaviour.** With no submapper in the
   header, pick the behaviour of NES 2.0 submapper 0: on a tick, if
   `reload_pending` or `counter == 0`, reload `counter` from the latch
   and clear `reload_pending`; otherwise decrement. If the resulting
   counter is 0 and IRQs are enabled, assert pending. So `$C000 = 0`
   fires every scanline, and a reload to a non-zero latch does not
   fire. `$C001` clears the counter immediately and sets
   `reload_pending` (the revision-specific OR-`$F0`/`$FF`/`$80` masks
   and the reload-flag glitch are Phase 3). `$E000` clears pending and
   disables; `$E001` only sets enabled and never synthesises an IRQ
   from a stale counter. `mmc3_irq_asserted()` is
   `pending && enabled`, polled in `Nes::step` exactly like MMC5's.
6. **Deterministic power-on state, set only in `from_ines`.** All
   registers zero, counter/latch 0, IRQ disabled. Hardware leaves R6,
   R7, and `$8000` unspecified, but `$E000-$FFFF` is fixed regardless,
   so reset works and code that initialises banks before leaving
   `$E000-$FFFF` (as the spec requires) behaves the same.
7. **Reset must not reset the mapper.** `Bus::reset` (`bus.rs:42-54`)
   already leaves the cartridge alone — preserve that, as with MMC1
   and MMC5. A CPU reset does not reset MMC3 banks.
8. **Skip variants in Phase 1.** MMC6 (different `$A001`, 4 KiB RAM),
   TQROM (mapper 119, CHR ROM/RAM mix), TKSROM/TLSROM (mapper 118,
   VRAM-address wiring), pirate variants, and the NES 2.0 submappers
   (0 vs. 4) are all out of scope; `from_ines` accepts mapper 4 from
   any source and applies submapper-0 behaviour. `prg_ram` sizing
   needs no change: the `else { 0x2000 }` arm at `cartridge.rs:308`
   already gives MMC3 its 8 KiB.

## Phased plan

### Phase 1 — banking + mirroring + IRQ approximation

Runs `tmp/Indivisible.nes` if it uses canonical pattern tables
(background `$0000`, sprites `$1000`) and nothing exotic. Covers:

- `Mmc3` state (`Clone, Copy, Debug`, like `Mmc1`) and
  `Mmc3::power_on()`; load validation for mapper 4.
- `prg_read`: R6/R7 windows, bit-6 PRG swap, fixed last/second-last.
- `prg_write` dispatch: `$8000`/`$8001` bank select/data, `$A000`
  mirroring; `$A001`/`$C000`/`$C001`/`$E000`/`$E001` handled in the
  same dispatch (no `$5000-$5FFF` routing needed).
- `chr_read`/`chr_write` via `mmc3_chr_index`, including the bit-7
  inversion and R0/R1 even-bank rule.
- `mirroring()` from the `$A000` bit.
- `mmc3_scanline()` / `mmc3_irq_asserted()` wired into `Bus::clock`
  and `Nes::step`.
- Docs: README mapper list/limitations and the `nes-wasm` doc comment
  mention mapper 4; this plan's status line is updated.

### Phase 2 — accurate A12 IRQ (done)

`Ppu::a12_level` models the address-bus A12 level for the dot being
ticked from the fetch schedule (nametable/attribute fetches low,
pattern high fetch follows the pattern table; sprite slots get their
A12 class from `fetch_sprite_patterns` at dot 257, including the
$FF dummy slots). `Bus::clock` drains it once per dot into
`Cartridge::mmc3_a12_sample`, which clocks the counter on a rising
edge only after a ≥7-dot low run (three M2 falling edges; 4-dot
nametable/attribute runs and 6-dot sprite-slot garbage runs never
qualify). The dot-4 `mmc3_scanline` fallback and the `$2006`/`$2007`
edge hook were removed — register accesses clock through `v`'s A12
bit on subsequent dots. Sprite pattern *data* is still fetched in
bulk at dot 257; only its A12 class is per-slot. `4-scanline_timing`
is promoted into `tests/mmc3_test_rom.rs`.

### Phase 3 — chip/board variants (only if a target ROM needs one)

- Submapper 4 / NEC revision: single IRQ at `$C000 = 0`, revision-
  specific `$C001` OR-mask, and the reload-flag glitch.
- `$A001` PRG RAM protect, including open-bus reads when RAM is
  disabled.
- MMC6 (mapper 4, NES 2.0 submapper 1) and board variants 118/119.

## Testing

Mirror `nes-core/tests/mmc1_rom.rs` and `nes-core/tests/mmc5_rom.rs`:
generated ROMs in code, no external fixture needed for the gate.

- Unit tests in `cartridge.rs` (marked-bank helpers: 8 KiB PRG bank
  *N* starts with byte *N*; 1 KiB CHR page *P* starts with byte *P*):
  header shapes (target 8/16 shape OK, 33 PRG or CHR pages rejected),
  power-on banks and mirroring, bit-6 PRG swap, bit-7 CHR inversion,
  R0/R1 low-bit and R6/R7 top-bits ignored, `$A000` mirroring toggle,
  and `mmc3_scanline` directly: reload at latch + 1 lines, `$C000 = 0`
  fires every tick, `$C001` reloads on the next tick instead of
  decrementing, `$E000` acknowledges.
- Integration tests in `nes-core/tests/mmc3_rom.rs`: a RAM-resident
  program switches R6/R7, reads markers from each bank, and toggles
  mirroring (asserted via `nes.bus.cartridge.mirroring()`); an IRQ
  test with rendering enabled, a latch value, and a handler at `$0300`
  that writes `$E000` to acknowledge and counts in RAM; and a
  CPU-reset-does-not-reset-banks test.
- Blargg's `mmc3_irq_tests` (linked from the NESDev MMC3 page) are
  promoted into `nes-core/roms/`; `tests/mmc3_test_rom.rs` runs all
  five `rom_singles` ROMs, including `4-scanline_timing` (Phase 2).

Acceptance check:

```sh
cargo run --release --bin nes-rs -- tmp/Indivisible.nes 60
# exits cleanly; run twice, frame hashes identical
just final-check   # fmt + clippy + tests stay green
```

## Risks / unknowns

Unverified until Phase 1 runs, because `tmp/Indivisible.nes` never
executes today:

- Whether the ROM uses undocumented opcodes the CPU rejects, or
  depends on exact A12 IRQ timing (swapped pattern tables, 8×16
  sprites, `$2006`/`$2007` in vblank) — discoverable only by running
  it with tracing after banking works.
- Whether the board is a standard MMC3 (the header cannot say), and
  whether it uses `$A001` protect or `$6000-$7FFF` RAM at all.
- Whether the dot-4 IRQ approximation holds for its scanline effects.

Skipped: Phase 3 variants and `$A001` protect. If a target ROM uses
an exotic IRQ behaviour or a variant board, it will load and run but
misbehave on RAM protect or alternate IRQ semantics until Phase 3
lands.
