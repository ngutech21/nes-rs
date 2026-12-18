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
    [84, 84, 84], [0, 30, 116], [8, 16, 144], [48, 0, 136], [68, 0, 100], [92, 0, 48], [84, 4, 0], [60, 24, 0],
    [32, 42, 0], [8, 58, 0], [0, 64, 0], [0, 60, 0], [0, 50, 60], [0, 0, 0], [0, 0, 0], [0, 0, 0],
    [188, 188, 188], [0, 120, 244], [48, 60, 244], [112, 24, 244], [176, 0, 236], [228, 0, 136], [228, 32, 0], [204, 60, 0],
    [120, 70, 0], [32, 120, 0], [8, 134, 0], [0, 134, 0], [0, 132, 24], [0, 112, 112], [0, 0, 0], [0, 0, 0],
    [236, 236, 236], [76, 154, 236], [120, 124, 236], [176, 98, 236], [228, 84, 236], [236, 88, 180], [236, 106, 76], [228, 136, 20],
    [160, 90, 0], [104, 150, 0], [56, 184, 0], [0, 194, 0], [0, 184, 56], [0, 168, 168], [0, 0, 0], [0, 0, 0],
    [236, 236, 236], [168, 204, 236], [188, 188, 236], [212, 178, 236], [236, 174, 236], [236, 174, 212], [236, 180, 176], [228, 196, 144],
    [204, 160, 120], [180, 184, 120], [168, 204, 120], [168, 224, 144], [160, 228, 160], [160, 228, 204], [160, 200, 200], [0, 0, 0],
];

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
    nmi_pending: bool,
    frame_ready: bool,
    framebuffer: Vec<u8>,
}

