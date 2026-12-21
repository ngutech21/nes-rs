use crate::bus::Bus;
use crate::cartridge::{Cartridge, CartridgeError};
use crate::cpu::{Cpu, CpuError, RESET_CYCLES};
use crate::input::Buttons;
use crate::ppu::Frame;

const MAX_STEPS_PER_FRAME: usize = 60_000;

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

    fn poll_nmi(&mut self) {
        if self.bus.take_nmi_sampled() {
            self.cpu.request_nmi();
        }
    }

    /// Executes one instruction, including pending DMA and interrupt delivery.
    ///
    /// # Errors
    /// Returns an error if the CPU encounters an unsupported opcode.
    pub fn step(&mut self) -> Result<u32, CpuError> {
        self.poll_nmi();
        self.bus.begin_cpu_step();
        let cycles = match self.cpu.step(&mut self.bus) {
            Ok(cycles) => cycles,
            Err(error) => {
                self.bus.abort_cpu_step();
                return Err(error);
            }
        };
        let dma_cycles = self.bus.take_dma_cycles();
        self.bus.finish_cpu_step(cycles);
        self.bus.clock_dma(dma_cycles);
        let total = cycles + dma_cycles;
        self.poll_nmi();
        if self.bus.apu.irq_asserted()
            || self.bus.cartridge.mmc5_irq_asserted()
            || self.bus.cartridge.mmc3_irq_asserted()
        {
            self.cpu.request_irq();
        } else {
            self.cpu.clear_irq();
        }
        Ok(total)
    }

    /// Runs instructions until a complete frame is available.
    ///
    /// A frame is 262 scanlines × 341 dots = 89,342 dots, or about 29,781
    /// CPU cycles, so at most ~15k two-cycle instructions (plus DMA stalls)
    /// fit in a frame; the budget is a generous multiple of that bound and
    /// turns a PPU desync into an error instead of an infinite loop.
    ///
    /// # Errors
    /// Returns an error if the CPU encounters an unsupported opcode or the
    /// PPU does not produce a frame within the step budget.
    pub fn run_frame(&mut self) -> Result<Frame, CpuError> {
        for _ in 0..MAX_STEPS_PER_FRAME {
            if self.bus.ppu.frame_ready() {
                return self.bus.ppu.take_frame().ok_or(CpuError::FrameNotReady);
            }
            self.step()?;
        }
        Err(CpuError::FrameNotReady)
    }

    /// Runs `count` consecutive frames, lazily, so callers do not pay for
    /// every 184 KiB `Frame` up front.
    pub fn run_frames(
        &mut self,
        count: usize,
    ) -> impl Iterator<Item = Result<Frame, CpuError>> + '_ {
        (0..count).map(|_| self.run_frame())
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

    fn machine_at_vblank() -> Nes {
        let mut nes = Nes::new();
        nes.bus.ppu.reset();
        nes.bus.ppu.advance(241 * 341 + 2, &nes.bus.cartridge);
        nes.cpu.pc = 0x0200;
        nes
    }

    fn load_program(nes: &mut Nes, program: &[u8]) {
        for (offset, byte) in program.iter().enumerate() {
            let addr = 0x0200 + u16::try_from(offset).unwrap();
            nes.bus.write(addr, *byte);
        }
    }

    #[test]
    fn nmi_follows_the_instruction_after_an_enable_write() {
        let mut nes = machine_at_vblank();
        nes.cpu.a = 0x80;
        load_program(&mut nes, &[0x8D, 0x00, 0x20, 0xEA]);

        nes.step().unwrap();
        assert_eq!(nes.cpu.pc, 0x0203);
        nes.step().unwrap();
        assert_eq!(nes.cpu.pc, 0x0204);
        nes.step().unwrap();
        assert_eq!(nes.cpu.pc, 0);
    }

    #[test]
    fn nmi_during_oam_dma_is_delivered_after_the_copy() {
        let mut nes = Nes::new();
        nes.bus.ppu.reset();
        nes.bus.ppu.advance(241 * 341, &nes.bus.cartridge);
        nes.bus.ppu.write_reg(0, 0x80, &mut nes.bus.cartridge);
        nes.cpu.a = 1;
        nes.cpu.pc = 0x0200;
        load_program(&mut nes, &[0x8D, 0x14, 0x40]);
        nes.bus.ram[0x100] = 0x77;

        nes.step().unwrap();
        assert_eq!(nes.bus.ppu.read_oam(0), 0x77);
        assert_eq!(nes.cpu.pc, 0x0203);
        assert_eq!(nes.cpu.sp, 0xFD);
        nes.step().unwrap();
        assert_eq!(nes.cpu.pc, 0);
        assert_eq!(nes.cpu.sp, 0xFA);
    }

    #[test]
    fn step_returns_cpu_errors() {
        let mut nes = Nes::new();
        nes.cpu.pc = 0x0200;
        nes.bus.write(0x0200, 0x02);
        assert_eq!(nes.step(), Err(CpuError::UnsupportedOpcode(0x02)));
    }
}
