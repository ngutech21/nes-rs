# Test ROMs

Third-party ROMs are from the community collections at https://github.com/christopherpow/nes-test-roms and https://github.com/perilsensitive/nes_test_roms.
These are test programs, not commercial game ROMs. `rendering.nes` is a purpose-built NROM fixture; its ca65/ld65 source and linker configuration are included alongside it.

- `nestest.nes` — Kevin Horton's CPU test. Automated mode starts at `0xC000`; `nestest.log` is its golden trace.
- `01-implied.nes` — Shay Green (blargg)'s implied-instruction test. This mapper-0 build reports status and text through `$6000`–`$6004`.
- `01-basics.nes` through `16-special.nes` — mapper-0 builds of Blargg's v5 single-instruction tests with `OFFICIAL_ONLY`. `tests/cpu_rom.rs` runs all 16 and checks for passing results.
- `01-vbl_basics.nes` — mapper-0 PPU vblank/NMI test. `tests/ppu_rom.rs` runs it and checks for a passing result.
- `02-vbl_set_time.nes` — mapper-0 dot-level vblank-set and PPUSTATUS suppression test.
- `04-nmi_control.nes` — mapper-0 immediate-NMI control test, including the one-instruction enable timing case.
- `05-nmi_timing.nes` — mapper-0 dot-level NMI instruction-boundary test.
- `rendering.nes` — deterministic NROM scene for background, sprite, scrolling, and priority pixel assertions and golden frame hashes in `tests/ppu_rom.rs`.
- `sprite_hit_basics.nes` — NROM build of Blargg's sprite 0 hit basics test, reporting through `$6000`–`$6003`.
- `sprite_overflow_basics.nes` — NROM build of Blargg's sprite overflow basics test, reporting through `$6000`–`$6003`.
- `1-clocking.nes`, `2-details.nes`, `3-A12_clocking.nes`, `5-MMC3.nes` — mapper-4 builds of Blargg's MMC3 IRQ-counter tests (`mmc3_test_2/rom_singles`), reporting through `$6000`–`$6003`. `tests/mmc3_test_rom.rs` runs all four and checks for passing results. Not included: `4-scanline_timing.nes` (needs fetch-dot A12 timing; rendering still uses the dot-4 scanline approximation) and `6-MMC3_alt.nes` (alternate-chip IRQ semantics; the implementation targets normal MMC3).

Run the existing verification examples from the repository root:

```sh
cargo test --test cpu_rom
cargo run --release --example test_rom -- nes-core/roms/02-implied.nes
cargo run --release --example test_rom -- nes-core/roms/02-vbl_set_time.nes
cargo run --release --example test_rom -- nes-core/roms/05-nmi_timing.nes
cargo run --release --example test_rom -- nes-core/roms/sprite_hit_basics.nes
cargo run --release --example test_rom -- nes-core/roms/sprite_overflow_basics.nes
cargo test --test ppu_rom
```

The bundled ROMs are exercised by `tests/cpu_rom.rs` and `tests/ppu_rom.rs`;
`tests/mmc1_rom.rs`, `tests/mmc5_rom.rs`, and `tests/controller_rom.rs` build
their ROMs in code instead and run under `cargo test --workspace`.

`verify` prints result bytes `$02` and `$03` (zero means success) when execution completes. `test_rom` exits 0 for a pass, 1 for a failure, and 2 for a timeout. `01-implied.nes` (v3) and the v5 images in `tests/cpu_rom.rs` pass; `nestest.nes` remains a diagnostic only — `verify` does not complete it (unsupported opcode), so it is not part of the passing gate. The full Blargg multi-test builds are intentionally not included.

Source files:
- https://github.com/christopherpow/nes-test-roms/blob/master/other/nestest.nes
- https://github.com/christopherpow/nes-test-roms/blob/master/other/nestest.log
- https://github.com/christopherpow/nes-test-roms/blob/master/instr_test-v3/rom_singles/01-implied.nes
- https://github.com/christopherpow/nes-test-roms/blob/master/instr_test-v5/source (official-only single-test sources)
- https://github.com/christopherpow/nes-test-roms/blob/master/ppu_vbl_nmi/rom_singles/01-vbl_basics.nes
- https://github.com/christopherpow/nes-test-roms/blob/master/ppu_vbl_nmi/rom_singles/02-vbl_set_time.nes
- https://github.com/christopherpow/nes-test-roms/blob/master/ppu_vbl_nmi/rom_singles/04-nmi_control.nes
- https://github.com/christopherpow/nes-test-roms/blob/master/ppu_vbl_nmi/rom_singles/05-nmi_timing.nes
- https://github.com/perilsensitive/nes_test_roms/blob/master/ppu_sprite_hit/rom_singles/01-basics.nes
- https://github.com/perilsensitive/nes_test_roms/blob/master/ppu_sprite_overflow/rom_singles/01-basics.nes
- https://github.com/perilsensitive/nes_test_roms/tree/master/mmc3_test_2/rom_singles
