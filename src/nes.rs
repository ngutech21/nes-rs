use crate::bus::Bus;
use crate::cartridge::{Cartridge, CartridgeError};
use crate::cpu::{Cpu, CpuError, RESET_CYCLES};
use crate::input::Buttons;
use crate::ppu::Frame;

pub struct Nes {
    pub cpu: Cpu,
    pub bus: Bus,
}

impl Nes {
    #[must_use]
    pub fn new() -> Self {
        let mut nes = Self {
            cpu: Cpu::new(),
            bus: Bus::new(),
        };
        nes.reset();
        nes
    }

    /// Creates a machine from an iNES image.
    ///
    /// # Errors
    /// Returns an error if the ROM cannot be parsed.
    pub fn from_rom(data: &[u8]) -> Result<Self, CartridgeError> {
        let mut nes = Self::new();
        nes.load_rom(data)?;
        Ok(nes)
    }

    /// Replaces the cartridge and resets the machine.
    ///
    /// # Errors
    /// Returns an error if the ROM cannot be parsed.
    pub fn load_rom(&mut self, data: &[u8]) -> Result<(), CartridgeError> {
        self.bus.cartridge = Cartridge::from_ines(data)?;
        self.reset();
        Ok(())
    }

    pub fn reset(&mut self) {
        self.bus.reset();
        self.cpu.reset(&mut self.bus);
        self.bus.clock(RESET_CYCLES);
    }

    /// Executes one instruction, including pending DMA and interrupt delivery.
    ///
    /// # Errors
    /// Returns an error if the CPU encounters an unsupported opcode.
    pub fn step(&mut self) -> Result<u32, CpuError> {
        self.bus.begin_cpu_step();
        let cycles = match self.cpu.step(&mut self.bus) {
            Ok(cycles) => cycles,
            Err(error) => {
                self.bus.finish_cpu_step(0);
                return Err(error);
            }
        };
        let dma_cycles = self.bus.take_dma_cycles();
        self.bus.finish_cpu_step(cycles);
        self.bus.clock_dma(dma_cycles);
        let total = cycles + dma_cycles;
        if self.bus.ppu.take_nmi_for_cpu() {
            self.cpu.request_nmi();
        }
        if self.bus.apu.irq_asserted() {
            self.cpu.request_irq();
        } else {
            self.cpu.clear_irq();
        }
        Ok(total)
    }

    /// Runs instructions until a complete frame is available.
    ///
    /// # Errors
    /// Returns an error if the CPU encounters an unsupported opcode.
    ///
    /// # Panics
    /// Panics if the PPU reports a ready frame but cannot produce it.
    pub fn run_frame(&mut self) -> Result<Frame, CpuError> {
        while !self.bus.ppu.frame_ready() {
            self.step()?;
        }
        Ok(self.bus.ppu.take_frame().expect("frame was ready"))
    }

    /// Runs and returns `count` consecutive frames.
    ///
    /// # Errors
    /// Returns an error if the CPU encounters an unsupported opcode.
    pub fn run_frames(&mut self, count: usize) -> Result<Vec<Frame>, CpuError> {
        (0..count).map(|_| self.run_frame()).collect()
    }

    pub fn read_memory(&mut self, addr: u16) -> u8 {
        self.bus.read(addr)
    }

    #[must_use]
    pub fn framebuffer(&self) -> &[u8] {
        self.bus.ppu.framebuffer()
    }

    pub fn set_controller(&mut self, player: u8, buttons: Buttons) {
        self.bus.input.set_buttons(player, buttons);
    }
}

impl Default for Nes {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn step_returns_cpu_errors() {
        let mut nes = Nes::new();
        nes.cpu.pc = 0x0200;
        nes.bus.write(0x0200, 0x02);
        assert_eq!(nes.step(), Err(CpuError::UnsupportedOpcode(0x02)));
    }
}
