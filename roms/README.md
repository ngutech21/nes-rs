# Test ROMs

Downloaded from the community collection at https://github.com/christopherpow/nes-test-roms.
These are test programs, not commercial game ROMs.

- `nestest.nes` — Kevin Horton's CPU test. Automated mode starts at `0xC000`; `nestest.log` is its golden trace.
- `01-implied.nes` — Shay Green (blargg)'s implied-instruction test. This mapper-0 build reports status and text through `$6000`–`$6004`.
- `01-vbl_basics.nes` — mapper-0 PPU vblank/NMI test. `tests/ppu_rom.rs` runs it and checks for a passing result.
- `04-nmi_control.nes` — mapper-0 immediate-NMI control test, including the one-instruction enable timing case.

Run the existing verification examples from the repository root:

```sh
cargo run --example verify -- roms/nestest.nes
cargo run --release --example test_rom -- roms/01-implied.nes
cargo test --test ppu_rom
```

`verify` prints result bytes `$02` and `$03` (zero means success) when execution completes. Strict stepping rejects undocumented opcodes; the bundled `nestest.nes` and `01-implied.nes` runs currently reach such opcodes (`0x04` at `$C6BD` and `0x1A` at `$03A0`, respectively), so their verification examples report an error instead of a final result. `test_rom` exits 0 for a pass, 1 for a failure, and 2 for a timeout. The full Blargg multi-test builds checked here use mapper 1, and `all_instrs.nes` also requires undocumented opcodes, so they are intentionally not included.

Source files:
- https://github.com/christopherpow/nes-test-roms/blob/master/other/nestest.nes
- https://github.com/christopherpow/nes-test-roms/blob/master/other/nestest.log
- https://github.com/christopherpow/nes-test-roms/blob/master/instr_test-v3/rom_singles/01-implied.nes
- https://github.com/christopherpow/nes-test-roms/blob/master/ppu_vbl_nmi/rom_singles/01-vbl_basics.nes
- https://github.com/christopherpow/nes-test-roms/blob/master/ppu_vbl_nmi/rom_singles/04-nmi_control.nes
