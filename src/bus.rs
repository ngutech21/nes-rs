use crate::apu::Apu;
use crate::cartridge::Cartridge;
use crate::input::Input;
use crate::ppu::Ppu;

pub struct Bus {
    pub ram: [u8; 0x800],
    pub ppu: Ppu,
    pub apu: Apu,
    pub cartridge: Cartridge,
    pub input: Input,
    dma_cycles: u32,
}

impl Bus {
    pub fn new() -> Self {
        Self {
            ram: [0; 0x800],
            ppu: Ppu::new(),
            apu: Apu::new(),
            cartridge: Cartridge::empty(),
            input: Input::new(),
            dma_cycles: 0,
        }
    }

    pub fn reset(&mut self) {
        self.ppu.reset();
        self.apu.reset();
        self.input.reset();
        self.dma_cycles = 0;
    }

    pub fn read(&mut self, addr: u16) -> u8 {
        match addr {
            0x0000..=0x1FFF => self.ram[(addr & 0x07FF) as usize],
            0x2000..=0x3FFF => {
                let reg = (addr & 7) as u8;
                self.ppu.read_reg(reg, &mut self.cartridge)
            }
            0x4015 => self.apu.read_status(),
            0x4016 => self.input.read_player(0),
            0x4017 => self.input.read_player(1),
            0x6000..=0x7FFF => self.cartridge.prg_ram_read(addr),
            0x8000..=0xFFFF => self.cartridge.prg_read(addr),
            _ => 0,
        }
    }

    pub fn write(&mut self, addr: u16, value: u8) {
        match addr {
            0x0000..=0x1FFF => self.ram[(addr & 0x07FF) as usize] = value,
            0x2000..=0x3FFF => {
                let reg = (addr & 7) as u8;
                self.ppu.write_reg(reg, value, &mut self.cartridge);
            }
            0x4000..=0x4013 | 0x4015 | 0x4017 => self.apu.write_reg(addr, value),
            0x4014 => self.start_dma(value),
            0x4016 => self.input.write_strobe(value & 1 != 0),
            0x6000..=0x7FFF => self.cartridge.prg_ram_write(addr, value),
            0x8000..=0xFFFF => self.cartridge.prg_write(addr, value),
            _ => {}
        }
    }

    fn start_dma(&mut self, page: u8) {
        let base = (page as u16) << 8;
        for index in 0..256 {
            let value = self.read(base.wrapping_add(index));
            self.ppu.write_reg(4, value, &mut self.cartridge);
        }
        self.dma_cycles = self.dma_cycles.saturating_add(513);
    }

    pub fn take_dma_cycles(&mut self) -> u32 {
        std::mem::take(&mut self.dma_cycles)
    }

    pub fn clock(&mut self, cpu_cycles: u32) {
        self.ppu.advance(cpu_cycles.saturating_mul(3), &mut self.cartridge);
        self.apu.clock(cpu_cycles);
    }
}

impl Default for Bus {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ram_and_ppu_registers_are_mirrored() {
        let mut bus = Bus::new();
        bus.write(0x0002, 0x42);
        assert_eq!(bus.read(0x0802), 0x42);
        bus.write(0x2000, 0x80);
        assert_eq!(bus.ppu.control(), 0x80);
    }

    #[test]
    fn dma_copies_a_page_into_oam() {
        let mut bus = Bus::new();
        bus.ram[0x100] = 0x77;
        bus.write(0x4014, 0x01);
        assert_eq!(bus.ppu.read_oam(0), 0x77);
        assert_eq!(bus.take_dma_cycles(), 513);
    }

    #[test]
    fn dma_starts_at_oamaddr_and_wraps() {
        let mut bus = Bus::new();
        bus.ppu.write_reg(3, 0xfe, &mut bus.cartridge);
        bus.ram[0x100] = 0x11;
        bus.ram[0x101] = 0x22;
        bus.write(0x4014, 0x01);
        assert_eq!(bus.ppu.read_oam(0xfe), 0x11);
        assert_eq!(bus.ppu.read_oam(0xff), 0x22);
        assert_eq!(bus.ppu.read_oam(0), bus.ram[0x102]);
    }

    #[test]
    fn controller_two_is_read_from_4017() {
        let mut bus = Bus::new();
        bus.input.set_buttons(1, crate::input::Buttons::A);
        bus.write(0x4016, 1);
        bus.write(0x4016, 0);
        assert_eq!(bus.read(0x4017) & 1, 1);
    }
}
