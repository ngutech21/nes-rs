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
    dma_page: u8,
    dma_index: usize,
    dma_delay: u32,
    cpu_cycle_parity: bool,
    cpu_timing: bool,
    cpu_access_cycles: u32,
    nmi_sampled: bool,
}

impl Bus {
    #[must_use]
    pub fn new() -> Self {
        Self {
            ram: [0; 0x800],
            ppu: Ppu::new(),
            apu: Apu::new(),
            cartridge: Cartridge::empty(),
            input: Input::new(),
            dma_cycles: 0,
            dma_page: 0,
            dma_index: 0,
            dma_delay: 0,
            cpu_cycle_parity: false,
            cpu_timing: false,
            cpu_access_cycles: 0,
            nmi_sampled: false,
        }
    }

    pub fn reset(&mut self) {
        self.ppu.reset();
        self.apu.reset();
        self.input.reset();
        self.dma_cycles = 0;
        self.dma_page = 0;
        self.dma_index = 0;
        self.dma_delay = 0;
        self.cpu_cycle_parity = false;
        self.cpu_timing = false;
        self.cpu_access_cycles = 0;
        self.nmi_sampled = false;
    }

    pub const fn begin_cpu_step(&mut self) {
        self.cpu_timing = true;
        self.cpu_access_cycles = 0;
    }

    pub fn finish_cpu_step(&mut self, cycles: u32) {
        self.cpu_timing = false;
        debug_assert!(self.cpu_access_cycles <= cycles);
        let remaining = cycles.saturating_sub(self.cpu_access_cycles);
        self.cpu_access_cycles = 0;
        self.clock(remaining);
    }

    /// Ends timing for an aborted instruction (e.g. unsupported opcode),
    /// which has no declared cycle count to clock a remainder from.
    pub const fn abort_cpu_step(&mut self) {
        self.cpu_timing = false;
        self.cpu_access_cycles = 0;
    }

    fn cpu_access(&mut self) {
        if self.cpu_timing {
            self.clock(1);
            self.cpu_access_cycles += 1;
        }
    }

    pub fn read(&mut self, addr: u16) -> u8 {
        self.cpu_access();
        self.read_inner(addr)
    }

    fn read_inner(&mut self, addr: u16) -> u8 {
        // MMC5 scanline counter resets on vector fetches.
        if addr == 0xFFFA || addr == 0xFFFB {
            self.cartridge.mmc5_reset_scanline();
        }
        match addr {
            0x0000..=0x1FFF => self.ram[(addr & 0x07FF) as usize],
            0x2000..=0x3FFF => {
                let reg = (addr & 7) as u8;
                self.ppu.read_reg(reg, &mut self.cartridge)
            }
            0x4015 => self.apu.read_status(),
            0x4016 => self.input.read_player(0),
            0x4017 => self.input.read_player(1),
            0x5000..=0x5FFF => self.cartridge.mmc5_read(addr),
            0x6000..=0xFFFF => self.cartridge.cpu_read(addr),
            _ => 0,
        }
    }

    pub fn write(&mut self, addr: u16, value: u8) {
        self.cpu_access();
        self.write_inner(addr, value);
    }

    fn write_inner(&mut self, addr: u16, value: u8) {
        match addr {
            0x0000..=0x1FFF => self.ram[(addr & 0x07FF) as usize] = value,
            0x2000..=0x3FFF => {
                // Only the fully-decoded addresses are monitored by MMC5.
                if addr == 0x2000 || addr == 0x2001 {
                    self.cartridge.mmc5_ppu_write(addr, value);
                }
                let reg = (addr & 7) as u8;
                self.ppu.write_reg(reg, value, &mut self.cartridge);
            }
            0x4000..=0x4013 | 0x4015 | 0x4017 => self.apu.write_reg(addr, value),
            0x4014 => self.start_dma(value),
            0x4016 => self.input.write_strobe(value & 1 != 0),
            0x5000..=0x5FFF => self.cartridge.mmc5_write(addr, value),
            0x6000..=0xFFFF => self.cartridge.cpu_write(addr, value),
            _ => {}
        }
    }

    fn start_dma(&mut self, page: u8) {
        let idle_cycles = 1 + u32::from(self.cpu_cycle_parity);
        self.dma_page = page;
        self.dma_index = 0;
        self.dma_delay = idle_cycles;
        self.dma_cycles = self.dma_cycles.saturating_add(512 + idle_cycles);
    }

    pub fn take_dma_cycles(&mut self) -> u32 {
        std::mem::take(&mut self.dma_cycles)
    }

    pub(crate) fn clock_dma(&mut self, cycles: u32) {
        // One or two idle cycles, then 256 source-read/OAM-write pairs.
        let mut remaining = cycles;
        while remaining > 0 && self.dma_delay > 0 {
            self.clock(1);
            self.dma_delay -= 1;
            remaining -= 1;
        }
        while remaining >= 2 && self.dma_index < 256 {
            let base = u16::from(self.dma_page) << 8;
            self.clock(1);
            let offset = u16::try_from(self.dma_index).expect("DMA index is bounded by 256");
            let value = self.read_inner(base.wrapping_add(offset));
            self.clock(1);
            self.ppu.write_reg(4, value, &mut self.cartridge);
            self.dma_index += 1;
            remaining -= 2;
        }
    }

