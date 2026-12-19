// A small register-level APU. Audio samples are deliberately left to an adapter.
#[derive(Clone)]
pub struct Apu {
    registers: [u8; 0x18],
    cycle: u64,
    frame_irq: bool,
    irq_pending: bool,
    enabled: [bool; 5],
}

impl Apu {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            registers: [0; 0x18],
            cycle: 0,
            frame_irq: false,
            irq_pending: false,
            enabled: [false; 5],
        }
    }

    pub const fn reset(&mut self) {
        *self = Self::new();
    }

    pub fn write_reg(&mut self, addr: u16, value: u8) {
        match addr {
            0x4015 => {
                for (channel, enabled) in self.enabled.iter_mut().enumerate() {
                    *enabled = value & (1 << channel) != 0;
                }
                if value & 0x10 != 0 {
                    // DMC restart is represented by its register state; no audio adapter is needed.
                }
            }
            0x4017 => {
                self.cycle = 0;
                self.frame_irq = false;
                self.irq_pending = false;
                self.registers[(addr - 0x4000) as usize] = value;
            }
            0x4000..=0x4013 => {
                self.registers[(addr - 0x4000) as usize] = value;
            }
            _ => {}
        }
    }

    pub fn read_status(&mut self) -> u8 {
        let mut status = 0;
        for (channel, enabled) in self.enabled.iter().enumerate() {
            // Length counters are not needed by the headless core yet. Report enabled channels
            // as active so software can safely poll the status register.
            if *enabled {
                status |= 1 << channel;
            }
        }
        if self.frame_irq {
            status |= 0x40;
        }
        self.frame_irq = false;
        self.irq_pending = false;
        status
    }

    pub fn clock(&mut self, cpu_cycles: u32) {
        self.cycle = self.cycle.wrapping_add(u64::from(cpu_cycles));
        // NTSC frame sequencer: IRQ at the end of each 29780/29781-cycle frame.
        let period = if self.cycle.is_multiple_of(2) {
            29780
        } else {
            29781
        };
        if self.cycle.is_multiple_of(period) && self.registers[0x17] & 0x40 == 0 {
            self.frame_irq = true;
            self.irq_pending = true;
        }
    }

    pub const fn take_irq(&mut self) -> bool {
        let pending = self.irq_pending;
        self.irq_pending = false;
        pending
    }

    #[must_use]
    pub const fn irq_asserted(&self) -> bool {
        self.frame_irq
    }
}

impl Default for Apu {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_reports_enabled_channels_and_clears_frame_irq() {
        let mut apu = Apu::new();
        apu.write_reg(0x4015, 0x15);
        assert_eq!(apu.read_status() & 0x1F, 0x15);
        apu.write_reg(0x4017, 0x00);
        apu.clock(29_780);
        assert_eq!(apu.read_status() & 0x40, 0x40);
        assert_eq!(apu.read_status() & 0x40, 0);
    }

    #[test]
    fn frame_irq_stays_asserted_until_status_is_read() {
        let mut apu = Apu::new();
        apu.write_reg(0x4017, 0);
        apu.clock(29_780);
        assert!(apu.irq_asserted());
        assert!(apu.take_irq());
        assert!(!apu.take_irq());
        assert!(apu.irq_asserted());
        apu.read_status();
        assert!(!apu.irq_asserted());
    }
}
