// Integration check: a RAM-resident program drives the MMC3 bank
// registers through the full Nes loop and reads marker bytes from each
// 8 KiB PRG bank. The ROM has 8 PRG pages (16 banks); bank N starts
// with byte N, so reading $8000/$A000/$C000/$E000 after a bank select
// reveals which bank is mapped there. The program runs from RAM (bank
// switching would otherwise map its own code out from under the PC);
// the reset vector lives in the fixed last bank.
use nes_core::Nes;
use nes_core::cartridge::Mirroring;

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

    /// Selects MMC3 register `reg` ($8000) and writes `value` to it ($8001).
    fn set_bank(&mut self, reg: u8, value: u8) {
        self.lda_imm_sta_abs(reg, 0x8000);
        self.lda_imm_sta_abs(value, 0x8001);
    }
}

const PROGRAM_ADDR: u16 = 0x0200;

fn banking_program() -> Prog {
    let mut prog = Prog::new();
    prog.code.extend([0x78, 0xA2, 0xFF, 0x9A]); // sei; ldx #$ff; txs

    // Power-on: R6 = R7 = 0, $C000 fixed second-last (14), $E000 last (15).
    prog.lda_abs(0x8000);
    prog.sta_abs(0x10); // expect 0
    prog.lda_abs(0xA000);
    prog.sta_abs(0x11); // expect 0
    prog.lda_abs(0xC000);
    prog.sta_abs(0x12); // expect 14
    prog.lda_abs(0xE000);
    prog.sta_abs(0x13); // expect 15

    // R6 = 2 at $8000, R7 = 3 at $A000; fixed windows unchanged.
    prog.set_bank(6, 2);
    prog.set_bank(7, 3);
    prog.lda_abs(0x8000);
    prog.sta_abs(0x14); // expect 2
    prog.lda_abs(0xA000);
    prog.sta_abs(0x15); // expect 3
    prog.lda_abs(0xC000);
    prog.sta_abs(0x16); // expect 14
    prog.lda_abs(0xE000);
    prog.sta_abs(0x17); // expect 15

    // $8000 bit 6 swaps $8000/$C000: $8000 becomes the fixed second-last
    // bank and $C000 becomes R6.
    prog.lda_imm_sta_abs(0x40, 0x8000);
    prog.lda_abs(0x8000);
    prog.sta_abs(0x18); // expect 14
    prog.lda_abs(0xC000);
    prog.sta_abs(0x19); // expect 2
    prog.lda_abs(0xA000);
    prog.sta_abs(0x1A); // expect 3

    // Leave $A000 with mirroring = vertical, checked by the test host.
    prog.lda_imm_sta_abs(1, 0xA000);

    prog.lda_imm_sta_abs(0x42, 0x1C); // done sentinel
    let end = PROGRAM_ADDR + u16::try_from(prog.code.len()).expect("program fits in RAM");
    prog.jmp_abs(end);
    prog
}

fn irq_program() -> (Vec<u8>, Vec<u8>) {
    // Main: enable rendering, latch 2, reload, enable IRQ, cli, loop.
    let mut main = Prog::new();
    main.code.extend([0xA2, 0xFF, 0x9A]); // ldx #$ff; txs
    main.lda_imm_sta_abs(0x18, 0x2001); // render background + sprites
    main.lda_imm_sta_abs(2, 0xC000);
    main.lda_imm_sta_abs(0, 0xC001); // reload request
    main.lda_imm_sta_abs(0x80, 0xE001); // enable scanline IRQ
    main.code.push(0x58); // cli
    let end = PROGRAM_ADDR + u16::try_from(main.code.len()).expect("program fits in RAM");
    main.jmp_abs(end);

    // Handler at $0300: acknowledge via $E000, count, return.
    // STA $E000; INC $20; RTI
    let handler = vec![0x8D, 0x00, 0xE0, 0xE6, 0x20, 0x40];
    (main.code, handler)
}

fn mmc3_rom() -> Vec<u8> {
    let prg_pages = 8u8;
    let mut rom = vec![0u8; 16 + prg_pages as usize * 0x4000];
    rom[0..4].copy_from_slice(b"NES\x1a");
    rom[4] = prg_pages;
    rom[5] = 0; // CHR-RAM
    rom[6] = 0x40; // mapper 4
    for bank in 0..prg_pages as usize * 2 {
        rom[16 + bank * 0x2000] = u8::try_from(bank).expect("bank fits in u8");
    }
    // Vectors in the last bank (fixed at $E000-$FFFF).
    let last = 16 + 15 * 0x2000;
    rom[last + 0x1FFC] = 0x00;
    rom[last + 0x1FFD] = (PROGRAM_ADDR >> 8) as u8; // reset
    rom[last + 0x1FFE] = 0x00;
    rom[last + 0x1FFF] = 0x03; // IRQ handler at $0300
    rom
}

#[test]
fn mmc3_program_sees_the_banks_it_selects() {
    let mut nes = Nes::from_rom(&mmc3_rom()).expect("test ROM is valid");
    let prog = banking_program();
    for (offset, byte) in prog.code.iter().enumerate() {
        nes.bus.write(
            PROGRAM_ADDR + u16::try_from(offset).expect("program offset fits in u16"),
            *byte,
        );
    }
    for _ in 0..10 {
        nes.run_frame().expect("test ROM runs cleanly");
        if nes.bus.ram[0x1C] == 0x42 {
            break;
        }
    }
    assert_eq!(nes.bus.ram[0x1C], 0x42, "program did not finish");
    assert_eq!(
        nes.bus.ram[0x10..0x1B],
        [0, 0, 14, 15, 2, 3, 14, 15, 14, 2, 3],
        "wrong bank markers"
    );
    assert_eq!(nes.bus.cartridge.mirroring(), Mirroring::Vertical);
}

#[test]
fn mmc3_scanline_irq_fires_while_rendering() {
    let mut nes = Nes::from_rom(&mmc3_rom()).expect("test ROM is valid");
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
fn cpu_reset_does_not_reset_mmc3_banks() {
    let mut nes = Nes::from_rom(&mmc3_rom()).expect("test ROM is valid");
    nes.bus.write(0x8000, 6); // select R6
    nes.bus.write(0x8001, 3);
    assert_eq!(nes.bus.read(0x8000), 3);
    // A CPU reset is not a mapper reset: the vector still comes from the
    // fixed last bank, but the switched bank survives.
    nes.reset();
    assert_eq!(nes.cpu.pc, PROGRAM_ADDR);
    assert_eq!(nes.bus.read(0x8000), 3);
    assert_eq!(nes.bus.read(0xE000), 15);
}