    pub(crate) fn take_nmi_sampled(&mut self) -> bool {
        std::mem::take(&mut self.nmi_sampled)
    }

    pub fn clock(&mut self, cpu_cycles: u32) {
        if cpu_cycles & 1 != 0 {
            self.cpu_cycle_parity = !self.cpu_cycle_parity;
        }
        // Sample once per CPU clock, including clocks inside OAM DMA.
        // One dot at a time so MMC5 scanline detection can fire at dot 4.
        for _ in 0..cpu_cycles {
            for _ in 0..3 {
                self.ppu.advance(1, &self.cartridge);
                if self.ppu.take_nmi() {
                    self.nmi_sampled = true;
                }
                // shortcut: MMC5/MMC3 scanline detection at dot 4 while
                // rendering, instead of hardware's PPU nametable-read
                // detection (MMC5) or filtered A12 rising edge (MMC3);
                // upgrade if rendering toggled mid-frame drifts or MMC3
                // IRQs mis-time against swapped pattern tables.
                if self.ppu.dot() == 4 && (self.ppu.scanline() < 241 || self.ppu.scanline() == 261)
                {
                    if self.ppu.is_rendering() {
                        self.cartridge.mmc5_scanline();
                        // Visible scanlines only: a pre-render dot-4 tick
                        // would clock before its sprite fetches (dot 256+)
                        // and break the 241-clocks-per-frame count.
                        if self.ppu.scanline() < 241 {
                            self.cartridge.mmc3_scanline();
                        }
                    } else {
                        self.cartridge.mmc5_clear_frame();
                    }
                }
            }
        }
        self.apu.clock(cpu_cycles);
        // Service a DMC sample-byte fetch requested during the clock.
        // shortcut: no CPU stall or read-conflict modelling; upgrade when a
        // target game needs DMC-IRQ timing accuracy.
        if let Some(addr) = self.apu.dmc_take_fetch() {
            let byte = self.read_inner(addr);
            self.apu.dmc_feed(byte);
        }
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
        assert_eq!(bus.ppu.read_oam(0), 0);
        let cycles = bus.take_dma_cycles();
        assert_eq!(cycles, 513);
        bus.clock_dma(cycles);
        assert_eq!(bus.ppu.read_oam(0), 0x77);
    }

    #[test]
    fn dma_starts_at_oamaddr_and_wraps() {
        let mut bus = Bus::new();
        bus.ppu.write_reg(3, 0xfe, &mut bus.cartridge);
        bus.ram[0x100] = 0x11;
        bus.ram[0x101] = 0x22;
        bus.write(0x4014, 0x01);
        let cycles = bus.take_dma_cycles();
        bus.clock_dma(cycles);
        assert_eq!(bus.ppu.read_oam(0xfe), 0x11);
        assert_eq!(bus.ppu.read_oam(0xff), 0x22);
        assert_eq!(bus.ppu.read_oam(0), bus.ram[0x102]);
    }

    #[test]
    fn dma_uses_an_extra_cycle_on_odd_cpu_cycles() {
        let mut bus = Bus::new();
        bus.clock(1);
        bus.write(0x4014, 0x01);
        let cycles = bus.take_dma_cycles();
        assert_eq!(cycles, 514);
        bus.clock_dma(cycles);
        assert_eq!(bus.dma_index, 256);
    }

    #[test]
    fn vblank_nmi_waits_for_the_cpu_sampling_phase() {
        let mut bus = Bus::new();
        bus.ppu.write_reg(0, 0x80, &mut bus.cartridge);
        bus.ppu.advance(241 * 341, &bus.cartridge);
        assert!(!bus.take_nmi_sampled());
        bus.clock(1);
        assert!(!bus.take_nmi_sampled());
        bus.clock(1);
        assert!(bus.take_nmi_sampled());
    }

    #[test]
    fn dmc_fetches_a_sample_byte_from_prg() {
        // One 16 KiB PRG page whose first byte is $FF; $C000 maps to offset 0.
        let mut data = vec![0; 16 + 0x4000];
        data[0..4].copy_from_slice(b"NES\x1A");
        data[4] = 1;
        data[16] = 0xFF;
        let mut bus = Bus::new();
        bus.cartridge = crate::cartridge::Cartridge::from_ines(&data).unwrap();
        bus.write(0x4010, 0x8F); // rate $F, IRQ enabled
        bus.write(0x4012, 0x00); // $C000
        bus.write(0x4013, 0x00); // 1 byte
        bus.write(0x4015, 0x10); // start
        bus.clock(1); // fetch request serviced by the bus
        assert!(bus.apu.irq_asserted());
        bus.clock(54); // first delta bit of $FF
        assert_eq!(bus.apu.channel_levels()[4], 2);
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
