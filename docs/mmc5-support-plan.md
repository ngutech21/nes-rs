# MMC5 (Mapper 5) Support Plan

Status: Phase 1 implemented (banking, registers, nametables, ExRAM CPU access,
scanline IRQ). Phases 2 (ExRAM rendering / vertical split) and 3 (audio) not
started.

## Motivation

`tmp/Street Fighter II NE (DEMO by Parisoft).nes` does not run because it uses
iNES mapper 5 (MMC5) and the core only supports mappers 0 (NROM) and 1 (MMC1):

```sh
cargo run --quiet --bin nes-rs -- "tmp/Street Fighter II NE (DEMO by Parisoft).nes" 1
# could not load ROM: unsupported mapper 5
```

The ROM itself is well-formed: 32 PRG pages (512 KiB) + 64 CHR pages (512 KiB)
+ 16-byte NES 2.0 header = 1,048,592 bytes, exactly the file size. The
rejection happens in `nes-core/src/cartridge.rs:129-131`, before any execution.
This document describes how to add MMC5 support. The SFII ROM lives in the
gitignored `tmp/` directory and must not be committed.

## Shape of the change

MMC5 fits the existing `Mapper` enum pattern (as MMC1 does), but it is not
contained in `cartridge.rs` alone — it also needs bus routing, PPU
nametable/CHR-fetch changes, and IRQ forwarding. Audio is a separable third
phase. No new module is needed (per `AGENTS.md`).

| Area | Current state | MMC5 change |
|---|---|---|
| `nes-core/src/cartridge.rs:24-28` | `Mapper::{Nrom, Mmc1}` | Add `Mapper::Mmc5(Mmc5)` — state only |
| `cartridge.rs:129-171` | Mapper `> 1` rejected; MMC1 size rules | Accept 5; PRG 1–64 pages (16 KiB), CHR 0–128 pages (8 KiB) |
| `nes-core/src/bus.rs:80-115` | `$5000-$5FFF` unmapped; `$6000-$7FFF` → 8 KiB `prg_ram`; `$8000-$FFFF` → `prg_read`/`prg_write` | Route `$5000-$5FFF` to the cartridge; route `$6000-$FFFF` through one banked CPU access |
| `nes-core/src/ppu.rs:312-332` | Nametables via single `Mirroring`; `chr_read(addr)` context-free | Per-nametable `$5105` mapping (CIRAM/ExRAM/fill); CHR fetch needs bg-vs-sprite distinction |
| `nes-core/src/nes.rs:74-77` | IRQ forwarding is APU-only | OR in MMC5 scanline IRQ (`$5204`) |
| `nes-core/src/apu.rs` / `nes-wasm` | 5 channels, samples `[u8; 5]` | Only if MMC5 audio is needed (Phase 3) |

## Design decisions

These are the non-obvious parts; get them right before writing code.

1. **PRG banking must be modulo/masked by ROM size, not shifted blindly.**
   `$5117` powers on as `$FF`; on the SFII demo (512 KiB = 64 × 8 KiB banks)
   that lands on the last bank by luck. On a smaller cart,
   `(reg & 0x7F) * 0x2000` goes out of bounds — the same bug class MMC1 guards
   against at `cartridge.rs:158-170`. Fetch by window size: 8 KiB uses reg
   bits 6–0, 16 KiB ignores bit 0 (CPU A13 supplies it), 32 KiB ignores bits
   0–1. Bit 7 of `$5114-$5116` selects RAM vs ROM; `$5113` is always RAM,
   `$5117` always ROM. Final offset is `% prg.len()` / `% prg_ram.len()`,
   which also handles non-power-of-two sizes.
2. **PRG RAM becomes a `Vec<u8>` sized at load** (128 KiB for mapper 5,
   8 KiB otherwise), replacing the fixed `[u8; 0x2000]` at
   `cartridge.rs:48`. Writes are gated by the protect registers: allowed only
   when `$5102 == %10` and `$5103 == %01`; power-on values (1 and 2) leave RAM
   locked.
3. **CHR banks store 10 bits at write time** (`$5120-$512B` as `u16`, upper
   bits captured from `$5130`), then masked by mode at fetch (8/4/2/1 KiB).
   This sidesteps the per-mode `$5130` append rules. `$5128-$512B` give 8×16
   sprites independent banks, gated on the sprite-size bit and PPUMASK E
   bits — so `Ppu::write_reg` (which already receives `&mut Cartridge`)
   should notify the cartridge of `$2000`/`$2001` writes. `chr_read` has
   exactly one production call site (`ppu.rs:315`), so changing it to
   `chr_read(addr, sprite: bool)` is cheap; `chr_write` can stay as-is
   (writes use normal banks).
