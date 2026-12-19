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

`verify` prints result bytes `$02` and `$03` (zero means success) when execution completes. Strict stepping rejects undocumented opcodes; the original bundled `nestest.nes` and `01-implied.nes` runs still reach such opcodes (`0x04` at `$C6BD` and `0x1A` at `$03A0`, respectively), so they are diagnostics rather than passing CPU validation. The v5 images above are assembled with `OFFICIAL_ONLY` and avoid those deferred opcodes. `test_rom` exits 0 for a pass, 1 for a failure, and 2 for a timeout. The full Blargg multi-test builds checked here use mapper 1, and `all_instrs.nes` also requires undocumented opcodes, so they are intentionally not included.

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
