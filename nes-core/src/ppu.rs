use crate::cartridge::{Cartridge, Mirroring};

pub const WIDTH: usize = 256;
pub const HEIGHT: usize = 240;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    pub width: usize,
    pub height: usize,
    pub rgb: Vec<u8>,
    pub hash: u64,
}

// A commonly used NTSC NES palette. Keeping it here makes frame output deterministic.
const PALETTE: [[u8; 3]; 64] = [
    [84, 84, 84],
    [0, 30, 116],
    [8, 16, 144],
    [48, 0, 136],
    [68, 0, 100],
    [92, 0, 48],
    [84, 4, 0],
    [60, 24, 0],
    [32, 42, 0],
    [8, 58, 0],
    [0, 64, 0],
    [0, 60, 0],
    [0, 50, 60],
    [0, 0, 0],
    [0, 0, 0],
    [0, 0, 0],
    [188, 188, 188],
    [0, 120, 244],
    [48, 60, 244],
    [112, 24, 244],
    [176, 0, 236],
    [228, 0, 136],
    [228, 32, 0],
    [204, 60, 0],
    [120, 70, 0],
    [32, 120, 0],
    [8, 134, 0],
    [0, 134, 0],
    [0, 132, 24],
    [0, 112, 112],
    [0, 0, 0],
    [0, 0, 0],
    [236, 236, 236],
    [76, 154, 236],
    [120, 124, 236],
    [176, 98, 236],
    [228, 84, 236],
    [236, 88, 180],
    [236, 106, 76],
    [228, 136, 20],
    [160, 90, 0],
    [104, 150, 0],
    [56, 184, 0],
    [0, 194, 0],
    [0, 184, 56],
    [0, 168, 168],
    [0, 0, 0],
    [0, 0, 0],
    [236, 236, 236],
    [168, 204, 236],
    [188, 188, 236],
    [212, 178, 236],
    [236, 174, 236],
    [236, 174, 212],
    [236, 180, 176],
    [228, 196, 144],
    [204, 160, 120],
    [180, 184, 120],
    [168, 204, 120],
    [168, 224, 144],
    [160, 228, 160],
    [160, 228, 204],
    [160, 200, 200],
    [0, 0, 0],
];

#[derive(Clone, Copy)]
struct SpritePixel {
    // Pattern bits (MSB first); shifted left as pixels are output.
    low: u16,
    high: u16,
    // Screen pixels still to skip before this sprite is active; 256 = unused.
    x_left: u16,
    palette: u8,
    behind: bool,
    is_zero: bool,
}

impl SpritePixel {
    const fn unused() -> Self {
        Self {
            low: 0,
            high: 0,
            x_left: 256,
            palette: 0,
            behind: false,
            is_zero: false,
        }
    }
}

// Hardware flags are independent state bits rather than a state machine.
#[allow(clippy::struct_excessive_bools)]
pub struct Ppu {
    control: u8,
    mask: u8,
    status: u8,
    oam_addr: u8,
    oam: [u8; 256],
    nametables: [u8; 0x1000],
    palette: [u8; 32],
    v: u16,
    t: u16,
    fine_x: u8,
    write_toggle: bool,
    data_buffer: u8,
    scanline: u16,
    dot: u16,
    odd_frame: bool,
    skip_frame_pending: bool,
    nmi_pending: bool,
    // Vblank NMI delivery follows the NTSC CPU/PPU sampling phase.
    nmi_countdown: u8,
    suppress_vblank: bool,
    // First x on the rendered line where sprite 0 hit an opaque background
    // pixel; the status flag fires two dots later.
    sprite0_pending: Option<u16>,
    // Background fetch shift registers (16 pixels, MSB first) and the
    // attribute palette bits replicated per 8-pixel tile.
    bg_low: u16,
    bg_high: u16,
    attr_low: u16,
    attr_high: u16,
    sprite_shifts: [SpritePixel; 8],
    // First visible line after reset has no 328/336 fetches yet.
    bg_primed: bool,
    // OAM indices selected for the current/next line, in OAM order (max 8).
    sprite_selected: [u8; 8],
    sprite_selected_count: usize,
    next_sprite_selected: [u8; 8],
    next_sprite_selected_count: usize,
    overflow_dot: Option<u16>,
    // Scanline `overflow_dot` belongs to (evaluation runs a line ahead).
    overflow_scanline: u16,
    // Overflow detected for the next line, transferred at dot 257 so the
    // current line's pending overflow can still fire at its own dot.
    overflow_next_dot: Option<u16>,
    overflow_next_scanline: u16,
    frame_ready: bool,
    framebuffer: Vec<u8>,
    // A12 level presented by the address bus during the last ticked dot
    // (see `a12_level`); the bus drains it into the MMC3 IRQ filter.
    a12: bool,
    // Per sprite slot (0..8) for the next line: whether that slot's
    // pattern fetch addresses $1000-$1FFF. Computed at dot 257.
    sprite_a12: [bool; 8],
    // Previous tick was dot >= 337 of a rendering (visible/pre-render)
    // line, i.e. the dot-0 idle address shows the pattern address.
    prev_fetch_end: bool,
}

impl Ppu {
    #[must_use]
    pub fn new() -> Self {
        Self {
            control: 0,
            mask: 0,
            status: 0,
            oam_addr: 0,
            oam: [0; 256],
            nametables: [0; 0x1000],
            palette: [0; 32],
            v: 0,
            t: 0,
            fine_x: 0,
            write_toggle: false,
            data_buffer: 0,
            scanline: 0,
            dot: 0,
            odd_frame: false,
            skip_frame_pending: false,
            nmi_pending: false,
            nmi_countdown: 0,
            suppress_vblank: false,
            sprite0_pending: None,
            bg_low: 0,
            bg_high: 0,
            attr_low: 0,
            attr_high: 0,
            sprite_shifts: [SpritePixel::unused(); 8],
            bg_primed: false,
            sprite_selected: [0; 8],
            sprite_selected_count: 0,
            next_sprite_selected: [0; 8],
            next_sprite_selected_count: 0,
            overflow_dot: None,
            overflow_scanline: 0,
            overflow_next_dot: None,
            overflow_next_scanline: 0,
            frame_ready: false,
            framebuffer: vec![0; WIDTH * HEIGHT * 3],
            a12: false,
            sprite_a12: [false; 8],
            prev_fetch_end: false,
        }
    }

    pub fn reset(&mut self) {
        // Reset in place so the framebuffer allocation is reused.
        self.control = 0;
        self.mask = 0;
        self.status = 0;
        self.oam_addr = 0;
        self.oam = [0; 256];
        self.nametables = [0; 0x1000];
        self.palette = [0; 32];
        self.v = 0;
        self.t = 0;
        self.fine_x = 0;
        self.write_toggle = false;
        self.data_buffer = 0;
        self.scanline = 0;
        self.dot = 0;
        self.odd_frame = false;
        self.skip_frame_pending = false;
        self.nmi_pending = false;
        self.nmi_countdown = 0;
        self.suppress_vblank = false;
        self.sprite0_pending = None;
        self.bg_low = 0;
        self.bg_high = 0;
        self.attr_low = 0;
        self.attr_high = 0;
        self.sprite_shifts = [SpritePixel::unused(); 8];
        self.bg_primed = false;
        self.sprite_selected_count = 0;
        self.next_sprite_selected_count = 0;
        self.overflow_dot = None;
        self.overflow_scanline = 0;
        self.overflow_next_dot = None;
        self.overflow_next_scanline = 0;
        self.frame_ready = false;
        self.framebuffer.fill(0);
        self.a12 = false;
        self.sprite_a12 = [false; 8];
        self.prev_fetch_end = false;
    }

