// Integration check: a RAM-resident program drives MMC5 PRG banking
// through the full Nes loop and reads marker bytes from each 8 KiB bank.
// The ROM has 8 PRG pages (16 banks of 8 KiB); bank N starts with byte N.
// The program runs from RAM (bank switching would map its own code out
// from under the PC); the reset vector lives in the fixed last bank.
use nes_core::Nes;

struct Prog {
    code: Vec<u8>,
}

impl Prog {
    const fn new() -> Self {
        Self { code: Vec::new() }
    }

    fn lda_imm(&mut self, value: u8) {
        self.code.extend([0xA9, value]);
    }

    fn lda_abs(&mut self, addr: u16) {
        let [low, high] = addr.to_le_bytes();
        self.code.extend([0xAD, low, high]);
    }

    fn sta_abs(&mut self, addr: u16) {
        let [low, high] = addr.to_le_bytes();
        self.code.extend([0x8D, low, high]);
    }

    fn lda_imm_sta_abs(&mut self, value: u8, addr: u16) {
        self.lda_imm(value);
        self.sta_abs(addr);
    }

    fn jmp_abs(&mut self, addr: u16) {
        let [low, high] = addr.to_le_bytes();
        self.code.extend([0x4C, low, high]);
    }
}

const PROGRAM_ADDR: u16 = 0x0200;

fn banking_program() -> Prog {
    let mut prog = Prog::new();
    prog.code.extend([0x78, 0xA2, 0xFF, 0x9A]); // sei; ldx #$ff; txs

    // Power-on: PRG mode 3, $5117 = $FF (last bank at $E000-$FFFF).
    prog.lda_abs(0x8000);
    prog.sta_abs(0x10); // expect 0
    prog.lda_abs(0xE000);
    prog.sta_abs(0x11); // expect 15

    // Mode 3: $5114 -> ROM bank 2 at $8000, $5115 -> ROM bank 3 at $A000.
    prog.lda_imm_sta_abs(0x80 | 2, 0x5114);
    prog.lda_abs(0x8000);
    prog.sta_abs(0x12); // expect 2
    prog.lda_imm_sta_abs(0x80 | 3, 0x5115);
    prog.lda_abs(0xA000);
    prog.sta_abs(0x13); // expect 3

    // Mode 0: one 32 KiB $5117 window starting at bank 4.
    prog.lda_imm_sta_abs(0, 0x5100);
    prog.lda_imm_sta_abs(0x80 | 4, 0x5117);
    prog.lda_abs(0x8000);
    prog.sta_abs(0x14); // expect 4
    prog.lda_abs(0xC000);
    prog.sta_abs(0x15); // expect 6

    // Back to mode 3 with $5117 = $FF: last bank at $E000 again.
    prog.lda_imm_sta_abs(3, 0x5100);
    prog.lda_imm_sta_abs(0xFF, 0x5117);
    prog.lda_abs(0xE000);
    prog.sta_abs(0x16); // expect 15

    prog.lda_imm_sta_abs(0x42, 0x19); // done sentinel
    let end = PROGRAM_ADDR + u16::try_from(prog.code.len()).expect("program fits in RAM");
    prog.jmp_abs(end);
    prog
}

fn irq_program() -> (Vec<u8>, Vec<u8>) {
    // Main: enable rendering, compare at scanline 5, enable IRQ, cli, loop.
    let mut main = Prog::new();
    main.code.extend([0xA2, 0xFF, 0x9A]); // ldx #$ff; txs
    main.lda_imm_sta_abs(0x18, 0x2001); // render background + sprites
    main.lda_imm_sta_abs(5, 0x5203);
    main.lda_imm_sta_abs(0x80, 0x5204); // enable scanline IRQ
    main.code.push(0x58); // cli
    let end = PROGRAM_ADDR + u16::try_from(main.code.len()).expect("program fits in RAM");
    main.jmp_abs(end);

    // Handler at $0300: acknowledge via $5204, count, return.
    let handler = vec![0xAD, 0x04, 0x52, 0xE6, 0x20, 0x40];
    (main.code, handler)
}

fn mmc5_rom() -> Vec<u8> {
    let prg_pages = 8u8;
    let mut rom = vec![0u8; 16 + prg_pages as usize * 0x4000];
    rom[0..4].copy_from_slice(b"NES\x1a");
    rom[4] = prg_pages;
    rom[5] = 0; // CHR-RAM
    rom[6] = 0x50; // mapper 5
    for bank in 0..prg_pages as usize * 2 {
        rom[16 + bank * 0x2000] = u8::try_from(bank).expect("bank fits in u8");
    }
    // Vectors in the last bank (mode 3, $5117 = $FF maps it at $E000-$FFFF).
    let last = 16 + 7 * 0x4000;
    rom[last + 0x3FFC] = 0x00;
    rom[last + 0x3FFD] = (PROGRAM_ADDR >> 8) as u8;
    rom[last + 0x3FFE] = 0x00;
    rom[last + 0x3FFF] = 0x03; // IRQ handler at $0300
    rom
}

#[test]
fn mmc5_program_sees_the_banks_it_selects() {
    let mut nes = Nes::from_rom(&mmc5_rom()).expect("test ROM is valid");
    let prog = banking_program();
    for (offset, byte) in prog.code.iter().enumerate() {
        nes.bus.write(
            PROGRAM_ADDR + u16::try_from(offset).expect("program offset fits in u16"),
            *byte,
        );
    }
    for _ in 0..10 {
        nes.run_frame().expect("test ROM runs cleanly");
        if nes.bus.ram[0x19] == 0x42 {
            break;
        }
    }
    assert_eq!(nes.bus.ram[0x19], 0x42, "program did not finish");
    assert_eq!(
        nes.bus.ram[0x10..0x17],
        [0, 15, 2, 3, 4, 6, 15],
        "wrong bank markers"
    );
}

#[test]
fn mmc5_scanline_irq_fires_while_rendering() {
    let mut nes = Nes::from_rom(&mmc5_rom()).expect("test ROM is valid");
    let (main, handler) = irq_program();
    for (offset, byte) in main.iter().enumerate() {
        nes.bus.write(
            PROGRAM_ADDR + u16::try_from(offset).expect("program offset fits in u16"),
            *byte,
        );
    }
    for (offset, byte) in handler.iter().enumerate() {
        nes.bus.write(
            0x0300 + u16::try_from(offset).expect("handler offset fits in u16"),
            *byte,
        );
    }
    for _ in 0..10 {
        nes.run_frame().expect("test ROM runs cleanly");
        if nes.bus.ram[0x20] >= 1 {
            break;
        }
    }
    assert!(nes.bus.ram[0x20] >= 1, "scanline IRQ handler never ran");
}

#[test]
fn cpu_reset_does_not_reset_mmc5_banks() {
    let mut nes = Nes::from_rom(&mmc5_rom()).expect("test ROM is valid");
    nes.bus.write(0x5114, 0x80 | 2); // ROM bank 2 at $8000
    assert_eq!(nes.bus.read(0x8000), 2);
    nes.reset();
    assert_eq!(nes.cpu.pc, PROGRAM_ADDR);
    assert_eq!(nes.bus.read(0x8000), 2);
    assert_eq!(nes.bus.read(0xE000), 15);
}
