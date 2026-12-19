#![allow(clippy::unwrap_used)]

use nes_core::Nes;

const CPU_ROMS: &[(&str, &[u8])] = &[
    ("01-basics", include_bytes!("../roms/01-basics.nes")),
    ("02-implied", include_bytes!("../roms/02-implied.nes")),
    ("03-immediate", include_bytes!("../roms/03-immediate.nes")),
    ("04-zero_page", include_bytes!("../roms/04-zero_page.nes")),
    ("05-zp_xy", include_bytes!("../roms/05-zp_xy.nes")),
    ("06-absolute", include_bytes!("../roms/06-absolute.nes")),
    ("07-abs_xy", include_bytes!("../roms/07-abs_xy.nes")),
    ("08-ind_x", include_bytes!("../roms/08-ind_x.nes")),
    ("09-ind_y", include_bytes!("../roms/09-ind_y.nes")),
    ("10-branches", include_bytes!("../roms/10-branches.nes")),
    ("11-stack", include_bytes!("../roms/11-stack.nes")),
    ("12-jmp_jsr", include_bytes!("../roms/12-jmp_jsr.nes")),
    ("13-rts", include_bytes!("../roms/13-rts.nes")),
    ("14-rti", include_bytes!("../roms/14-rti.nes")),
    ("15-brk", include_bytes!("../roms/15-brk.nes")),
    ("16-special", include_bytes!("../roms/16-special.nes")),
];

fn assert_rom_passes(name: &str, rom: &[u8]) {
    let mut nes = Nes::from_rom(rom).unwrap();
    for instruction in 0..2_000_000 {
        if instruction % 1000 == 0 {
            let status = nes.read_memory(0x6000);
            let signature = [
                nes.read_memory(0x6001),
                nes.read_memory(0x6002),
                nes.read_memory(0x6003),
            ];
            if signature == [0xDE, 0xB0, 0x61] && status != 0x80 {
                assert_eq!(status, 0, "{name} failed with status {status:#04X}");
                return;
            }
        }
        nes.step().unwrap();
    }
    let status = nes.read_memory(0x6000);
    panic!(
        "{name} timed out at PC {:#06X} with status {status:#04X}",
        nes.cpu.pc
    );
}

#[test]
fn official_opcode_instruction_roms_pass() {
    for &(name, rom) in CPU_ROMS {
        assert_rom_passes(name, rom);
    }
}
