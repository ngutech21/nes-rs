#![allow(clippy::unwrap_used)]

use nes_rs::Nes;

const VBL_ROM: &[u8] = include_bytes!("../roms/01-vbl_basics.nes");
const VBL_SET_TIME_ROM: &[u8] = include_bytes!("../roms/02-vbl_set_time.nes");
const NMI_ROM: &[u8] = include_bytes!("../roms/04-nmi_control.nes");
const NMI_TIMING_ROM: &[u8] = include_bytes!("../roms/05-nmi_timing.nes");

fn assert_rom_passes(rom: &[u8], instruction_limit: usize) {
    let mut nes = Nes::from_rom(rom).unwrap();
    for instruction in 0..instruction_limit {
        if instruction % 1000 == 0 {
            let status = nes.read_memory(0x6000);
            let signature = [
                nes.read_memory(0x6001),
                nes.read_memory(0x6002),
                nes.read_memory(0x6003),
            ];
            if signature == [0xDE, 0xB0, 0x61] && status != 0x80 {
                assert_eq!(status, 0, "PPU test ROM failed with status {status:#04X}");
                return;
            }
        }
        nes.step().unwrap();
    }
    let status = nes.read_memory(0x6000);
    panic!(
        "PPU test ROM timed out at PC {:#06X} with status {status:#04X}",
        nes.cpu.pc
    );
}

#[test]
fn ppu_vbl_basics_rom_passes() {
    assert_rom_passes(VBL_ROM, 2_000_000);
}

#[test]
fn ppu_vbl_set_time_rom_passes() {
    assert_rom_passes(VBL_SET_TIME_ROM, 2_000_000);
}

#[test]
fn ppu_nmi_control_rom_passes() {
    assert_rom_passes(NMI_ROM, 500_000);
}

#[test]
fn ppu_nmi_timing_rom_passes() {
    assert_rom_passes(NMI_TIMING_ROM, 3_000_000);
}
