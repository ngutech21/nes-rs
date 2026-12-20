// Integration check: a game-style program drives the MMC1 serial registers
// through the full Nes loop and reads marker bytes from each PRG bank. The
// ROM has 8 PRG pages; page N starts with byte N, so reading $8000/$C000
// after a bank select reveals which bank is mapped there. The program runs
// from RAM (bank switching would otherwise map its own code out from under
// the PC); the reset vector still lives in the fixed last bank.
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

    fn jmp_abs(&mut self, addr: u16) {
        let [low, high] = addr.to_le_bytes();
        self.code.extend([0x4C, low, high]);
    }

    /// Five LSB-first writes to $E000 latch the PRG bank register.
    fn set_prg_bank(&mut self, value: u8) {
        for i in 0..5 {
            self.lda_imm((value >> i) & 1);
            self.sta_abs(0xE000);
        }
    }

    /// Five LSB-first writes to $8000 latch the Control register.
    fn set_control(&mut self, value: u8) {
        for i in 0..5 {
            self.lda_imm((value >> i) & 1);
            self.sta_abs(0x8000);
        }
    }
}

const PROGRAM_ADDR: u16 = 0x0200;

fn mmc1_program() -> Prog {
    let mut prog = Prog::new();
    prog.code.extend([0x78, 0xA2, 0xFF, 0x9A]); // sei; ldx #$ff; txs

    // Reset state: Control = $0C (mode 3, last bank fixed at $C000), banks 0.
    prog.lda_abs(0xC000);
    prog.sta_abs(0x10); // expect 7
    prog.lda_abs(0x8000);
    prog.sta_abs(0x11); // expect 0

    // Mode 3: switch $8000 to bank 3; $C000 stays on the last bank.
    prog.set_prg_bank(3);
    prog.lda_abs(0x8000);
    prog.sta_abs(0x12); // expect 3
    prog.lda_abs(0xC000);
    prog.sta_abs(0x13); // expect 7

    // A partial shift followed by a bit-7 reset write must be discarded:
    // the next latch is exactly 5, not 3 | 5.
    for i in 0..3 {
        prog.lda_imm((7 >> i) & 1);
        prog.sta_abs(0xE000);
    }
    prog.lda_imm(0x80);
    prog.sta_abs(0xE000);
    prog.set_prg_bank(5);
    prog.lda_abs(0x8000);
    prog.sta_abs(0x14); // expect 5

    // Mode 2: first bank fixed at $8000, bank register switches $C000.
    prog.set_control(0x08);
    prog.lda_abs(0x8000);
    prog.sta_abs(0x15); // expect 0
    prog.lda_abs(0xC000);
    prog.sta_abs(0x16); // expect 5

    // Mode 0: 32 KB switch with the low bank bit ignored (5 → pair 4-5).
    prog.set_control(0x00);
    prog.lda_abs(0x8000);
    prog.sta_abs(0x17); // expect 4
    prog.lda_abs(0xC000);
    prog.sta_abs(0x18); // expect 5

    prog.lda_imm(0x42);
    prog.sta_abs(0x19); // done sentinel
    let end = PROGRAM_ADDR + u16::try_from(prog.code.len()).expect("program fits in RAM");
    prog.jmp_abs(end);
    prog
}

fn mmc1_rom() -> Vec<u8> {
    let prg_pages = 8u8;
    let mut rom = vec![0u8; 16 + prg_pages as usize * 0x4000];
    rom[0..4].copy_from_slice(b"NES\x1a");
    rom[4] = prg_pages;
    rom[5] = 0; // CHR-RAM
    rom[6] = 0x10; // mapper 1
    for page in 0..prg_pages {
        rom[16 + page as usize * 0x4000] = page;
    }
    // Reset vector lives in the fixed last bank (mode 3 reads $FFFC from bank 7).
    rom[16 + 7 * 0x4000 + 0x3FFC] = 0x00;
    rom[16 + 7 * 0x4000 + 0x3FFD] = (PROGRAM_ADDR >> 8) as u8;
    rom
}

#[test]
fn cpu_reset_does_not_reset_mmc1_banks() {
    let mut nes = Nes::from_rom(&mmc1_rom()).expect("test ROM is valid");
    // Switch the $8000 window to bank 3 (mode 3, the power-on state).
    for i in 0..5 {
        nes.bus.write(0xE000, (3 >> i) & 1);
    }
    assert_eq!(nes.bus.read(0x8000), 3);
    // A CPU reset is not a mapper reset: the vector still comes from the
    // fixed last bank, but the switched bank survives.
    nes.reset();
    assert_eq!(nes.cpu.pc, PROGRAM_ADDR);
    assert_eq!(nes.bus.read(0x8000), 3);
    assert_eq!(nes.bus.read(0xC000), 7);
}

#[test]
fn mmc1_program_sees_the_banks_it_selects() {
    let mut nes = Nes::from_rom(&mmc1_rom()).expect("test ROM is valid");
    let prog = mmc1_program();
    for (offset, byte) in prog.code.iter().enumerate() {
        nes.bus.write(
            PROGRAM_ADDR + u16::try_from(offset).expect("program offset fits in u16"),
            *byte,
        );
    }
    // Run until the program has stored its sentinel.
    for _ in 0..10 {
        nes.run_frame().expect("test ROM runs cleanly");
        if nes.bus.ram[0x19] == 0x42 {
            break;
        }
    }
    assert_eq!(nes.bus.ram[0x19], 0x42, "program did not finish");
    assert_eq!(
        nes.bus.ram[0x10..0x19],
        [7, 0, 3, 7, 5, 0, 5, 4, 5],
        "wrong bank markers"
    );
}