    /// A12 level for the dot being ticked (before the dot increment).
    /// During fetch phases the address bus presents nametable/attribute
    /// addresses ($2000+, A12 low) until the pattern high fetch, so A12
    /// follows the pattern table selected for background or sprites;
    /// the high fetch is the rising edge the MMC3 filter sees. Outside
    /// fetch phases the bus holds the pattern address while rendering
    /// is enabled and shows `v` when it is off. This is a schedule
    /// model, not a per-sub-fetch data model: sprite pattern *data* is
    /// still fetched in bulk at dot 257, but the A12 class of each slot
    /// is decided at the same dot, so the MMC3 filter sees the same
    /// rising edges. Upgrade to per-dot data fetches only if a target
    /// needs mid-phase OAM DMA/`$2001` changes to affect fetches.
    fn a12_level(&self) -> bool {
        let rendering = self.mask & 0x18 != 0;
        let visible = self.scanline < u16::try_from(HEIGHT).expect("frame height fits in u16");
        if rendering && (visible || self.scanline == 261) {
            let bg_high = self.control & 0x10 != 0;
            return match self.dot {
                // Dot 0 shows the pattern address only if the previous
                // line ran fetches through dots 337-340; after vblank
                // it still shows `v`.
                0 if self.prev_fetch_end => bg_high,
                0 => self.v & 0x1000 != 0,
                1..=256 => {
                    // Pattern address reaches the bus on the high fetch
                    // (phase 3), not the low fetch.
                    let phase = ((self.dot - 1) % 8) / 2;
                    phase >= 3 && bg_high
                }
                257..=320 => {
                    // Pattern address reaches the bus on the high fetch
                    // (phase 6), not the low fetch.
                    let phase = (self.dot - 257) % 8;
                    phase >= 6 && self.sprite_a12[usize::from((self.dot - 257) / 8)]
                }
                321..=336 => {
                    let phase = ((self.dot - 321) % 8) / 2;
                    phase >= 3 && bg_high
                }
                _ => false, // dots 337-340: nametable fetches
            };
        }
        // Outside fetch phases the bus holds the last pattern address
        // while rendering is enabled (so a vblank does not accumulate
        // a spurious low run), and shows `v` when rendering is off
        // (the `$2006`/`$2007` clocking path).
        if self.mask & 0x18 != 0 {
            self.control & 0x10 != 0
        } else {
            self.v & 0x1000 != 0
        }
    }

    #[must_use]
    pub const fn a12(&self) -> bool {
        self.a12
    }

    #[must_use]
    pub const fn control(&self) -> u8 {
        self.control
    }

    #[must_use]
    pub const fn read_oam(&self, index: usize) -> u8 {
        self.oam[index & 0xFF]
    }

    pub const fn write_oam(&mut self, index: usize, value: u8) {
        self.oam[index & 0xFF] = value;
    }

    #[must_use]
    pub const fn frame_ready(&self) -> bool {
        self.frame_ready
    }

    #[must_use]
    pub const fn dot(&self) -> u16 {
        self.dot
    }

    #[must_use]
    pub const fn scanline(&self) -> u16 {
        self.scanline
    }

    #[must_use]
    pub const fn is_rendering(&self) -> bool {
        self.mask & 0x18 != 0
    }

    #[must_use]
    pub fn framebuffer(&self) -> &[u8] {
        &self.framebuffer
    }

    pub fn take_nmi(&mut self) -> bool {
        std::mem::take(&mut self.nmi_pending)
    }

    pub fn take_frame(&mut self) -> Option<Frame> {
        if !self.frame_ready {
            return None;
        }
        self.frame_ready = false;
        Some(Frame {
            width: WIDTH,
            height: HEIGHT,
            rgb: self.framebuffer.clone(),
            hash: hash(&self.framebuffer),
        })
    }

    const fn palette_index(addr: u16) -> usize {
        let mut index = (addr & 0x1F) as usize;
        if index >= 0x10 && index.trailing_zeros() >= 2 {
            index -= 0x10;
        }
        index
    }

    const fn palette_read(&self, addr: u16) -> u8 {
        let value = self.palette[Self::palette_index(addr)] & 0x3F;
        if self.mask & 0x01 != 0 {
            value & 0x30
        } else {
            value
        }
    }

    const fn nametable_index(addr: u16, mirroring: Mirroring) -> usize {
        // $3000-$3EFF mirrors $2000-$2EFF before nametable mirroring is applied.
        let offset = ((addr - 0x2000) & 0x0FFF) as usize;
        let table = offset >> 10;
        let within = offset & 0x3FF;
        let physical = match mirroring {
            Mirroring::Horizontal => table >> 1,
            Mirroring::Vertical => table & 1,
            Mirroring::FourScreen => table,
            Mirroring::OneScreenA => 0,
            Mirroring::OneScreenB => 1,
        };
        physical << 10 | within
    }

    /// `sprite` distinguishes sprite pattern fetches from background and
    /// PPUDATA fetches (MMC5 uses separate CHR banks for sprites in 8x16
    /// mode). Phase 1 PPUDATA fetches use the background set.
    fn read_memory(&self, addr: u16, cart: &Cartridge, sprite: bool) -> u8 {
        let addr = addr & 0x3FFF;
        match addr {
            0x0000..=0x1FFF => cart.chr_read(addr, sprite),
            0x2000..=0x3EFF => cart
                .nametable(addr, &self.nametables)
                .unwrap_or_else(|| self.nametables[Self::nametable_index(addr, cart.mirroring())]),
            0x3F00..=0x3FFF => self.palette_read(addr),
            _ => 0,
        }
    }

    fn write_memory(&mut self, addr: u16, value: u8, cart: &mut Cartridge) {
        let addr = addr & 0x3FFF;
        match addr {
            0x0000..=0x1FFF => cart.chr_write(addr, value),
            0x2000..=0x3EFF => {
                if !cart.write_nametable(addr, value, &mut self.nametables) {
                    let index = Self::nametable_index(addr, cart.mirroring());
                    self.nametables[index] = value;
                }
            }
            0x3F00..=0x3FFF => self.palette[Self::palette_index(addr)] = value & 0x3F,
            _ => {}
        }
    }

    const fn increment_addr(&mut self) {
        let amount = if self.control & 0x04 != 0 { 32 } else { 1 };
        self.v = self.v.wrapping_add(amount) & 0x7FFF;
    }

    pub fn read_reg(&mut self, reg: u8, cart: &mut Cartridge) -> u8 {
        match reg & 7 {
            2 => {
                let result = self.status;
                if self.scanline == 241 && self.dot == 1 && result & 0x80 == 0 {
                    self.suppress_vblank = true;
                } else if self.scanline == 241 && self.dot == 2 {
                    // Dot 2 is the last read that can suppress an unsampled vblank NMI.
                    self.nmi_pending = false;
                    self.nmi_countdown = 0;
                }
                self.status &= !0x80;
                self.write_toggle = false;
                result
            }
            4 => {
                let value = self.oam[self.oam_addr as usize];
                if self.oam_addr & 3 == 2 {
                    value & 0xE3
                } else {
                    value
                }
            }
            7 => {
                let addr = self.v & 0x3FFF;
                let result;
                if addr >= 0x3F00 {
                    result = self.palette_read(addr);
                    self.data_buffer = self.read_memory(addr - 0x1000, cart, false);
                } else {
                    result = self.data_buffer;
                    self.data_buffer = self.read_memory(addr, cart, false);
                }
                self.increment_addr();
                result
            }
            _ => 0,
        }
    }

    pub fn write_reg(&mut self, reg: u8, value: u8, cart: &mut Cartridge) {
        match reg & 7 {
            0 => {
                let nmi_was_enabled = self.control & 0x80 != 0;
                self.control = value;
                self.t = (self.t & !0x0C00) | ((u16::from(value) & 3) << 10);
                if !nmi_was_enabled
                    && value & 0x80 != 0
                    && self.status & 0x80 != 0
                    && !(self.scanline == 261 && self.dot == 1)
                {
                    self.nmi_pending = true;
                }
            }
            1 => self.mask = value,
            3 => self.oam_addr = value,
            4 => {
                self.oam[self.oam_addr as usize] = value;
                self.oam_addr = self.oam_addr.wrapping_add(1);
            }
            5 => {
                if self.write_toggle {
                    self.t = (self.t & !0x73E0)
                        | ((u16::from(value) & 7) << 12)
                        | ((u16::from(value) & 0xF8) << 2);
                } else {
                    self.t = (self.t & !0x001F) | (u16::from(value) >> 3);
                    self.fine_x = value & 7;
                }
                self.write_toggle = !self.write_toggle;
            }
            6 => {
                if self.write_toggle {
                    self.t = (self.t & 0xFF00) | u16::from(value);
                    self.v = self.t;
                } else {
                    self.t = (self.t & 0x00FF) | ((u16::from(value) & 0x3F) << 8);
                }
                self.write_toggle = !self.write_toggle;
            }
            7 => {
                let addr = self.v & 0x3FFF;
                self.write_memory(addr, value, cart);
                self.increment_addr();
            }
            _ => {}
        }
    }

    const fn increment_x(&mut self) {
        if self.v & 0x001F == 31 {
            self.v &= !0x001F;
            self.v ^= 0x0400;
        } else {
            self.v += 1;
        }
    }

    const fn increment_y(&mut self) {
        if self.v & 0x7000 != 0x7000 {
            self.v += 0x1000;
            return;
        }
        self.v &= !0x7000;
        let mut y = (self.v & 0x03E0) >> 5;
        if y == 29 {
            y = 0;
            self.v ^= 0x0800;
        } else if y == 31 {
            y = 0;
        } else {
            y += 1;
        }
        self.v = (self.v & !0x03E0) | (y << 5);
    }

