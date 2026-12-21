#![allow(clippy::unwrap_used)]

use nes_core::Nes;

const VBL_ROM: &[u8] = include_bytes!("../roms/01-vbl_basics.nes");
const VBL_SET_TIME_ROM: &[u8] = include_bytes!("../roms/02-vbl_set_time.nes");
const NMI_ROM: &[u8] = include_bytes!("../roms/04-nmi_control.nes");
const NMI_TIMING_ROM: &[u8] = include_bytes!("../roms/05-nmi_timing.nes");
const RENDERING_ROM: &[u8] = include_bytes!("../roms/rendering.nes");
const SPRITE_HIT_ROM: &[u8] = include_bytes!("../roms/sprite_hit_basics.nes");
const SPRITE_OVERFLOW_ROM: &[u8] = include_bytes!("../roms/sprite_overflow_basics.nes");

const BG_COLOR_1: [u8; 3] = [76, 154, 236];
const BG_COLOR_2: [u8; 3] = [120, 124, 236];
const BG_COLOR_3: [u8; 3] = [176, 98, 236];
const SPRITE_COLOR_1: [u8; 3] = [168, 204, 236];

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

fn assert_pixel(nes: &Nes, x: usize, y: usize, expected: [u8; 3]) {
    let offset = (y * nes_core::ppu::WIDTH + x) * 3;
    let actual: [u8; 3] = nes.framebuffer()[offset..offset + 3].try_into().unwrap();
    assert_eq!(actual, expected, "pixel ({x}, {y})");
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

#[test]
fn ppu_rendering_rom_covers_background_sprites_scrolling_and_priority() {
    let mut nes = Nes::from_rom(RENDERING_ROM).unwrap();
    for _ in 0..4 {
        nes.run_frame().unwrap();
    }

    assert_pixel(&nes, 100, 100, BG_COLOR_1);
    assert_pixel(&nes, 32, 32, SPRITE_COLOR_1);
    assert_pixel(&nes, 48, 32, BG_COLOR_1);
    assert_pixel(&nes, 64, 32, SPRITE_COLOR_1);

    // Coarse X=30 and fine X=4 cross into the adjacent nametable.
    assert_pixel(&nes, 0, 0, BG_COLOR_2);
    assert_pixel(&nes, 4, 0, BG_COLOR_3);
    assert_pixel(&nes, 12, 0, BG_COLOR_1);
    assert_pixel(&nes, 20, 0, BG_COLOR_2);
}

#[test]
fn ppu_sprite_hit_basics_rom_passes() {
    assert_rom_passes(SPRITE_HIT_ROM, 2_000_000);
}

#[test]
fn ppu_sprite_overflow_basics_rom_passes() {
    assert_rom_passes(SPRITE_OVERFLOW_ROM, 2_000_000);
}

#[test]
fn rendering_rom_frame_hashes_match_golden_values() {
    let mut nes = Nes::from_rom(RENDERING_ROM).unwrap();
    let hashes: Vec<u64> = nes
        .run_frames(GOLDEN_FRAME_COUNT)
        .collect::<Result<Vec<_>, _>>()
        .unwrap()
        .into_iter()
        .map(|frame| frame.hash)
        .collect();
    assert_eq!(hashes, GOLDEN_HASHES);
}

const GOLDEN_FRAME_COUNT: usize = 4;
// The fixture scene is static after warm-up, so later frames repeat.
// Frame 1 differs from the steady-state frames because the ROM enables
// rendering mid-frame while initializing; per-dot rendering shows the
// partial warm-up line instead of a whole-line snapshot.
const GOLDEN_HASHES: [u64; GOLDEN_FRAME_COUNT] = [
    3_748_031_876_765_286_693,
    15_800_366_729_906_214_821,
    15_800_366_729_906_214_821,
    15_800_366_729_906_214_821,
];