impl Ppu {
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
            nmi_pending: false,
            frame_ready: false,
            framebuffer: vec![0; WIDTH * HEIGHT * 3],
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }

    pub fn control(&self) -> u8 {
        self.control
    }

    pub fn read_oam(&self, index: usize) -> u8 {
        self.oam[index & 0xFF]
    }

    pub fn write_oam(&mut self, index: usize, value: u8) {
        self.oam[index & 0xFF] = value;
    }

    pub fn frame_ready(&self) -> bool {
        self.frame_ready
    }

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

    fn palette_index(addr: u16) -> usize {
        let mut index = (addr & 0x1F) as usize;
        if index >= 0x10 && index & 3 == 0 {
            index -= 0x10;
        }
        index
    }

    fn nametable_index(addr: u16, mirroring: Mirroring) -> usize {
        let offset = (addr - 0x2000) as usize;
        let table = offset >> 10;
        let within = offset & 0x3FF;
        let physical = match mirroring {
            Mirroring::Horizontal => table >> 1,
            Mirroring::Vertical => table & 1,
            Mirroring::FourScreen => table,
        };
        physical << 10 | within
    }

    fn read_memory(&self, addr: u16, cart: &Cartridge) -> u8 {
        match addr & 0x3FFF {
            0x0000..=0x1FFF => cart.chr_read(addr),
            0x2000..=0x3EFF => self.nametables[Self::nametable_index(addr, cart.mirroring())],
            0x3F00..=0x3FFF => self.palette[Self::palette_index(addr)],
            _ => 0,
        }
    }

    fn write_memory(&mut self, addr: u16, value: u8, cart: &mut Cartridge) {
        match addr & 0x3FFF {
            0x0000..=0x1FFF => cart.chr_write(addr, value),
            0x2000..=0x3EFF => {
                let index = Self::nametable_index(addr, cart.mirroring());
                self.nametables[index] = value;
            }
            0x3F00..=0x3FFF => self.palette[Self::palette_index(addr)] = value,
            _ => {}
        }
    }

    fn increment_addr(&mut self) {
        let amount = if self.control & 0x04 != 0 { 32 } else { 1 };
        self.v = self.v.wrapping_add(amount) & 0x7FFF;
    }

    pub fn read_reg(&mut self, reg: u8, cart: &mut Cartridge) -> u8 {
        match reg & 7 {
            2 => {
                let result = self.status;
                self.status &= !0x80;
                self.write_toggle = false;
                result
            }
            4 => self.oam[self.oam_addr as usize],
            7 => {
                let addr = self.v & 0x3FFF;
                let result;
                if addr >= 0x3F00 {
                    result = self.palette[Self::palette_index(addr)];
                    self.data_buffer = self.read_memory(addr - 0x1000, cart);
                } else {
                    result = self.data_buffer;
                    self.data_buffer = self.read_memory(addr, cart);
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
                self.control = value;
                self.t = (self.t & !0x0C00) | ((value as u16 & 3) << 10);
                if value & 0x80 != 0 && self.status & 0x80 != 0 {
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
                if !self.write_toggle {
                    self.t = (self.t & !0x001F) | (value as u16 >> 3);
                    self.fine_x = value & 7;
                } else {
                    self.t = (self.t & !0x73E0)
                        | ((value as u16 & 7) << 12)
                        | ((value as u16 & 0xF8) << 2);
                }
                self.write_toggle = !self.write_toggle;
            }
            6 => {
                if !self.write_toggle {
                    self.t = (self.t & 0x00FF) | ((value as u16 & 0x3F) << 8);
                } else {
                    self.t = (self.t & 0xFF00) | value as u16;
                    self.v = self.t;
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

    fn increment_x(&mut self) {
        if self.v & 0x001F == 31 {
            self.v &= !0x001F;
            self.v ^= 0x0400;
        } else {
            self.v += 1;
        }
    }

    fn increment_y(&mut self) {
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

    fn copy_horizontal(&mut self) {
        self.v = (self.v & !0x041F) | (self.t & 0x041F);
    }

    fn copy_vertical(&mut self) {
        self.v = (self.v & !0x7BE0) | (self.t & 0x7BE0);
    }

    fn background_pixel(&self, cart: &Cartridge, x: usize) -> (u8, bool) {
        if self.mask & 0x08 == 0 || (x < 8 && self.mask & 0x04 == 0) {
            return (self.palette[0] & 0x3F, false);
        }
        let coarse_x = (self.v & 0x1F) as usize;
        let coarse_y = ((self.v >> 5) & 0x1F) as usize;
        let fine_y = ((self.v >> 12) & 7) as usize;
        let base_table = (self.v >> 10) & 3;
        let pixel = x + self.fine_x as usize;
        let tile_x = coarse_x + pixel / 8;
        let table = base_table ^ (((tile_x / 32) & 1) as u16);
        let tile_x = tile_x & 31;
        let within_x = pixel & 7;
        let nt_addr = 0x2000 | (table << 10) | ((coarse_y * 32 + tile_x) as u16);
        let tile = self.read_memory(nt_addr, cart);
        let attr_addr = 0x2000 | (table << 10) | 0x03C0 | (((coarse_y / 4) * 8 + tile_x / 4) as u16);
        let attr = self.read_memory(attr_addr, cart);
        let shift = ((coarse_y & 2) << 1) | (tile_x & 2);
        let palette_high = (attr >> shift) & 3;
        let pattern_base = if self.control & 0x10 != 0 { 0x1000 } else { 0 };
        let pattern_addr = pattern_base | (tile as u16 * 16 + fine_y as u16);
        let low = self.read_memory(pattern_addr, cart);
        let high = self.read_memory(pattern_addr + 8, cart);
        let bit = 7 - within_x;
        let color = ((low >> bit) & 1) | (((high >> bit) & 1) << 1);
        if color == 0 {
            (self.palette[0] & 0x3F, false)
        } else {
            (((palette_high << 2) | color) as u8, true)
        }
    }

    fn render_scanline(&mut self, cart: &mut Cartridge) {
        if self.scanline >= HEIGHT as u16 {
            return;
        }
        let y = self.scanline as usize;
        let mut bg_colors = [0u8; WIDTH];
        let mut bg_opaque = [false; WIDTH];
        for x in 0..WIDTH {
            let (color, opaque) = self.background_pixel(cart, x);
            bg_colors[x] = color;
            bg_opaque[x] = opaque;
        }

        let height: i16 = if self.control & 0x20 != 0 { 16 } else { 8 };
        let mut selected = [false; 64];
        let mut count = 0;
        for sprite in 0..64 {
            let top = self.oam[sprite * 4] as i16 + 1;
            let line = self.scanline as i16;
            if line >= top && line < top + height {
                if count < 8 {
                    selected[sprite] = true;
                    count += 1;
                } else {
                    self.status |= 0x20;
                }
            }
        }
        let mut sprite_colors = [0u8; WIDTH];
        let mut sprite_opaque = [false; WIDTH];
        let mut sprite_behind = [false; WIDTH];
        let mut sprite_zero = [false; WIDTH];
        if self.mask & 0x10 != 0 {
            for sprite in 0..64 {
                if !selected[sprite] {
                    continue;
                }
                let top = self.oam[sprite * 4] as i16 + 1;
                let left = self.oam[sprite * 4 + 3] as usize;
                let tile = self.oam[sprite * 4 + 1];
                let attr = self.oam[sprite * 4 + 2];
                let mut row = (self.scanline as i16 - top) as usize;
                if attr & 0x80 != 0 {
                    row = (height - 1) as usize - row;
                }
                let (pattern_base, tile_index) = if height == 16 {
                    (((tile & 1) as u16) * 0x1000, (tile & 0xFE) as u16 + (row / 8) as u16)
                } else {
                    (if self.control & 0x08 != 0 { 0x1000 } else { 0 }, tile as u16)
                };
                let row_in_tile = row & 7;
                let pattern_addr = pattern_base | (tile_index * 16 + row_in_tile as u16);
                let low = self.read_memory(pattern_addr, cart);
                let high = self.read_memory(pattern_addr + 8, cart);
                for col in 0..8 {
                    let x = left + col;
                    if x >= WIDTH || (x < 8 && self.mask & 0x02 == 0) {
                        continue;
                    }
                    let source_col = if attr & 0x40 != 0 { 7 - col } else { col };
                    let bit = 7 - source_col;
                    let color = ((low >> bit) & 1) | (((high >> bit) & 1) << 1);
                    if color == 0 || sprite_opaque[x] {
                        continue;
                    }
                    sprite_opaque[x] = true;
                    sprite_colors[x] = (0x10 | ((attr & 3) << 2) | color) as u8;
                    sprite_behind[x] = attr & 0x20 != 0;
                    sprite_zero[x] = sprite == 0;
                }
            }
        }

        for x in 0..WIDTH {
            let mut color = bg_colors[x];
            if sprite_opaque[x] && (!bg_opaque[x] || !sprite_behind[x]) {
                color = self.palette[Self::palette_index(0x3F00 | sprite_colors[x] as u16)] & 0x3F;
            } else if bg_opaque[x] {
                color = self.palette[Self::palette_index(0x3F00 | bg_colors[x] as u16)] & 0x3F;
            } else {
                color = self.palette[0] & 0x3F;
            }
            if sprite_zero[x] && bg_opaque[x] && x < 255 && self.mask & 0x18 == 0x18 {
                self.status |= 0x40;
            }
            let rgb = PALETTE[color as usize & 0x3F];
            let offset = (y * WIDTH + x) * 3;
            self.framebuffer[offset..offset + 3].copy_from_slice(&rgb);
        }
    }

    fn tick(&mut self, cart: &mut Cartridge) {
        if self.scanline < HEIGHT as u16 && self.dot == 0 {
            self.render_scanline(cart);
        }
        if self.scanline < HEIGHT as u16 && self.dot == 256 && self.mask & 0x18 != 0 {
            self.increment_y();
        }
        if self.scanline < HEIGHT as u16 && self.dot == 257 && self.mask & 0x18 != 0 {
            self.copy_horizontal();
        }
        if self.scanline == 241 && self.dot == 1 {
            self.status |= 0x80;
            self.frame_ready = true;
            if self.control & 0x80 != 0 {
                self.nmi_pending = true;
            }
        }
        if self.scanline == 261 {
            if self.dot == 1 {
                self.status &= !0xE0;
            }
            if (280..=304).contains(&self.dot) && self.mask & 0x18 != 0 {
                self.copy_vertical();
            }
        }
        self.dot += 1;
        if self.dot == 341 {
            self.dot = 0;
            self.scanline += 1;
            if self.scanline == 262 {
                self.scanline = 0;
            }
        }
    }

    pub fn advance(&mut self, dots: u32, cart: &mut Cartridge) {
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
    let mut value = 0xCBF29CE484222325u64;
    for byte in bytes {
        value ^= *byte as u64;
        value = value.wrapping_mul(0x100000001B3);
    }
    value
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_hash_is_deterministic() {
        let mut ppu = Ppu::new();
        let mut cart = Cartridge::empty();
        ppu.advance(341 * 262, &mut cart);
        let first = ppu.take_frame().unwrap();
        assert_eq!(first.width, 256);
        assert_eq!(first.height, 240);
        assert_eq!(first.rgb.len(), WIDTH * HEIGHT * 3);
        let mut ppu = Ppu::new();
        ppu.advance(341 * 262, &mut cart);
        assert_eq!(ppu.take_frame().unwrap().hash, first.hash);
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
    fn vblank_requests_nmi_and_status_read_clears_it() {
        let mut ppu = Ppu::new();
        let mut cart = Cartridge::empty();
        ppu.write_reg(0, 0x80, &mut cart);
        ppu.scanline = 241;
        ppu.dot = 0;
        ppu.advance(2, &mut cart);
        assert!(ppu.take_nmi());
        assert!(!ppu.take_nmi());
        assert_eq!(ppu.read_reg(2, &mut cart) & 0x80, 0x80);
        assert_eq!(ppu.read_reg(2, &mut cart) & 0x80, 0);
    }
}