    const fn copy_horizontal(&mut self) {
        self.v = (self.v & !0x041F) | (self.t & 0x041F);
    }

    const fn copy_vertical(&mut self) {
        self.v = (self.v & !0x7BE0) | (self.t & 0x7BE0);
    }

    const fn reverse_bits(byte: u8) -> u8 {
        byte.reverse_bits()
    }

    fn evaluate_sprites(&mut self, line: u16) {
        self.next_sprite_selected_count = 0;
        self.overflow_next_dot = None;
        if line >= u16::try_from(HEIGHT).expect("frame height fits in u16") || self.mask & 0x18 == 0
        {
            return;
        }
        let height = if self.control & 0x20 != 0 { 16 } else { 8 };
        let line = line.cast_signed();
        let mut count = 0;
        // Selected sprites consume four byte cycles; unselected sprites consume one.
        let mut dot = 65u16;
        let mut sprite = 0usize;
        while sprite < 64 && dot <= 256 {
            if count < 8 {
                let top = i16::from(self.oam[sprite * 4]) + 1;
                if line >= top && line < top + height {
                    self.next_sprite_selected[count] =
                        u8::try_from(sprite).expect("sprite index fits in u8");
                    count += 1;
                    self.next_sprite_selected_count = count;
                    dot += 8;
                } else {
                    dot += 2;
                }
                sprite += 1;
                continue;
            }

            // The overflow bug advances both the sprite and byte indices.
            let mut n = sprite;
            let mut m = 0usize;
            while n < 64 && dot <= 256 {
                let value = self.oam[n * 4 + m];
                let top = i16::from(value) + 1;
                if line >= top && line < top + height {
                    if dot < 256 {
                        self.overflow_next_dot = Some(dot + 1);
                        self.overflow_next_scanline = line.cast_unsigned();
                    }
                    return;
                }
                n += 1;
                m = (m + 1) & 3;
                dot += 2;
            }
            break;
        }
    }

    /// Fetches one background tile for the current `v`, inserting it into the
    /// high (first) or low (next) half of the shift registers.
    fn fetch_bg_tile(&mut self, cart: &Cartridge, high: bool) {
        let coarse_x = (self.v & 0x1F) as usize;
        let coarse_y = ((self.v >> 5) & 0x1F) as usize;
        let fine_y = ((self.v >> 12) & 7) as usize;
        let table = (self.v >> 10) & 3;
        let nt_addr = 0x2000
            | (table << 10)
            | u16::try_from(coarse_y * 32 + coarse_x).expect("nametable address fits in u16");
        let tile = self.read_memory(nt_addr, cart, false);
        let attr_addr = 0x2000
            | (table << 10)
            | 0x03C0
            | u16::try_from((coarse_y / 4) * 8 + coarse_x / 4)
                .expect("attribute address fits in u16");
        let attr = self.read_memory(attr_addr, cart, false);
        let shift = ((coarse_y & 2) << 1) | (coarse_x & 2);
        let palette_high = (attr >> shift) & 3;
        let pattern_base = if self.control & 0x10 != 0 { 0x1000 } else { 0 };
        let pattern_addr = pattern_base
            | (u16::from(tile) * 16 + u16::try_from(fine_y).expect("fine Y fits in u16"));
        let low = self.read_memory(pattern_addr, cart, false);
        let high_pat = self.read_memory(pattern_addr + 8, cart, false);
        let attr_low_bit = if palette_high & 1 != 0 { 0xFFu16 } else { 0 };
        let attr_high_bit = if palette_high & 2 != 0 { 0xFFu16 } else { 0 };
        if high {
            self.bg_low = (self.bg_low & 0x00FF) | (u16::from(low) << 8);
            self.bg_high = (self.bg_high & 0x00FF) | (u16::from(high_pat) << 8);
            self.attr_low = (self.attr_low & 0x00FF) | (attr_low_bit << 8);
            self.attr_high = (self.attr_high & 0x00FF) | (attr_high_bit << 8);
        } else {
            self.bg_low = (self.bg_low & 0xFF00) | u16::from(low);
            self.bg_high = (self.bg_high & 0xFF00) | u16::from(high_pat);
            self.attr_low = (self.attr_low & 0xFF00) | attr_low_bit;
            self.attr_high = (self.attr_high & 0xFF00) | attr_high_bit;
        }
    }

    /// Fetches sprite patterns for the selected sprites of `line` into the
    /// sprite shift registers. Called at dot 257 for the next scanline.
    fn fetch_sprite_patterns(&mut self, cart: &Cartridge, line: u16) {
        self.sprite_shifts = [SpritePixel::unused(); 8];
        let height: i16 = if self.control & 0x20 != 0 { 16 } else { 8 };
        // Unselected slots fetch dummy tile $FF: 8x8 uses the sprite
        // pattern table; 8x16 dummy fetches use the bottom half, whose
        // table is flipped from tile $FF's odd bit, i.e. $0000.
        self.sprite_a12 = [height == 8 && self.control & 0x08 != 0; 8];
        for (slot, &sprite) in self
            .sprite_selected
            .iter()
            .take(self.sprite_selected_count)
            .enumerate()
        {
            let sprite = usize::from(sprite);
            let top = i16::from(self.oam[sprite * 4]) + 1;
            let left = self.oam[sprite * 4 + 3];
            let tile = self.oam[sprite * 4 + 1];
            let attr = self.oam[sprite * 4 + 2];
            let mut row = line.cast_signed() - top;
            if row < 0 || row >= height {
                continue;
            }
            if attr & 0x80 != 0 {
                row = height - 1 - row;
            }
            let row = usize::try_from(row).expect("sprite row is nonnegative");
            let (pattern_base, tile_index) = if height == 16 {
                // The tile's low bit selects the pattern table for the
                // top half; the bottom half uses the other table.
                (
                    (u16::from(tile & 1) * 0x1000) ^ if row >= 8 { 0x1000 } else { 0 },
                    u16::from(tile & 0xFE)
                        + u16::try_from(row / 8).expect("sprite row fits in u16"),
                )
            } else {
                (
                    if self.control & 0x08 != 0 { 0x1000 } else { 0 },
                    u16::from(tile),
                )
            };
            self.sprite_a12[slot] = pattern_base & 0x1000 != 0;
            let pattern_addr = pattern_base
                | (tile_index * 16 + u16::try_from(row & 7).expect("sprite row fits in u16"));
            let mut low = self.read_memory(pattern_addr, cart, true);
            let mut high = self.read_memory(pattern_addr + 8, cart, true);
            if attr & 0x40 != 0 {
                low = Self::reverse_bits(low);
                high = Self::reverse_bits(high);
            }
            self.sprite_shifts[slot] = SpritePixel {
                low: u16::from(low) << 8,
                high: u16::from(high) << 8,
                x_left: u16::from(left),
                palette: attr & 3,
                behind: attr & 0x20 != 0,
                is_zero: sprite == 0,
            };
        }
    }

    /// Outputs one pixel for the current dot (dot 1 = screen x 0).
    fn render_pixel(&mut self) {
        let x = (self.dot - 1) as usize;
        let y = self.scanline as usize;
        let fine_x = self.fine_x as usize;
        let bit = 15 - fine_x;
        let (bg_color, bg_opaque) = if self.mask & 0x08 != 0 && !(x < 8 && self.mask & 0x04 == 0) {
            let color = ((self.bg_low >> bit) & 1) | (((self.bg_high >> bit) & 1) << 1);
            if color == 0 {
                (0, false)
            } else {
                let palette_high =
                    ((self.attr_low >> bit) & 1) | (((self.attr_high >> bit) & 1) << 1);
                (((palette_high << 2) | color), true)
            }
        } else {
            (0, false)
        };
        let mut sprite_pixel: Option<(u8, bool)> = None;
        let mut sprite0_opaque = false;
        if self.mask & 0x10 != 0 {
            // Left-8 clipping suppresses output only: the X counters and
            // shift registers must still advance, or every sprite renders
            // 8 pixels too far right (and sprite-0 hit misses).
            let clipped = x < 8 && self.mask & 0x02 == 0;
            for slot in &mut self.sprite_shifts {
                let pixel = if slot.x_left == 0 && !clipped {
                    let color =
                        u8::try_from(((slot.low >> 15) & 1) | (((slot.high >> 15) & 1) << 1))
                            .expect("sprite color fits in u8");
                    if color == 0 {
                        None
                    } else {
                        Some((0x10 | (slot.palette << 2) | color, slot.behind))
                    }
                } else {
                    None
                };
                if let Some((color, behind)) = pixel {
                    if slot.is_zero {
                        sprite0_opaque = true;
                    }
                    if sprite_pixel.is_none() {
                        sprite_pixel = Some((color, behind));
                    }
                }
                if slot.x_left == 0 {
                    slot.low <<= 1;
                    slot.high <<= 1;
                } else if slot.x_left < 256 {
                    slot.x_left -= 1;
                }
            }
        }
        if self.sprite0_pending.is_none()
            && sprite0_opaque
            && bg_opaque
            && x < 255
            && self.mask & 0x18 == 0x18
        {
            self.sprite0_pending = Some(self.dot - 1);
        }
        let color = if let Some((sprite_color, behind)) = sprite_pixel {
            if !bg_opaque || !behind {
                self.palette_read(0x3F00 | u16::from(sprite_color))
            } else {
                self.palette_read(0x3F00 | bg_color)
            }
        } else if bg_opaque {
            self.palette_read(0x3F00 | bg_color)
        } else {
            self.palette_read(0x3F00)
        };
        let rgb = PALETTE[color as usize & 0x3F];
        let offset = (y * WIDTH + x) * 3;
        self.framebuffer[offset..offset + 3].copy_from_slice(&rgb);
        self.bg_low <<= 1;
        self.bg_high <<= 1;
        self.attr_low <<= 1;
        self.attr_high <<= 1;
    }

