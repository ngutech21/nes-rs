#![allow(clippy::unwrap_used)]

// Blargg's MMC3 IRQ-counter tests (mapper 4), `rom_singles` from
// perilsensitive/nes_test_roms' `mmc3_test_2`. They report through
// $6000-$6003 like the CPU tests. `6-MMC3_alt` (alternate-chip IRQ
// semantics) is not included; see nes-core/roms/README.md.
use nes_core::Nes;

const MMC3_ROM: &[(&str, &[u8])] = &[
    ("1-clocking", include_bytes!("../roms/1-clocking.nes")),
    ("2-details", include_bytes!("../roms/2-details.nes")),
    (
        "3-A12_clocking",
        include_bytes!("../roms/3-A12_clocking.nes"),
    ),
    (
        "4-scanline_timing",
        include_bytes!("../roms/4-scanline_timing.nes"),
    ),
    ("5-MMC3", include_bytes!("../roms/5-MMC3.nes")),
];

fn assert_rom_passes(name: &str, rom: &[u8]) {
    let mut nes = Nes::from_rom(rom).unwrap();
    // `4-scanline_timing` runs twelve subtests, each with frame-long
    // sync delays; the budget only matters on failure (pass exits early).
    for instruction in 0..6_000_000 {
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
fn mmc3_irq_counter_roms_pass() {
    for &(name, rom) in MMC3_ROM {
        assert_rom_passes(name, rom);
    }
}