4. **Nametables: keep `Mirroring` for NROM/MMC1, add a dispatch for MMC5.**
   `Ppu::read_memory`/`write_memory` for `$2000-$2EFF` call a new
   `cart.nt_read(addr)` / `cart.nt_write(addr, value)` that returns
   `Some(byte)` for MMC5 (per-table CIRAM page, ExRAM, or fill tile/palette)
   and `None` for other mappers. `mirroring()` stays untouched.
5. **Scanline IRQ: dot-4 approximation.** `Bus::clock` (`bus.rs:158-163`)
   currently calls `ppu.advance(3, …)`; step one dot at a time and, when the
   PPU enters dot 4 of a visible/pre-render line while rendering is enabled,
   call `cart.mmc5_scanline()` to advance the `$5203` counter. Hardware
   actually detects scanlines from PPU nametable reads, so this can drift
   when rendering is toggled mid-frame — acceptable for a first cut, flagged
   below. `$5204` reads clear the pending flag and report the in-frame bit;
   also reset the scanline counter on CPU reads of `$FFFA/$FFFB` (vector
   fetch), cheap in `read_inner`.
6. **Reset must not reset the mapper.** `Bus::reset` (`bus.rs:42-54`) already
   leaves the cartridge alone — preserve that, as with MMC1. Power-on state
   (`$5100=3`, `$5117=$FF`, etc.) is set only in `from_ines`; MMC5's hardware
   reset detection (M2-gap) is out of scope.
7. **Skip MMC5A** (`$5207-$520A`, `$5800-$5BFF`): this ROM has submapper 0,
   and no released game depends on those features.

## Phased plan

### Phase 1 — banking + registers

Runs the demo if it uses nothing exotic. Covers:

- `Mmc5` state and load validation.
- PRG modes 0–3 with RAM/ROM bit and protect registers.
- CHR modes 0–3 + `$5128-$512B` + `$5130`.
- `$5100-$5107` configuration, `$5113-$5130` banks, multiplier
  `$5205/$5206`.
- `$5105` nametables + fill mode.
- ExRAM `$5C00-$5FFF` in `$5104` modes `%10` (CPU R/W) and `%11` (CPU R/O).
- Scanline IRQ `$5203/$5204` + `nes.rs` forwarding.

`$5000-$5015` are no-ops and `$5010` reads 0 in this phase.

### Phase 2 — ExRAM rendering features

The trickiest part. Requires a per-scanline fetch counter and a split
scanline counter inside `Ppu::tick`:

- `$5104` modes `%00`/`%01` with rendering-dependent CPU/PPU access (Bus
  passes `ppu.is_rendering()`).
- Extended attributes in `fetch_bg_tile` (per-tile CHR bank + palette from
  ExRAM).
- Vertical split `$5200-$5202` (fetch-count threshold, split scroll counter,
  `$5202` 4 KiB bank).

### Phase 3 — audio (only if tracing shows the demo uses it)

- MMC5 pulses (`$5000-$5007`, no sweep, 240 Hz envelope/length tick) and
  PCM (`$5010/$5011`, including read-mode side effect on `$8000-$BFFF`
  reads).
- Widens `Apu` samples from `[u8; 5]` to 8 channels and reworks `nes-wasm`
  `mix()` accordingly.

## Testing

Mirror `nes-core/tests/mmc1_rom.rs`:

- Marked-bank unit tests for PRG modes, protect bits, and CHR modes.
- A generated ROM with a RAM-resident program that switches `$5114` and
  checks markers.
- An IRQ test with vectors into RAM counting `$5203` interrupts over a few
  frames.

Acceptance check:

```sh
cargo run --bin nes-rs -- "tmp/Street Fighter II NE (DEMO by Parisoft).nes" 60
# exits cleanly, stable hash across runs
just final-check   # fmt + clippy + tests stay green
```

## Risks / unknowns

Unverified until Phase 1 runs, because the demo never executes today:

- Whether the demo uses undocumented opcodes (`cpu.rs:1113-1115` errors on
  them) or Phase 2 features — discoverable only by running it with tracing
  after banking works.
- Dot-4 scanline IRQ vs. hardware's PPU-read detection.
- Whether MMC5 audio is needed.
- Whether the 128 KiB WRAM assumption matches the demo's board (the header
  carries no WRAM size for mapper 5).

Skipped: Phase 2/3 features and the dot-4 accuracy refinement. Phase 1
alone may or may not boot the demo correctly; if the demo uses
split-screen, extended attributes, or MMC5 audio, it will load and run but
render or sound wrong until those phases land.