    /// Background fetches, loopy increments, and the dot-257 activation of
    /// the next line's sprites. Only called while rendering is enabled.
    fn tick_fetch_and_scroll(&mut self, cart: &Cartridge, pre_render: bool) {
        if self.dot == 328 {
            self.fetch_bg_tile(cart, true);
        } else if self.dot == 336 || ((8..=256).contains(&self.dot) && self.dot.is_multiple_of(8)) {
            self.fetch_bg_tile(cart, false);
        }
        if (self.dot >= 8 && self.dot <= 256 && self.dot.is_multiple_of(8))
            || self.dot == 328
            || self.dot == 336
        {
            self.increment_x();
        }
        if self.dot == 256 {
            self.increment_y();
        }
        if self.dot == 257 {
            self.copy_horizontal();
            std::mem::swap(&mut self.sprite_selected, &mut self.next_sprite_selected);
            std::mem::swap(
                &mut self.sprite_selected_count,
                &mut self.next_sprite_selected_count,
            );
            let next_line = if pre_render { 0 } else { self.scanline + 1 };
            self.overflow_dot = self.overflow_next_dot.take();
            self.overflow_scanline = self.overflow_next_scanline;
            self.fetch_sprite_patterns(cart, next_line);
        }
    }

    fn tick(&mut self, cart: &Cartridge) {
        let rendering = self.mask & 0x18 != 0;
        let visible = self.scanline < u16::try_from(HEIGHT).expect("frame height fits in u16");
        let pre_render = self.scanline == 261;
        // Latch rendering at dot 338; a dot-339 enable is too late to skip.
        if pre_render && self.dot == 338 {
            self.skip_frame_pending = rendering && self.odd_frame;
        }
        let skip_frame_dot = pre_render && self.dot == 339 && self.skip_frame_pending;
        if self.nmi_countdown > 0 {
            self.nmi_countdown -= 1;
            // A later status read clears vblank without retracting a due NMI.
            if self.nmi_countdown == 0 && self.control & 0x80 != 0 {
                self.nmi_pending = true;
            }
        }
        if visible && self.dot == 0 {
            self.sprite0_pending = None;
            if !self.bg_primed {
                self.bg_primed = true;
                if rendering {
                    // First line after reset: no 328/336 fetches have run yet.
                    self.fetch_bg_tile(cart, true);
                    self.increment_x();
                    self.fetch_bg_tile(cart, false);
                    self.increment_x();
                }
            }
        }
        if visible && (1..=256).contains(&self.dot) {
            self.render_pixel();
        }
        if visible && self.dot == 65 {
            // Evaluate the next scanline while this one is rendering.
            let next_line = self.scanline + 1;
            if next_line < u16::try_from(HEIGHT).expect("frame height fits in u16") {
                self.evaluate_sprites(next_line);
            } else {
                self.next_sprite_selected_count = 0;
                self.overflow_dot = None;
            }
        }
        if pre_render && self.dot == 65 {
            self.evaluate_sprites(0);
        }
        if visible && self.overflow_dot == Some(self.dot) && self.overflow_scanline == self.scanline
        {
            self.status |= 0x20;
            self.overflow_dot = None;
        }
        // Sprite 0 hit is visible two dots after the overlapping pixel.
        if visible && self.dot >= 2 && self.sprite0_pending == Some(self.dot - 2) {
            self.status |= 0x40;
        }
        if rendering && (visible || pre_render) {
            self.tick_fetch_and_scroll(cart, pre_render);
        }
        if self.scanline == 241 && self.dot == 1 {
            if self.suppress_vblank {
                self.suppress_vblank = false;
            } else {
                self.status |= 0x80;
                if self.control & 0x80 != 0 {
                    self.nmi_countdown = 2;
                }
            }
            self.frame_ready = true;
        }
        if pre_render {
            if self.dot == 1 {
                self.status &= !0xE0;
                self.sprite0_pending = None;
                self.overflow_dot = None;
            }
            if (280..=304).contains(&self.dot) && rendering {
                self.copy_vertical();
            }
        }
        self.a12 = self.a12_level();
        self.prev_fetch_end = rendering && (visible || pre_render) && self.dot >= 337;
        if skip_frame_dot {
            self.scanline = 0;
            self.dot = 0;
            self.odd_frame = !self.odd_frame;
            self.skip_frame_pending = false;
            return;
        }
        self.dot += 1;
        if self.dot == 341 {
            self.dot = 0;
            self.scanline += 1;
            if self.scanline == 262 {
                self.scanline = 0;
                self.odd_frame = !self.odd_frame;
                self.skip_frame_pending = false;
            }
        }
    }

    pub fn advance(&mut self, dots: u32, cart: &Cartridge) {
        for _ in 0..dots {
            self.tick(cart);
        }
    }
}

impl Default for Ppu {
    fn default() -> Self {
        Self::new()
    }
}

