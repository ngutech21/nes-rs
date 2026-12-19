// Integration check: a game-style program polls the controller through the
// full Nes loop (strobe $4016, read it eight times) and stores the result.
use nes_core::Nes;
use nes_core::input::Buttons;

fn controller_rom() -> Vec<u8> {
    let mut rom = vec![0u8; 16 + 16 * 1024 + 8 * 1024];
    rom[0..4].copy_from_slice(b"NES\x1a");
    rom[4] = 1; // 16 KiB PRG
    rom[5] = 1; // 8 KiB CHR
    // sei; ldx #$ff; txs; lda #$00; sta $00; lda #$01; sta $4016; lda #$00; sta $4016
    let program: &[u8] = &[
        0x78, 0xa2, 0xff, 0x9a, 0xa9, 0x00, 0x85, 0x00, 0xa9, 0x01, 0x8d, 0x16, 0x40, 0xa9, 0x00,
        0x8d, 0x16, 0x40, 0xa2, 0x08,
        // loop at 0x8014: lda $4016; lsr; ror $00; dex; bne loop
        0xad, 0x16, 0x40, 0x4a, 0x66, 0x00, 0xca, 0xd0, 0xf7,
        // lda $00; sta $02; jmp self (0x8022)
        0xad, 0x00, 0x00, 0x85, 0x02, 0x4c, 0x22, 0x80,
    ];
    rom[16..16 + program.len()].copy_from_slice(program);
    rom[16 + 0x3ffc] = 0x00; // reset vector -> $8000
    rom[16 + 0x3ffd] = 0x80;
    rom
}

fn poll_controller(buttons: Buttons) -> u8 {
    let mut nes = Nes::from_rom(&controller_rom()).expect("test ROM is valid");
    nes.set_controller(0, buttons);
    // Run until the polling program has stored its result.
    for _ in 0..10 {
        nes.run_frame().expect("test ROM runs cleanly");
        if nes.bus.ram[0x02] != 0 || buttons == Buttons::default() {
            break;
        }
    }
    nes.bus.ram[0x02]
}

#[test]
fn game_polling_sees_controller_buttons() {
    // Read order is A, B, select, start, up, down, left, right; the program
    // rotates them into $00, so bit 0 holds the first read (A) and bit 7 the
    // last (right).
    let cases = [
        (Buttons::A, 0b0000_0001),
        (Buttons::B, 0b0000_0010),
        (Buttons::SELECT, 0b0000_0100),
        (Buttons::START, 0b0000_1000),
        (Buttons::UP, 0b0001_0000),
        (Buttons::DOWN, 0b0010_0000),
        (Buttons::LEFT, 0b0100_0000),
        (Buttons::RIGHT, 0b1000_0000),
        (Buttons::RIGHT | Buttons::A, 0b1000_0001),
        (
            Buttons::UP | Buttons::DOWN | Buttons::LEFT | Buttons::RIGHT,
            0b1111_0000,
        ),
        (Buttons::default(), 0),
    ];
    for (buttons, expected) in cases {
        assert_eq!(
            poll_controller(buttons),
            expected,
            "wrong bits for {buttons:?}"
        );
    }
}