fn hash(bytes: &[u8]) -> u64 {
    let mut value = 0xCBF2_9CE4_8422_2325u64;
    for byte in bytes {
        value ^= u64::from(*byte);
        value = value.wrapping_mul(0x0100_0000_01B3);
    }
    value
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cartridge(mirroring: Mirroring) -> Cartridge {
        let flags = match mirroring {
            Mirroring::Horizontal => 0,
            Mirroring::Vertical => 1,
            Mirroring::FourScreen => 8,
            Mirroring::OneScreenA | Mirroring::OneScreenB => {
                return mmc1_with_arrangement(mirroring);
            }
        };
        let mut rom = vec![0; 16 + 0x4000];
        rom[0..4].copy_from_slice(b"NES\x1A");
        rom[4] = 1;
        rom[6] = flags;
        Cartridge::from_ines(&rom).unwrap()
    }

    /// MMC1 cart whose Control register selects the given one-screen arrangement.
    fn mmc1_with_arrangement(arrangement: Mirroring) -> Cartridge {
        let value = match arrangement {
            Mirroring::OneScreenA => 0,
            Mirroring::OneScreenB => 1,
            _ => unreachable!("one-screen modes come from MMC1 Control"),
        };
        let mut rom = vec![0; 16 + 2 * 0x4000];
        rom[0..4].copy_from_slice(b"NES\x1A");
        rom[4] = 2;
        rom[6] = 0x10; // mapper 1
        let mut cart = Cartridge::from_ines(&rom).unwrap();
        for i in 0..5 {
            cart.prg_write(0x8000, (value >> i) & 1);
        }
        cart
    }

    fn write_vram(ppu: &mut Ppu, cart: &mut Cartridge, addr: u16, value: u8) {
        let [low, high] = addr.to_le_bytes();
        ppu.write_reg(6, high, cart);
        ppu.write_reg(6, low, cart);
        ppu.write_reg(7, value, cart);
    }

    fn read_vram(ppu: &mut Ppu, cart: &mut Cartridge, addr: u16) -> u8 {
        let [low, high] = addr.to_le_bytes();
        ppu.write_reg(6, high, cart);
        ppu.write_reg(6, low, cart);
        let first = ppu.read_reg(7, cart);
        if addr & 0x3fff >= 0x3f00 {
            first
        } else {
            ppu.read_reg(7, cart)
        }
    }

    fn pixel(ppu: &Ppu, x: usize, y: usize) -> [u8; 3] {
        let offset = (y * WIDTH + x) * 3;
        ppu.framebuffer[offset..offset + 3].try_into().unwrap()
    }

    fn render_line(ppu: &mut Ppu, cart: &Cartridge, line: u16) {
        ppu.scanline = line;
        ppu.dot = 0;
        ppu.bg_primed = false;
        ppu.evaluate_sprites(line);
        std::mem::swap(&mut ppu.sprite_selected, &mut ppu.next_sprite_selected);
        std::mem::swap(
            &mut ppu.sprite_selected_count,
            &mut ppu.next_sprite_selected_count,
        );
        ppu.overflow_dot = ppu.overflow_next_dot.take();
        ppu.overflow_scanline = ppu.overflow_next_scanline;
        ppu.fetch_sprite_patterns(cart, line);
        ppu.advance(257, cart);
    }

    #[test]
    fn background_and_sprite_priority_render_pixels() {
        let mut ppu = Ppu::new();
        let mut cart = Cartridge::empty();
        cart.chr_write(0x10, 0x80);
        cart.chr_write(0x18, 0x00);
        cart.chr_write(0x20, 0x80);
        cart.chr_write(0x28, 0x80);
        write_vram(&mut ppu, &mut cart, 0x2000, 1);
        write_vram(&mut ppu, &mut cart, 0x3f00, 0x0f);
        write_vram(&mut ppu, &mut cart, 0x3f01, 0x21);
        write_vram(&mut ppu, &mut cart, 0x3f13, 0x31);
        ppu.write_reg(1, 0x1e, &mut cart);
        ppu.write_oam(0, 0);
        ppu.write_oam(1, 2);
        ppu.write_oam(2, 0);
        ppu.write_oam(3, 0);
        ppu.v = 0;
        ppu.t = 0;
        ppu.fine_x = 0;
        render_line(&mut ppu, &cart, 1);
        assert_eq!(pixel(&ppu, 0, 1), PALETTE[0x31]);
        assert_eq!(ppu.sprite0_pending, Some(0));
        assert_eq!(ppu.status & 0x40, 0x40);
        ppu.write_oam(2, 0x20);
        ppu.v = 0;
        ppu.t = 0;
        ppu.fine_x = 0;
        render_line(&mut ppu, &cart, 1);
        assert_eq!(pixel(&ppu, 0, 1), PALETTE[0x21]);
    }

    #[test]
    fn sprite_at_x48_hits_with_left_clipping_enabled() {
        // Regression: left-8 clipping (PPUMASK bit 1 clear) must suppress
        // output only. Gating the X-counter decrement on it shifted every
        // sprite 8px right, so sprite 0 at X=48 missed the background tile
        // ending at x=53 and the sprite-0 hit never fired (Street Fighter
        // II's title screen spins on BIT $2002 forever).
        let mut ppu = Ppu::new();
        let mut cart = Cartridge::empty();
        cart.chr_write(0x10, 0xFF); // bg tile 1: color 1 everywhere
        cart.chr_write(0x18, 0x00);
        cart.chr_write(0x20, 0xFF); // sprite tile 2: color 3 everywhere
        cart.chr_write(0x28, 0xFF);
        // Only coarse X=6 (x 48-55) has a background tile; tile 0 is
        // transparent, so a sprite shifted to x=56 finds no background.
        write_vram(&mut ppu, &mut cart, 0x2000 + 6, 1);
        write_vram(&mut ppu, &mut cart, 0x3f00, 0x0f);
        write_vram(&mut ppu, &mut cart, 0x3f01, 0x21);
        write_vram(&mut ppu, &mut cart, 0x3f13, 0x31);
        // PPUMASK 0x18: bg+sprites on, left-8 clipping on.
        ppu.write_reg(1, 0x18, &mut cart);
        ppu.write_oam(0, 0); // Y=0 -> visible from line 1
        ppu.write_oam(1, 2);
        ppu.write_oam(2, 0);
        ppu.write_oam(3, 48);
        ppu.v = 0;
        ppu.t = 0;
        ppu.fine_x = 0;
        render_line(&mut ppu, &cart, 1);
        assert_eq!(
            pixel(&ppu, 48, 1),
            PALETTE[0x31],
            "sprite must start at X=48"
        );
        assert_eq!(ppu.status & 0x40, 0x40, "sprite-0 hit must fire");
    }

    #[test]
    fn scrolling_crosses_nametable_and_wraps_vertically() {
        let mut ppu = Ppu::new();
        let mut cart = cartridge(Mirroring::FourScreen);
        cart.chr_write(0x10, 0xff);
        cart.chr_write(0x28, 0xff);
        for tile in 0..32 {
            write_vram(&mut ppu, &mut cart, 0x2000 + tile, 1);
            write_vram(&mut ppu, &mut cart, 0x2400 + tile, 2);
        }
        write_vram(&mut ppu, &mut cart, 0x3f00, 0x0f);
        write_vram(&mut ppu, &mut cart, 0x3f01, 0x21);
        write_vram(&mut ppu, &mut cart, 0x3f02, 0x22);
        ppu.write_reg(1, 0x0e, &mut cart);
        ppu.read_reg(2, &mut cart);
        ppu.write_reg(0, 0, &mut cart);
        ppu.write_reg(5, 4, &mut cart);
        ppu.write_reg(5, 0, &mut cart);
        ppu.v = 4;
        ppu.t = 4;
        ppu.fine_x = 4;
        render_line(&mut ppu, &cart, 0);
        assert_eq!(pixel(&ppu, 0, 0), PALETTE[0x21]);
        assert_eq!(pixel(&ppu, 3, 0), PALETTE[0x21]);
        assert_eq!(pixel(&ppu, 4, 0), PALETTE[0x21]);
        assert_eq!(pixel(&ppu, 219, 0), PALETTE[0x21]);
        assert_eq!(pixel(&ppu, 220, 0), PALETTE[0x22]);
        assert_eq!(pixel(&ppu, 251, 0), PALETTE[0x22]);
        assert_eq!(pixel(&ppu, 252, 0), PALETTE[0x22]);

        ppu.v = 0x7000 | (29 << 5);
        ppu.t = ppu.v;
        ppu.increment_y();
        assert_eq!((ppu.v >> 5) & 0x1f, 0);
        assert_ne!(ppu.v & 0x0800, 0);
    }

    #[test]
    fn mid_scanline_2006_write_changes_the_next_fetch() {
        let mut ppu = Ppu::new();
        let mut cart = Cartridge::empty();
        // Tile 1: color 1; tile 2: color 2.
        cart.chr_write(0x10, 0xFF);
        cart.chr_write(0x18, 0x00);
        cart.chr_write(0x20, 0x00);
        cart.chr_write(0x28, 0xFF);
        write_vram(&mut ppu, &mut cart, 0x2000, 1);
        write_vram(&mut ppu, &mut cart, 0x2001, 2);
        write_vram(&mut ppu, &mut cart, 0x3F00, 0x0F);
        write_vram(&mut ppu, &mut cart, 0x3F01, 0x21);
        write_vram(&mut ppu, &mut cart, 0x3F02, 0x22);
        ppu.write_reg(1, 0x0C, &mut cart);
        ppu.v = 0;
        ppu.t = 0;
        ppu.fine_x = 0;
        ppu.scanline = 0;
        ppu.dot = 0;
        ppu.advance(8, &cart); // dots 0..=7: pixels 0..=6 from tile 1
        // Mid-line: point v at coarse X=1 so the dot-8 fetch reads tile 2.
        ppu.write_reg(6, 0x20, &mut cart);
        ppu.write_reg(6, 0x01, &mut cart);
        ppu.advance(9, &cart); // dots 8..=16: pixels 7..=15
        assert_eq!(pixel(&ppu, 0, 0), PALETTE[0x21]);
        assert_eq!(pixel(&ppu, 8, 0), PALETTE[0x22]);
    }

    #[test]
    fn sprite_overflow_is_reported_after_eight_sprites() {
        let mut ppu = Ppu::new();
        let mut cart = Cartridge::empty();
        ppu.write_reg(1, 0x18, &mut cart);
        for sprite in 0..9 {
            ppu.write_oam(sprite * 4, 0);
            ppu.write_oam(sprite * 4 + 1, 0);
            ppu.write_oam(
                sprite * 4 + 3,
                u8::try_from(sprite * 8).expect("sprite position fits in u8"),
            );
        }
        render_line(&mut ppu, &cart, 1);
        // The overflow fires at dot 130 while the line renders.
        assert_eq!(ppu.status & 0x20, 0x20);
        assert_eq!(ppu.overflow_dot, None);
    }

    #[test]
    fn sprite_overflow_fires_on_evaluated_line_not_previous() {
        let mut ppu = Ppu::new();
        let mut cart = Cartridge::empty();
        ppu.write_reg(1, 0x18, &mut cart);
        for sprite in 0..9 {
            ppu.write_oam(sprite * 4, 0);
            ppu.write_oam(sprite * 4 + 1, 0);
            ppu.write_oam(
                sprite * 4 + 3,
                u8::try_from(sprite * 8).expect("sprite position fits in u8"),
            );
        }
        // Nine sprites with top=1 overflow on line 1, not line 0.
        while !(ppu.scanline == 0 && ppu.dot == 130) {
            ppu.advance(1, &cart);
        }
        ppu.advance(1, &cart);
        assert_eq!(ppu.status & 0x20, 0);
        while !(ppu.scanline == 1 && ppu.dot == 130) {
            ppu.advance(1, &cart);
        }
        ppu.advance(1, &cart);
        assert_eq!(ppu.status & 0x20, 0x20);
    }

    #[test]
    fn sprite_overflow_uses_diagonal_evaluation() {
        let mut ppu = Ppu::new();
        let mut cart = Cartridge::empty();
        ppu.write_reg(1, 0x18, &mut cart);
        for sprite in 0..8 {
            ppu.write_oam(sprite * 4, 128);
        }
        ppu.write_oam(8 * 4, 248);
        ppu.write_oam(9 * 4 + 1, 128);
        ppu.evaluate_sprites(129);
        assert_eq!(ppu.overflow_next_dot, Some(132));
    }

    #[test]
    fn loopy_scroll_increments_and_copies() {
        let mut ppu = Ppu::new();
        let cart = Cartridge::empty();
        ppu.v = 31;
        ppu.increment_x();
        assert_eq!(ppu.v, 0x0400);
        ppu.v = 0x7000 | (29 << 5);
        ppu.increment_y();
        assert_eq!(ppu.v & 0x7000, 0);
        assert_eq!((ppu.v >> 5) & 0x1f, 0);
        assert_ne!(ppu.v & 0x0800, 0);

        ppu.mask = 0x08;
        ppu.scanline = 261;
        ppu.dot = 256;
        ppu.v = 0x1234;
        ppu.t = 0x4321;
        ppu.advance(2, &cart);
        assert_eq!(ppu.v & 0x041f, ppu.t & 0x041f);
        ppu.dot = 280;
        ppu.advance(1, &cart);
        assert_eq!(ppu.v & 0x7be0, ppu.t & 0x7be0);
    }

    #[test]
    fn pre_render_vertical_copy_updates_v() {
        let mut ppu = Ppu::new();
        let cart = Cartridge::empty();
        ppu.mask = 0x18;
        ppu.scanline = 261;
        ppu.dot = 280;
        ppu.v = 0x1234;
        ppu.t = 0x4321;
        ppu.advance(1, &cart);
        assert_eq!(ppu.v & 0x7be0, ppu.t & 0x7be0);
    }

    #[test]
    fn odd_rendered_frame_skips_one_dot() {
        let mut ppu = Ppu::new();
        let cart = Cartridge::empty();
        ppu.mask = 0x08;
        ppu.scanline = 261;
        ppu.dot = 338;
        ppu.odd_frame = true;
        ppu.advance(2, &cart);
        assert_eq!((ppu.scanline, ppu.dot), (0, 0));
        assert!(!ppu.odd_frame);

        ppu.mask = 0;
        ppu.scanline = 261;
        ppu.dot = 338;
        ppu.odd_frame = true;
        ppu.advance(2, &cart);
        assert_eq!((ppu.scanline, ppu.dot), (261, 340));
        assert!(ppu.odd_frame);
    }

    #[test]
    fn golden_frame_has_expected_pixels_and_hash() {
        let mut ppu = Ppu::new();
        let mut cart = Cartridge::empty();
        cart.chr_write(0x10, 0x80);
        write_vram(&mut ppu, &mut cart, 0x2000, 1);
        write_vram(&mut ppu, &mut cart, 0x3f00, 0x0f);
        write_vram(&mut ppu, &mut cart, 0x3f01, 0x21);
        ppu.write_reg(1, 0x0e, &mut cart);
        ppu.v = 0;
        ppu.t = 0;
        ppu.fine_x = 0;
        ppu.advance(341 * 262, &cart);
        let frame = ppu.take_frame().unwrap();
        assert_eq!(pixel(&ppu, 0, 0), PALETTE[0x21]);
        assert_eq!(pixel(&ppu, 1, 0), PALETTE[0x0f]);
        assert_eq!(frame.hash, 15_117_354_486_653_184_983);
    }

    #[test]
    fn golden_frame_covers_sprites_scrolling_priority_and_overflow() {
        let mut ppu = Ppu::new();
        let mut cart = cartridge(Mirroring::FourScreen);
        for row in 0u16..8 {
            cart.chr_write(0x10 + row, 0x80);
            cart.chr_write(0x18 + row, 0);
            cart.chr_write(0x20 + row, 0);
            cart.chr_write(0x28 + row, 0x80);
        }
        for tile in 0..32 {
            write_vram(&mut ppu, &mut cart, 0x2000 + tile, 1);
            write_vram(&mut ppu, &mut cart, 0x2400 + tile, 2);
        }
        write_vram(&mut ppu, &mut cart, 0x3f00, 0x0f);
        write_vram(&mut ppu, &mut cart, 0x3f01, 0x21);
        write_vram(&mut ppu, &mut cart, 0x3f02, 0x22);
        write_vram(&mut ppu, &mut cart, 0x3f12, 0x31);
        for sprite in 0..64 {
            ppu.write_oam(sprite * 4, 0xFF);
        }
        for sprite in 0..9 {
            ppu.write_oam(sprite * 4, 0);
            ppu.write_oam(sprite * 4 + 1, 2);
            ppu.write_oam(sprite * 4 + 2, if sprite == 0 { 0x20 } else { 0 });
            ppu.write_oam(
                sprite * 4 + 3,
                if sprite == 0 {
                    4
                } else {
                    u8::try_from(sprite * 8).expect("sprite position fits in u8")
                },
            );
        }
        ppu.write_reg(1, 0x1e, &mut cart);
        ppu.v = 4;
        ppu.t = 4;
        ppu.fine_x = 4;
        ppu.advance(241 * 341 + 2, &cart);
        let frame = ppu.take_frame().unwrap();
        assert_eq!(pixel(&ppu, 4, 1), PALETTE[0x21]);
        assert_eq!(pixel(&ppu, 8, 1), PALETTE[0x31]);
        assert_eq!(pixel(&ppu, 220, 1), PALETTE[0x22]);
        assert_eq!(ppu.status & 0x60, 0x60);
        assert_eq!(frame.hash, 12_347_702_728_751_049_285);
    }

    #[test]
    fn mmc3_8x16_sprite_fetches_respect_chr_inversion() {
        // MMC3 cart: 1 KiB CHR page P starts with byte P (filled below).
        // R0=2, R1=4, R2=5, R3=6, R4=7, R5=8, $8000 bit 7 set (inverted):
        // sprite table $0000-$0FFF uses R2-R5, $1000-$1FFF uses R0/R1.
        // An 8x16 sprite with tile $10: top half (rows 0-7) from $0100
        // (R2 = page 5), bottom half (rows 8-15) from $1110 (R0 = page 2).
        // Fill page 5 with low=0xFF/high=0x00 (color 1) and page 2 with
        // low=0x00/high=0xFF (color 2); other pages stay zero.
        let mut rom = vec![0; 16 + 0x4000 + 4 * 0x2000];
        rom[0..4].copy_from_slice(b"NES\x1a");
        rom[4] = 1;
        rom[5] = 4; // 32 pages of 1 KiB
        rom[6] = 0x40; // mapper 4
        let chr_start = 16 + 0x4000;
        for page in 0..32usize {
            for offset in 0..0x400 {
                rom[chr_start + page * 0x400 + offset] = u8::try_from(page).unwrap();
            }
        }
        // Tile $10 (top half) in page 5: low plane 0xFF, high plane 0x00
        // (color 1). Tile $11 (bottom half) in page 2: low 0x00, high
        // 0xFF (color 2).
        for row in 0..8usize {
            rom[chr_start + 5 * 0x400 + 0x100 + row] = 0xFF;
            rom[chr_start + 5 * 0x400 + 0x108 + row] = 0x00;
            rom[chr_start + 2 * 0x400 + 0x110 + row] = 0x00;
            rom[chr_start + 2 * 0x400 + 0x118 + row] = 0xFF;
        }
        let mut cart = Cartridge::from_ines(&rom).unwrap();
        for (reg, value) in [(0u8, 2u8), (1, 4), (2, 5), (3, 6), (4, 7), (5, 8)] {
            cart.prg_write(0x8000, reg);
            cart.prg_write(0x8001, value);
        }
        cart.prg_write(0x8000, 0x80); // invert CHR A12
        // Verify the effective mapping first: $0100 is page 5, $1110 page 2.
        assert_eq!(cart.chr_read(0x0100, true), 0xFF);
        assert_eq!(cart.chr_read(0x1110, true), 0x00);
        let mut ppu = Ppu::new();
        ppu.write_reg(0, 0x20, &mut cart); // 8x16 sprites, sprite table $0000
        ppu.write_reg(1, 0x1E, &mut cart); // BG + sprites on, left-8 shown
        ppu.write_oam(0, 0); // Y=0 -> visible from line 1
        ppu.write_oam(1, 0x10);
        ppu.write_oam(2, 0);
        ppu.write_oam(3, 0);
        write_vram(&mut ppu, &mut cart, 0x3F00, 0x0F);
        write_vram(&mut ppu, &mut cart, 0x3F11, 0x21); // sprite palette 0, color 1
        write_vram(&mut ppu, &mut cart, 0x3F12, 0x22); // sprite palette 0, color 2
        // Line 1: top half of the sprite (rows 0-7 -> page 5, color 1).
        render_line(&mut ppu, &cart, 1);
        assert_eq!(pixel(&ppu, 0, 1), PALETTE[0x21], "top half uses R2 page 5");
        // Line 9: bottom half (rows 8-15 -> page 2, color 2).
        render_line(&mut ppu, &cart, 9);
        assert_eq!(
            pixel(&ppu, 0, 9),
            PALETTE[0x22],
            "bottom half uses R0 page 2"
        );
    }

    #[test]
    fn a12_follows_pattern_table_in_fetch_phases() {
        let mut ppu = Ppu::new();
        let mut cart = Cartridge::empty();
        // Background pattern table $1000: A12 rises on the high fetch
        // (dots 7-8 of the first 8-dot group) and falls for the next
        // nametable/attribute fetches.
        ppu.write_reg(0, 0x10, &mut cart);
        ppu.write_reg(1, 0x18, &mut cart);
        assert!(!ppu.a12());
        ppu.advance(7, &cart); // ticks dots 0..=6
        assert!(!ppu.a12());
        ppu.advance(1, &cart); // dot 7: high fetch
        assert!(ppu.a12());
        ppu.advance(1, &cart); // dot 8: still high fetch
        assert!(ppu.a12());
        ppu.advance(1, &cart); // dot 9: next nametable fetch
        assert!(!ppu.a12());

        // Sprite pattern table $1000: A12 rises on the high fetch of
        // the first sprite slot (dot 263), garbage fetches stay low.
        let mut ppu = Ppu::new();
        ppu.write_reg(0, 0x08, &mut cart);
        ppu.write_reg(1, 0x18, &mut cart);
        ppu.advance(262, &cart); // ticks dots 0..=261
        assert!(!ppu.a12());
        ppu.advance(2, &cart); // dots 262-263; dot 263 is the high fetch
        assert!(ppu.a12());
        ppu.advance(2, &cart); // dots 264-265; dot 265 is garbage again
        assert!(!ppu.a12());
    }

    #[test]
    fn scroll_wraps_from_coarse_y_27_fine_y_7() {
        // Regression probe: with v/t at coarse (0,27), fine (7,7), line 0
        // must show fine row 7 of nametable row 27, line 1 fine row 0 of
        // row 28, ..., line 9 fine row 0 of row 29, line 17 fine row 0 of
        // row 0 (after the 29 -> 0 wrap).
        let mut ppu = Ppu::new();
        let mut cart = Cartridge::empty();
        for row in 0..8 {
            cart.chr_write(0x10 + row, 0xFF); // tile 1: color 1
            cart.chr_write(0x18 + row, 0x00);
            cart.chr_write(0x20 + row, 0x00); // tile 2: color 2
            cart.chr_write(0x28 + row, 0xFF);
            cart.chr_write(0x30 + row, 0xFF); // tile 3: color 3
            cart.chr_write(0x38 + row, 0xFF);
        }
        // Fill both physical nametables (empty() is horizontal mirroring:
        // $2000/$2400 alias, $2800/$2C00 alias); the 29 -> 0 wrap toggles
        // into the second one.
        for base in [0x2000u16, 0x2800] {
            for row in 0..30u16 {
                for col in 0..32u16 {
                    let tile = match row {
                        28 => 2,
                        29 => 3,
                        _ => 1,
                    };
                    write_vram(&mut ppu, &mut cart, base + row * 32 + col, tile);
                }
            }
        }
        write_vram(&mut ppu, &mut cart, 0x3F00, 0x0F);
        write_vram(&mut ppu, &mut cart, 0x3F01, 0x21);
        write_vram(&mut ppu, &mut cart, 0x3F02, 0x22);
        write_vram(&mut ppu, &mut cart, 0x3F03, 0x23);
        ppu.write_reg(1, 0x0E, &mut cart); // BG on, left-8 shown
        ppu.write_reg(0, 0x00, &mut cart); // pattern table $0000
        ppu.v = 0x7368; // fine_y 7, coarse_y 27, coarse_x 0
        ppu.t = 0x7368;
        ppu.fine_x = 0;
        ppu.scanline = 261;
        ppu.dot = 0;
        ppu.advance(341 * 262, &cart);
        let _ = ppu.take_frame();
        assert_eq!(pixel(&ppu, 128, 0), PALETTE[0x21], "line 0: row 27");
        assert_eq!(pixel(&ppu, 128, 1), PALETTE[0x22], "line 1: row 28");
        assert_eq!(pixel(&ppu, 128, 8), PALETTE[0x22], "line 8: row 28");
        assert_eq!(pixel(&ppu, 128, 9), PALETTE[0x23], "line 9: row 29");
        assert_eq!(pixel(&ppu, 128, 16), PALETTE[0x23], "line 16: row 29");
        assert_eq!(pixel(&ppu, 128, 17), PALETTE[0x21], "line 17: row 0");
        // The first column comes from the dot-328/336 priming of the
        // previous line; it must not be transparent.
        assert_eq!(
            pixel(&ppu, 0, 0),
            PALETTE[0x21],
            "line 0 first column: row 27"
        );
        assert_eq!(
            pixel(&ppu, 0, 1),
            PALETTE[0x22],
            "line 1 first column: row 28"
        );
        assert_eq!(
            pixel(&ppu, 0, 17),
            PALETTE[0x21],
            "line 17 first column: row 0"
        );
    }

    #[test]
    fn frame_hash_is_deterministic() {
        let mut ppu = Ppu::new();
        let cart = Cartridge::empty();
        ppu.advance(341 * 262, &cart);
        let first = ppu.take_frame().unwrap();
        assert_eq!(first.width, 256);
        assert_eq!(first.height, 240);
        assert_eq!(first.rgb.len(), WIDTH * HEIGHT * 3);
        let mut ppu = Ppu::new();
        ppu.advance(341 * 262, &cart);
        assert_eq!(ppu.take_frame().unwrap().hash, first.hash);
    }

    #[test]
    fn nametable_mirroring_modes_and_3000_mirror() {
        for mirroring in [
            Mirroring::Horizontal,
            Mirroring::Vertical,
            Mirroring::FourScreen,
            Mirroring::OneScreenA,
            Mirroring::OneScreenB,
        ] {
            let mut ppu = Ppu::new();
            let mut cart = cartridge(mirroring);
            write_vram(&mut ppu, &mut cart, 0x2000, 0x10);
            write_vram(&mut ppu, &mut cart, 0x2400, 0x20);
            write_vram(&mut ppu, &mut cart, 0x2800, 0x30);
            write_vram(&mut ppu, &mut cart, 0x2c00, 0x40);
            match mirroring {
                Mirroring::Horizontal => {
                    assert_eq!(read_vram(&mut ppu, &mut cart, 0x2000), 0x20);
                    assert_eq!(read_vram(&mut ppu, &mut cart, 0x2400), 0x20);
                    assert_eq!(read_vram(&mut ppu, &mut cart, 0x2800), 0x40);
                    assert_eq!(read_vram(&mut ppu, &mut cart, 0x2c00), 0x40);
                }
                Mirroring::Vertical => {
                    assert_eq!(read_vram(&mut ppu, &mut cart, 0x2000), 0x30);
                    assert_eq!(read_vram(&mut ppu, &mut cart, 0x2800), 0x30);
                    assert_eq!(read_vram(&mut ppu, &mut cart, 0x2400), 0x40);
                    assert_eq!(read_vram(&mut ppu, &mut cart, 0x2c00), 0x40);
                }
                Mirroring::FourScreen => {
                    assert_eq!(read_vram(&mut ppu, &mut cart, 0x2000), 0x10);
                    assert_eq!(read_vram(&mut ppu, &mut cart, 0x2400), 0x20);
                    assert_eq!(read_vram(&mut ppu, &mut cart, 0x2800), 0x30);
                    assert_eq!(read_vram(&mut ppu, &mut cart, 0x2c00), 0x40);
                }
                Mirroring::OneScreenA | Mirroring::OneScreenB => {
                    // All four slots alias one physical table; the last write wins.
                    for addr in [0x2000, 0x2400, 0x2800, 0x2c00] {
                        assert_eq!(read_vram(&mut ppu, &mut cart, addr), 0x40);
                    }
                }
            }
            write_vram(&mut ppu, &mut cart, 0x3000, 0x55);
            assert_eq!(read_vram(&mut ppu, &mut cart, 0x2000), 0x55);
            write_vram(&mut ppu, &mut cart, 0x3eff, 0x66);
            assert_eq!(read_vram(&mut ppu, &mut cart, 0x2eff), 0x66);
        }
        // Pin the MMC1 arrangement mapping: one-screen A shows NT0, B shows NT1.
        assert_eq!(Ppu::nametable_index(0x2000, Mirroring::OneScreenA), 0);
        assert_eq!(Ppu::nametable_index(0x2400, Mirroring::OneScreenA), 0);
        assert_eq!(Ppu::nametable_index(0x2000, Mirroring::OneScreenB), 0x400);
        assert_eq!(Ppu::nametable_index(0x2400, Mirroring::OneScreenB), 0x400);
    }

    #[test]
    fn nametable_3000_mirror_covers_whole_range() {
        for mirroring in [
            Mirroring::Horizontal,
            Mirroring::Vertical,
            Mirroring::FourScreen,
        ] {
            let mut ppu = Ppu::new();
            let mut cart = cartridge(mirroring);
            for offset in 0..=0x0EFFu16 {
                let value = (offset % 0xF1) as u8;
                ppu.write_memory(0x3000 + offset, value, &mut cart);
                assert_eq!(ppu.read_memory(0x2000 + offset, &cart, false), value);
                assert_eq!(ppu.read_memory(0x3000 + offset, &cart, false), value);
            }
        }
    }

    #[test]
    fn palette_reads_are_not_buffered() {
        let mut ppu = Ppu::new();
        let mut cart = Cartridge::empty();
        ppu.write_reg(6, 0x3F, &mut cart);
        ppu.write_reg(6, 0x00, &mut cart);
        ppu.write_reg(7, 0x2A, &mut cart);
        ppu.write_reg(6, 0x3F, &mut cart);
        ppu.write_reg(6, 0x00, &mut cart);
        assert_eq!(ppu.read_reg(7, &mut cart), 0x2A);
    }

    #[test]
    fn palette_mirrors_and_buffered_underlay() {
        let mut ppu = Ppu::new();
        let mut cart = Cartridge::empty();
        write_vram(&mut ppu, &mut cart, 0x3f00, 0xff);
        write_vram(&mut ppu, &mut cart, 0x3f10, 0x12);
        write_vram(&mut ppu, &mut cart, 0x3f20, 0x23);
        assert_eq!(read_vram(&mut ppu, &mut cart, 0x3f00), 0x23);
        assert_eq!(read_vram(&mut ppu, &mut cart, 0x3f10), 0x23);
        assert_eq!(read_vram(&mut ppu, &mut cart, 0x3f20), 0x23);
        assert_eq!(read_vram(&mut ppu, &mut cart, 0x3fe0), 0x23);

        write_vram(&mut ppu, &mut cart, 0x2f00, 0x66);
        ppu.write_reg(6, 0x3f, &mut cart);
        ppu.write_reg(6, 0x00, &mut cart);
        assert_eq!(ppu.read_reg(7, &mut cart), 0x23);
        ppu.write_reg(6, 0x20, &mut cart);
        ppu.write_reg(6, 0x00, &mut cart);
        assert_eq!(ppu.read_reg(7, &mut cart), 0x66);
    }

    #[test]
    fn oamdata_uses_and_wraps_oamaddr() {
        let mut ppu = Ppu::new();
        let mut cart = Cartridge::empty();
        ppu.write_reg(3, 0xff, &mut cart);
        ppu.write_reg(4, 0x11, &mut cart);
        ppu.write_reg(4, 0x22, &mut cart);
        assert_eq!(ppu.read_oam(0xff), 0x11);
        assert_eq!(ppu.read_oam(0), 0x22);
        ppu.write_reg(3, 0xff, &mut cart);
        assert_eq!(ppu.read_reg(4, &mut cart), 0x11);
        assert_eq!(ppu.read_reg(4, &mut cart), 0x11);
        ppu.write_reg(4, 0x33, &mut cart);
        assert_eq!(ppu.read_oam(0xff), 0x33);
        assert_eq!(ppu.read_oam(0), 0x22);
    }

    #[test]
    fn oam_attribute_reads_mask_unused_bits() {
        let mut ppu = Ppu::new();
        let mut cart = Cartridge::empty();
        ppu.write_reg(3, 2, &mut cart);
        ppu.write_reg(4, 0xFF, &mut cart);
        ppu.write_reg(3, 2, &mut cart);
        assert_eq!(ppu.read_reg(4, &mut cart), 0xE3);
        ppu.write_reg(3, 1, &mut cart);
        ppu.write_reg(4, 0xFF, &mut cart);
        ppu.write_reg(3, 1, &mut cart);
        assert_eq!(ppu.read_reg(4, &mut cart), 0xFF);
    }

    #[test]
    fn nametable_reads_are_buffered() {
        let mut ppu = Ppu::new();
        let mut cart = Cartridge::empty();
        ppu.write_reg(6, 0x20, &mut cart);
        ppu.write_reg(6, 0x00, &mut cart);
        ppu.write_reg(7, 0x42, &mut cart);
        ppu.write_reg(6, 0x20, &mut cart);
        ppu.write_reg(6, 0x00, &mut cart);
        assert_eq!(ppu.read_reg(7, &mut cart), 0);
        assert_eq!(ppu.read_reg(7, &mut cart), 0x42);
        assert_eq!(ppu.read_reg(7, &mut cart), 0);
    }

    #[test]
    fn vram_reads_honor_increment_mode() {
        let mut ppu = Ppu::new();
        let mut cart = Cartridge::empty();
        write_vram(&mut ppu, &mut cart, 0x2000, 0x42);
        write_vram(&mut ppu, &mut cart, 0x2020, 0x24);
        ppu.write_reg(0, 0x04, &mut cart);
        ppu.write_reg(6, 0x20, &mut cart);
        ppu.write_reg(6, 0x00, &mut cart);
        assert_eq!(ppu.read_reg(7, &mut cart), 0);
        assert_eq!(ppu.read_reg(7, &mut cart), 0x42);
        assert_eq!(ppu.read_reg(7, &mut cart), 0x24);
    }

    #[test]
    fn nmi_enable_edge_is_visible_to_cpu_without_extra_delay() {
        let mut ppu = Ppu::new();
        let mut cart = Cartridge::empty();
        ppu.status = 0x80;
        ppu.write_reg(0, 0x80, &mut cart);
        assert!(ppu.take_nmi());
        assert!(!ppu.take_nmi());
        ppu.write_reg(0, 0x80, &mut cart);
        assert!(!ppu.take_nmi());
        ppu.write_reg(0, 0x00, &mut cart);
        ppu.write_reg(0, 0x80, &mut cart);
        assert!(ppu.take_nmi());
    }

    #[test]
    fn status_reads_around_vblank_follow_the_suppression_window() {
        for (dot, expected_vblank, expected_nmi) in [
            (1, false, false),
            (2, true, false),
            (3, true, true),
            (4, true, true),
        ] {
            let mut ppu = Ppu::new();
            let mut cart = Cartridge::empty();
            ppu.write_reg(0, 0x80, &mut cart);
            ppu.scanline = 241;
            ppu.dot = 0;
            ppu.advance(dot, &cart);
            let status = ppu.read_reg(2, &mut cart);
            assert_eq!(status & 0x80 != 0, expected_vblank, "read at dot {dot}");
            ppu.advance(4, &cart);
            assert_eq!(ppu.take_nmi(), expected_nmi, "NMI after dot {dot} read");
        }
    }

    #[test]
    fn vblank_requests_nmi_and_status_read_clears_it() {
        let mut ppu = Ppu::new();
        let mut cart = Cartridge::empty();
        ppu.write_reg(0, 0x80, &mut cart);
        ppu.scanline = 241;
        ppu.dot = 0;
        ppu.advance(2, &cart);
        assert!(!ppu.take_nmi());
        ppu.advance(2, &cart);
        assert!(ppu.take_nmi());
        assert!(!ppu.take_nmi());
        assert_eq!(ppu.read_reg(2, &mut cart) & 0x80, 0x80);
        assert_eq!(ppu.read_reg(2, &mut cart) & 0x80, 0);
    }
}
