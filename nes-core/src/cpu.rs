use crate::bus::Bus;
use std::error::Error;
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CpuError {
    UnsupportedOpcode(u8),
    /// The PPU did not signal a ready frame within the step budget.
    FrameNotReady,
}

impl fmt::Display for CpuError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedOpcode(opcode) => write!(f, "unsupported opcode 0x{opcode:02X}"),
            Self::FrameNotReady => write!(f, "PPU did not produce a frame within the step budget"),
        }
    }
}

impl Error for CpuError {}

pub const CARRY: u8 = 0x01;
pub const ZERO: u8 = 0x02;
pub const INTERRUPT: u8 = 0x04;
pub const DECIMAL: u8 = 0x08;
pub const BREAK: u8 = 0x10;
pub const UNUSED: u8 = 0x20;
pub const OVERFLOW: u8 = 0x40;
pub const NEGATIVE: u8 = 0x80;

pub(crate) const RESET_CYCLES: u32 = 7;

#[derive(Clone, Copy)]
enum Mode {
    Immediate,
    ZeroPage,
    ZeroPageX,
    ZeroPageY,
    Absolute,
    AbsoluteX,
    AbsoluteY,
    IndirectX,
    IndirectY,
}

pub struct Cpu {
    pub a: u8,
    pub x: u8,
    pub y: u8,
    pub sp: u8,
    pub pc: u16,
    pub status: u8,
    pub cycles: u64,
    nmi_pending: bool,
    irq_pending: bool,
    // Set when CLI/PLP/RTI clears I: hardware polls with the old I, so the
    // next instruction runs before a pending IRQ is taken.
    irq_poll_delay: bool,
}

impl Cpu {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            a: 0,
            x: 0,
            y: 0,
            sp: 0xFD,
            pc: 0,
            status: INTERRUPT | UNUSED,
            cycles: 0,
            nmi_pending: false,
            irq_pending: false,
            irq_poll_delay: false,
        }
    }

    pub fn reset(&mut self, bus: &mut Bus) {
        self.sp = 0xFD;
        self.status = INTERRUPT | UNUSED;
        self.pc = Self::read16(bus, 0xFFFC);
        self.nmi_pending = false;
        self.irq_pending = false;
        self.irq_poll_delay = false;
        self.cycles = u64::from(RESET_CYCLES);
    }

    pub const fn request_nmi(&mut self) {
        self.nmi_pending = true;
    }

    pub const fn request_irq(&mut self) {
        self.irq_pending = true;
    }

    pub(crate) const fn clear_irq(&mut self) {
        self.irq_pending = false;
    }

    fn read16(bus: &mut Bus, addr: u16) -> u16 {
        let low = u16::from(bus.read(addr));
        let high = u16::from(bus.read(addr.wrapping_add(1)));
        low | high << 8
    }

    fn read16_zero_page(bus: &mut Bus, addr: u8) -> u16 {
        let low = u16::from(bus.read(u16::from(addr)));
        let high = u16::from(bus.read(u16::from(addr.wrapping_add(1))));
        low | high << 8
    }

    fn fetch(&mut self, bus: &mut Bus) -> u8 {
        let value = bus.read(self.pc);
        self.pc = self.pc.wrapping_add(1);
        value
    }

    fn fetch16(&mut self, bus: &mut Bus) -> u16 {
        let low = u16::from(self.fetch(bus));
        let high = u16::from(self.fetch(bus));
        low | high << 8
    }

    fn push(&mut self, bus: &mut Bus, value: u8) {
        bus.write(0x0100 | u16::from(self.sp), value);
        self.sp = self.sp.wrapping_sub(1);
    }

    fn pop(&mut self, bus: &mut Bus) -> u8 {
        self.sp = self.sp.wrapping_add(1);
        bus.read(0x0100 | u16::from(self.sp))
    }

    fn push16(&mut self, bus: &mut Bus, value: u16) {
        let [high, low] = value.to_be_bytes();
        self.push(bus, high);
        self.push(bus, low);
    }

    fn pop16(&mut self, bus: &mut Bus) -> u16 {
        let low = u16::from(self.pop(bus));
        let high = u16::from(self.pop(bus));
        low | high << 8
    }

    const fn set_zn(&mut self, value: u8) {
        self.status = (self.status & !(ZERO | NEGATIVE))
            | if value == 0 { ZERO } else { 0 }
            | if value & 0x80 != 0 { NEGATIVE } else { 0 };
    }

    const fn flag(&self, flag: u8) -> bool {
        self.status & flag != 0
    }

    const fn set_flag(&mut self, flag: u8, value: bool) {
        if value {
            self.status |= flag;
        } else {
            self.status &= !flag;
        }
    }

    fn address(&mut self, bus: &mut Bus, mode: Mode) -> (u16, bool) {
        match mode {
            Mode::Immediate => {
                let addr = self.pc;
                self.pc = self.pc.wrapping_add(1);
                (addr, false)
            }
            Mode::ZeroPage => (u16::from(self.fetch(bus)), false),
            Mode::ZeroPageX => (u16::from(self.fetch(bus).wrapping_add(self.x)), false),
            Mode::ZeroPageY => (u16::from(self.fetch(bus).wrapping_add(self.y)), false),
            Mode::Absolute => (self.fetch16(bus), false),
            Mode::AbsoluteX | Mode::AbsoluteY => {
                let base = self.fetch16(bus);
                let index = u16::from(if matches!(mode, Mode::AbsoluteX) {
                    self.x
                } else {
                    self.y
                });
                let addr = base.wrapping_add(index);
                (addr, base & 0xFF00 != addr & 0xFF00)
            }
            Mode::IndirectX => {
                let ptr = self.fetch(bus).wrapping_add(self.x);
                (Self::read16_zero_page(bus, ptr), false)
            }
            Mode::IndirectY => {
                let ptr = self.fetch(bus);
                let base = Self::read16_zero_page(bus, ptr);
                let addr = base.wrapping_add(u16::from(self.y));
                (addr, base & 0xFF00 != addr & 0xFF00)
            }
        }
    }

    fn read_operand(&mut self, bus: &mut Bus, mode: Mode) -> (u8, bool) {
        let (addr, crossed) = self.address(bus, mode);
        (bus.read(addr), crossed)
    }

    fn write_operand(&mut self, bus: &mut Bus, mode: Mode, value: u8) {
        let (addr, _) = self.address(bus, mode);
        bus.write(addr, value);
    }

    fn adc(&mut self, value: u8) {
        let carry = u16::from(self.flag(CARRY));
        let sum = u16::from(self.a) + u16::from(value) + carry;
        let result = u8::try_from(sum & 0xFF).expect("masked ADC result fits in u8");
        self.set_flag(CARRY, sum > 0xFF);
        self.set_flag(
            OVERFLOW,
            (!(self.a ^ value) & (self.a ^ result) & 0x80) != 0,
        );
        self.a = result;
        self.set_zn(result);
    }

    fn sbc(&mut self, value: u8) {
        self.adc(!value);
    }

    const fn compare(&mut self, register: u8, value: u8) {
        let result = register.wrapping_sub(value);
        self.set_flag(CARRY, register >= value);
        self.set_zn(result);
    }

    fn branch(&mut self, bus: &mut Bus, condition: bool) -> u32 {
        let offset = self.fetch(bus).cast_signed();
        if !condition {
            return 2;
        }
        let old_pc = self.pc;
        let delta = u16::from(offset.unsigned_abs());
        self.pc = if offset < 0 {
            self.pc.wrapping_sub(delta)
        } else {
            self.pc.wrapping_add(delta)
        };
        3 + u32::from(old_pc & 0xFF00 != self.pc & 0xFF00)
    }

    fn interrupt(&mut self, bus: &mut Bus, vector: u16, break_flag: bool) -> u32 {
        self.push16(bus, self.pc);
        let status = ((self.status & !BREAK) | UNUSED) | if break_flag { BREAK } else { 0 };
        self.push(bus, status);
        self.set_flag(INTERRUPT, true);
        self.pc = Self::read16(bus, vector);
        7
    }

    const fn shift_left(&mut self, value: u8) -> u8 {
        self.set_flag(CARRY, value & 0x80 != 0);
        let result = value << 1;
        self.set_zn(result);
        result
    }

    const fn shift_right(&mut self, value: u8) -> u8 {
        self.set_flag(CARRY, value & 1 != 0);
        let result = value >> 1;
        self.set_zn(result);
        result
    }

    fn rotate_left(&mut self, value: u8) -> u8 {
        let carry = u8::from(self.flag(CARRY));
        self.set_flag(CARRY, value & 0x80 != 0);
        let result = (value << 1) | carry;
        self.set_zn(result);
        result
    }

    fn rotate_right(&mut self, value: u8) -> u8 {
        let carry = u8::from(self.flag(CARRY)) << 7;
        self.set_flag(CARRY, value & 1 != 0);
        let result = (value >> 1) | carry;
        self.set_zn(result);
        result
    }

    // Unofficial RMW+ALU: transform memory, write it back, then apply the
    // ALU op to the transformed value (which overwrites Z/N, and C/V for
    // ADC/SBC). Transform and ALU both run on `self` via the closures.
    fn rmw_alu(
        &mut self,
        bus: &mut Bus,
        mode: Mode,
        transform: impl FnOnce(&mut Self, u8) -> u8,
        alu: impl FnOnce(&mut Self, u8),
    ) {
        let (addr, _) = self.address(bus, mode);
        let result = transform(self, bus.read(addr));
        bus.write(addr, result);
        alu(self, result);
    }

    /// Executes one instruction or services a pending interrupt.
    ///
    /// # Errors
    /// Returns an error for an unsupported opcode.
    // Opcode dispatch is intentionally kept in one match.
    #[allow(clippy::too_many_lines)]
    pub fn step(&mut self, bus: &mut Bus) -> Result<u32, CpuError> {
        if self.nmi_pending {
            self.nmi_pending = false;
            let cycles = self.interrupt(bus, 0xFFFA, false);
            self.cycles = self.cycles.wrapping_add(u64::from(cycles));
            return Ok(cycles);
        }
        if self.irq_pending && !self.flag(INTERRUPT) && !self.irq_poll_delay {
            self.irq_pending = false;
            let cycles = self.interrupt(bus, 0xFFFE, false);
            self.cycles = self.cycles.wrapping_add(u64::from(cycles));
            return Ok(cycles);
        }
        // Consumed by the one instruction fetched below; arms that clear I
        // set it again for the following step.
        self.irq_poll_delay = false;

        let opcode_pc = self.pc;
        let opcode = self.fetch(bus);
        let cycles = match opcode {
            0x69 => {
                let (v, c) = self.read_operand(bus, Mode::Immediate);
                self.adc(v);
                2 + u32::from(c)
            }
            0x65 => {
                let (v, c) = self.read_operand(bus, Mode::ZeroPage);
                self.adc(v);
                3 + u32::from(c)
            }
            0x75 => {
                let (v, c) = self.read_operand(bus, Mode::ZeroPageX);
                self.adc(v);
                4 + u32::from(c)
            }
            0x6D => {
                let (v, c) = self.read_operand(bus, Mode::Absolute);
                self.adc(v);
                4 + u32::from(c)
            }
            0x7D => {
                let (v, c) = self.read_operand(bus, Mode::AbsoluteX);
                self.adc(v);
                4 + u32::from(c)
            }
            0x79 => {
                let (v, c) = self.read_operand(bus, Mode::AbsoluteY);
                self.adc(v);
                4 + u32::from(c)
            }
            0x61 => {
                let (v, c) = self.read_operand(bus, Mode::IndirectX);
                self.adc(v);
                6 + u32::from(c)
            }
            0x71 => {
                let (v, c) = self.read_operand(bus, Mode::IndirectY);
                self.adc(v);
                5 + u32::from(c)
            }

            0x29 => {
                let (v, _) = self.read_operand(bus, Mode::Immediate);
                self.a &= v;
                self.set_zn(self.a);
                2
            }
            0x25 => {
                let (v, _) = self.read_operand(bus, Mode::ZeroPage);
                self.a &= v;
                self.set_zn(self.a);
                3
            }
            0x35 => {
                let (v, _) = self.read_operand(bus, Mode::ZeroPageX);
                self.a &= v;
                self.set_zn(self.a);
                4
            }
            0x2D => {
                let (v, _) = self.read_operand(bus, Mode::Absolute);
                self.a &= v;
                self.set_zn(self.a);
                4
            }
            0x3D => {
                let (v, c) = self.read_operand(bus, Mode::AbsoluteX);
                self.a &= v;
                self.set_zn(self.a);
                4 + u32::from(c)
            }
            0x39 => {
                let (v, c) = self.read_operand(bus, Mode::AbsoluteY);
                self.a &= v;
                self.set_zn(self.a);
                4 + u32::from(c)
            }
            0x21 => {
                let (v, _) = self.read_operand(bus, Mode::IndirectX);
                self.a &= v;
                self.set_zn(self.a);
                6
            }
            0x31 => {
                let (v, c) = self.read_operand(bus, Mode::IndirectY);
                self.a &= v;
                self.set_zn(self.a);
                5 + u32::from(c)
            }

            0x09 => {
                let (v, _) = self.read_operand(bus, Mode::Immediate);
                self.a |= v;
                self.set_zn(self.a);
                2
            }
            0x05 => {
                let (v, _) = self.read_operand(bus, Mode::ZeroPage);
                self.a |= v;
                self.set_zn(self.a);
                3
            }
            0x15 => {
                let (v, _) = self.read_operand(bus, Mode::ZeroPageX);
                self.a |= v;
                self.set_zn(self.a);
                4
            }
            0x0D => {
                let (v, _) = self.read_operand(bus, Mode::Absolute);
                self.a |= v;
                self.set_zn(self.a);
                4
            }
            0x1D => {
                let (v, c) = self.read_operand(bus, Mode::AbsoluteX);
                self.a |= v;
                self.set_zn(self.a);
                4 + u32::from(c)
            }
            0x19 => {
                let (v, c) = self.read_operand(bus, Mode::AbsoluteY);
                self.a |= v;
                self.set_zn(self.a);
                4 + u32::from(c)
            }
            0x01 => {
                let (v, _) = self.read_operand(bus, Mode::IndirectX);
                self.a |= v;
                self.set_zn(self.a);
                6
            }
            0x11 => {
                let (v, c) = self.read_operand(bus, Mode::IndirectY);
                self.a |= v;
                self.set_zn(self.a);
                5 + u32::from(c)
            }

            0x49 => {
                let (v, _) = self.read_operand(bus, Mode::Immediate);
                self.a ^= v;
                self.set_zn(self.a);
                2
            }
            0x45 => {
                let (v, _) = self.read_operand(bus, Mode::ZeroPage);
                self.a ^= v;
                self.set_zn(self.a);
                3
            }
            0x55 => {
                let (v, _) = self.read_operand(bus, Mode::ZeroPageX);
                self.a ^= v;
                self.set_zn(self.a);
                4
            }
            0x4D => {
                let (v, _) = self.read_operand(bus, Mode::Absolute);
                self.a ^= v;
                self.set_zn(self.a);
                4
            }
            0x5D => {
                let (v, c) = self.read_operand(bus, Mode::AbsoluteX);
                self.a ^= v;
                self.set_zn(self.a);
                4 + u32::from(c)
            }
            0x59 => {
                let (v, c) = self.read_operand(bus, Mode::AbsoluteY);
                self.a ^= v;
                self.set_zn(self.a);
                4 + u32::from(c)
            }
            0x41 => {
                let (v, _) = self.read_operand(bus, Mode::IndirectX);
                self.a ^= v;
                self.set_zn(self.a);
                6
            }
            0x51 => {
                let (v, c) = self.read_operand(bus, Mode::IndirectY);
                self.a ^= v;
                self.set_zn(self.a);
                5 + u32::from(c)
            }

            0xE9 | 0xEB => {
                let (v, _) = self.read_operand(bus, Mode::Immediate);
                self.sbc(v);
                2
            }
            0xE5 => {
                let (v, _) = self.read_operand(bus, Mode::ZeroPage);
                self.sbc(v);
                3
            }
            0xF5 => {
                let (v, _) = self.read_operand(bus, Mode::ZeroPageX);
                self.sbc(v);
                4
            }
            0xED => {
                let (v, _) = self.read_operand(bus, Mode::Absolute);
                self.sbc(v);
                4
            }
            0xFD => {
                let (v, c) = self.read_operand(bus, Mode::AbsoluteX);
                self.sbc(v);
                4 + u32::from(c)
            }
            0xF9 => {
                let (v, c) = self.read_operand(bus, Mode::AbsoluteY);
                self.sbc(v);
                4 + u32::from(c)
            }
            0xE1 => {
                let (v, _) = self.read_operand(bus, Mode::IndirectX);
                self.sbc(v);
                6
            }
            0xF1 => {
                let (v, c) = self.read_operand(bus, Mode::IndirectY);
                self.sbc(v);
                5 + u32::from(c)
            }

            0xC9 => {
                let (v, _) = self.read_operand(bus, Mode::Immediate);
                self.compare(self.a, v);
                2
            }
            0xC5 => {
                let (v, _) = self.read_operand(bus, Mode::ZeroPage);
                self.compare(self.a, v);
                3
            }
            0xD5 => {
                let (v, _) = self.read_operand(bus, Mode::ZeroPageX);
                self.compare(self.a, v);
                4
            }
            0xCD => {
                let (v, _) = self.read_operand(bus, Mode::Absolute);
                self.compare(self.a, v);
                4
            }
            0xDD => {
                let (v, c) = self.read_operand(bus, Mode::AbsoluteX);
                self.compare(self.a, v);
                4 + u32::from(c)
            }
            0xD9 => {
                let (v, c) = self.read_operand(bus, Mode::AbsoluteY);
                self.compare(self.a, v);
                4 + u32::from(c)
            }
            0xC1 => {
                let (v, _) = self.read_operand(bus, Mode::IndirectX);
                self.compare(self.a, v);
                6
            }
            0xD1 => {
                let (v, c) = self.read_operand(bus, Mode::IndirectY);
                self.compare(self.a, v);
                5 + u32::from(c)
            }
            0xE0 => {
                let (v, _) = self.read_operand(bus, Mode::Immediate);
                self.compare(self.x, v);
                2
            }
            0xE4 => {
                let (v, _) = self.read_operand(bus, Mode::ZeroPage);
                self.compare(self.x, v);
                3
            }
            0xEC => {
                let (v, _) = self.read_operand(bus, Mode::Absolute);
                self.compare(self.x, v);
                4
            }
            0xC0 => {
                let (v, _) = self.read_operand(bus, Mode::Immediate);
                self.compare(self.y, v);
                2
            }
            0xC4 => {
                let (v, _) = self.read_operand(bus, Mode::ZeroPage);
                self.compare(self.y, v);
                3
            }
            0xCC => {
                let (v, _) = self.read_operand(bus, Mode::Absolute);
                self.compare(self.y, v);
                4
            }

            0xA9 => {
                let (v, _) = self.read_operand(bus, Mode::Immediate);
                self.a = v;
                self.set_zn(v);
                2
            }
            0xA5 => {
                let (v, _) = self.read_operand(bus, Mode::ZeroPage);
                self.a = v;
                self.set_zn(v);
                3
            }
            0xB5 => {
                let (v, _) = self.read_operand(bus, Mode::ZeroPageX);
                self.a = v;
                self.set_zn(v);
                4
            }
            0xAD => {
                let (v, _) = self.read_operand(bus, Mode::Absolute);
                self.a = v;
                self.set_zn(v);
                4
            }
            0xBD => {
                let (v, c) = self.read_operand(bus, Mode::AbsoluteX);
                self.a = v;
                self.set_zn(v);
                4 + u32::from(c)
            }
            0xB9 => {
                let (v, c) = self.read_operand(bus, Mode::AbsoluteY);
                self.a = v;
                self.set_zn(v);
                4 + u32::from(c)
            }
            0xA1 => {
                let (v, _) = self.read_operand(bus, Mode::IndirectX);
                self.a = v;
                self.set_zn(v);
                6
            }
            0xB1 => {
                let (v, c) = self.read_operand(bus, Mode::IndirectY);
                self.a = v;
                self.set_zn(v);
                5 + u32::from(c)
            }
            0xA2 => {
                let (v, _) = self.read_operand(bus, Mode::Immediate);
                self.x = v;
                self.set_zn(v);
                2
            }
            0xA6 => {
                let (v, _) = self.read_operand(bus, Mode::ZeroPage);
                self.x = v;
                self.set_zn(v);
                3
            }
            0xB6 => {
                let (v, _) = self.read_operand(bus, Mode::ZeroPageY);
                self.x = v;
                self.set_zn(v);
                4
            }
            0xAE => {
                let (v, _) = self.read_operand(bus, Mode::Absolute);
                self.x = v;
                self.set_zn(v);
                4
            }
            0xBE => {
                let (v, c) = self.read_operand(bus, Mode::AbsoluteY);
                self.x = v;
                self.set_zn(v);
                4 + u32::from(c)
            }
            0xA0 => {
                let (v, _) = self.read_operand(bus, Mode::Immediate);
                self.y = v;
                self.set_zn(v);
                2
            }
            0xA4 => {
                let (v, _) = self.read_operand(bus, Mode::ZeroPage);
                self.y = v;
                self.set_zn(v);
                3
            }
            0xB4 => {
                let (v, _) = self.read_operand(bus, Mode::ZeroPageX);
                self.y = v;
                self.set_zn(v);
                4
            }
            0xAC => {
                let (v, _) = self.read_operand(bus, Mode::Absolute);
                self.y = v;
                self.set_zn(v);
                4
            }
            0xBC => {
                let (v, c) = self.read_operand(bus, Mode::AbsoluteX);
                self.y = v;
                self.set_zn(v);
                4 + u32::from(c)
            }

            0x85 => {
                self.write_operand(bus, Mode::ZeroPage, self.a);
                3
            }
            0x95 => {
                self.write_operand(bus, Mode::ZeroPageX, self.a);
                4
            }
            0x8D => {
                self.write_operand(bus, Mode::Absolute, self.a);
                4
            }
            0x9D => {
                self.write_operand(bus, Mode::AbsoluteX, self.a);
                5
            }
            0x99 => {
                self.write_operand(bus, Mode::AbsoluteY, self.a);
                5
            }
            0x81 => {
                self.write_operand(bus, Mode::IndirectX, self.a);
                6
            }
            0x91 => {
                self.write_operand(bus, Mode::IndirectY, self.a);
                6
            }
            0x86 => {
                self.write_operand(bus, Mode::ZeroPage, self.x);
                3
            }
            0x96 => {
                self.write_operand(bus, Mode::ZeroPageY, self.x);
                4
            }
            0x8E => {
                self.write_operand(bus, Mode::Absolute, self.x);
                4
            }
            0x84 => {
                self.write_operand(bus, Mode::ZeroPage, self.y);
                3
            }
            0x94 => {
                self.write_operand(bus, Mode::ZeroPageX, self.y);
                4
            }
            0x8C => {
                self.write_operand(bus, Mode::Absolute, self.y);
                4
            }

            0x0A => {
                self.a = self.shift_left(self.a);
                2
            }
            0x06 => {
                let (addr, _) = self.address(bus, Mode::ZeroPage);
                let v = bus.read(addr);
                let r = self.shift_left(v);
                bus.write(addr, r);
                5
            }
            0x16 => {
                let (addr, _) = self.address(bus, Mode::ZeroPageX);
                let v = bus.read(addr);
                let r = self.shift_left(v);
                bus.write(addr, r);
                6
            }
            0x0E => {
                let (addr, _) = self.address(bus, Mode::Absolute);
                let v = bus.read(addr);
                let r = self.shift_left(v);
                bus.write(addr, r);
                6
            }
            0x1E => {
                let (addr, _) = self.address(bus, Mode::AbsoluteX);
                let v = bus.read(addr);
                let r = self.shift_left(v);
                bus.write(addr, r);
                7
            }
            0x4A => {
                self.a = self.shift_right(self.a);
                2
            }
            0x46 => {
                let (addr, _) = self.address(bus, Mode::ZeroPage);
                let v = bus.read(addr);
                let r = self.shift_right(v);
                bus.write(addr, r);
                5
            }
            0x56 => {
                let (addr, _) = self.address(bus, Mode::ZeroPageX);
                let v = bus.read(addr);
                let r = self.shift_right(v);
                bus.write(addr, r);
                6
            }
            0x4E => {
                let (addr, _) = self.address(bus, Mode::Absolute);
                let v = bus.read(addr);
                let r = self.shift_right(v);
                bus.write(addr, r);
                6
            }
            0x5E => {
                let (addr, _) = self.address(bus, Mode::AbsoluteX);
                let v = bus.read(addr);
                let r = self.shift_right(v);
                bus.write(addr, r);
                7
            }
            0x2A => {
                self.a = self.rotate_left(self.a);
                2
            }
            0x26 => {
                let (addr, _) = self.address(bus, Mode::ZeroPage);
                let v = bus.read(addr);
                let r = self.rotate_left(v);
                bus.write(addr, r);
                5
            }
            0x36 => {
                let (addr, _) = self.address(bus, Mode::ZeroPageX);
                let v = bus.read(addr);
                let r = self.rotate_left(v);
                bus.write(addr, r);
                6
            }
            0x2E => {
                let (addr, _) = self.address(bus, Mode::Absolute);
                let v = bus.read(addr);
                let r = self.rotate_left(v);
                bus.write(addr, r);
                6
            }
            0x3E => {
                let (addr, _) = self.address(bus, Mode::AbsoluteX);
                let v = bus.read(addr);
                let r = self.rotate_left(v);
                bus.write(addr, r);
                7
            }
            0x6A => {
                self.a = self.rotate_right(self.a);
                2
            }
            0x66 => {
                let (addr, _) = self.address(bus, Mode::ZeroPage);
                let v = bus.read(addr);
                let r = self.rotate_right(v);
                bus.write(addr, r);
                5
            }
            0x76 => {
                let (addr, _) = self.address(bus, Mode::ZeroPageX);
                let v = bus.read(addr);
                let r = self.rotate_right(v);
                bus.write(addr, r);
                6
            }
            0x6E => {
                let (addr, _) = self.address(bus, Mode::Absolute);
                let v = bus.read(addr);
                let r = self.rotate_right(v);
                bus.write(addr, r);
                6
            }
            0x7E => {
                let (addr, _) = self.address(bus, Mode::AbsoluteX);
                let v = bus.read(addr);
                let r = self.rotate_right(v);
                bus.write(addr, r);
                7
            }

            0xE6 => {
                let (addr, _) = self.address(bus, Mode::ZeroPage);
                let v = bus.read(addr).wrapping_add(1);
                bus.write(addr, v);
                self.set_zn(v);
                5
            }
            0xF6 => {
                let (addr, _) = self.address(bus, Mode::ZeroPageX);
                let v = bus.read(addr).wrapping_add(1);
                bus.write(addr, v);
                self.set_zn(v);
                6
            }
            0xEE => {
                let (addr, _) = self.address(bus, Mode::Absolute);
                let v = bus.read(addr).wrapping_add(1);
                bus.write(addr, v);
                self.set_zn(v);
                6
            }
            0xFE => {
                let (addr, _) = self.address(bus, Mode::AbsoluteX);
                let v = bus.read(addr).wrapping_add(1);
                bus.write(addr, v);
                self.set_zn(v);
                7
            }
            0xC6 => {
                let (addr, _) = self.address(bus, Mode::ZeroPage);
                let v = bus.read(addr).wrapping_sub(1);
                bus.write(addr, v);
                self.set_zn(v);
                5
            }
            0xD6 => {
                let (addr, _) = self.address(bus, Mode::ZeroPageX);
                let v = bus.read(addr).wrapping_sub(1);
                bus.write(addr, v);
                self.set_zn(v);
                6
            }
            0xCE => {
                let (addr, _) = self.address(bus, Mode::Absolute);
                let v = bus.read(addr).wrapping_sub(1);
                bus.write(addr, v);
                self.set_zn(v);
                6
            }
            0xDE => {
                let (addr, _) = self.address(bus, Mode::AbsoluteX);
                let v = bus.read(addr).wrapping_sub(1);
                bus.write(addr, v);
                self.set_zn(v);
                7
            }
            0xE8 => {
                self.x = self.x.wrapping_add(1);
                self.set_zn(self.x);
                2
            }
            0xC8 => {
                self.y = self.y.wrapping_add(1);
                self.set_zn(self.y);
                2
            }
            0xCA => {
                self.x = self.x.wrapping_sub(1);
                self.set_zn(self.x);
                2
            }
            0x88 => {
                self.y = self.y.wrapping_sub(1);
                self.set_zn(self.y);
                2
            }

            0x24 => {
                let (v, _) = self.read_operand(bus, Mode::ZeroPage);
                self.set_flag(ZERO, self.a & v == 0);
                self.set_flag(NEGATIVE, v & 0x80 != 0);
                self.set_flag(OVERFLOW, v & 0x40 != 0);
                3
            }
            0x2C => {
                let (v, _) = self.read_operand(bus, Mode::Absolute);
                self.set_flag(ZERO, self.a & v == 0);
                self.set_flag(NEGATIVE, v & 0x80 != 0);
                self.set_flag(OVERFLOW, v & 0x40 != 0);
                4
            }

            0x10 => self.branch(bus, !self.flag(NEGATIVE)),
            0x30 => self.branch(bus, self.flag(NEGATIVE)),
            0x50 => self.branch(bus, !self.flag(OVERFLOW)),
            0x70 => self.branch(bus, self.flag(OVERFLOW)),
            0x90 => self.branch(bus, !self.flag(CARRY)),
            0xB0 => self.branch(bus, self.flag(CARRY)),
            0xD0 => self.branch(bus, !self.flag(ZERO)),
            0xF0 => self.branch(bus, self.flag(ZERO)),

            0x4C => {
                self.pc = self.fetch16(bus);
                3
            }
            0x6C => {
                let ptr = self.fetch16(bus);
                let low = u16::from(bus.read(ptr));
                let high_addr = (ptr & 0xFF00) | (ptr.wrapping_add(1) & 0x00FF);
                let high = u16::from(bus.read(high_addr));
                self.pc = low | high << 8;
                5
            }
            0x20 => {
                let target = self.fetch16(bus);
                self.push16(bus, self.pc.wrapping_sub(1));
                self.pc = target;
                6
            }
            0x60 => {
                self.pc = self.pop16(bus).wrapping_add(1);
                6
            }
            0x40 => {
                let was_interrupted = self.flag(INTERRUPT);
                self.status = (self.pop(bus) | UNUSED) & !BREAK;
                self.pc = self.pop16(bus);
                self.irq_poll_delay = was_interrupted && !self.flag(INTERRUPT);
                6
            }
            0x00 => {
                self.pc = self.pc.wrapping_add(1);
                self.interrupt(bus, 0xFFFE, true)
            }

            0x48 => {
                self.push(bus, self.a);
                3
            }
            0x08 => {
                self.push(bus, self.status | BREAK | UNUSED);
                3
            }
            0x68 => {
                self.a = self.pop(bus);
                self.set_zn(self.a);
                4
            }
            0x28 => {
                let was_interrupted = self.flag(INTERRUPT);
                self.status = (self.pop(bus) | UNUSED) & !BREAK;
                self.irq_poll_delay = was_interrupted && !self.flag(INTERRUPT);
                4
            }
            0xAA => {
                self.x = self.a;
                self.set_zn(self.x);
                2
            }
            0xA8 => {
                self.y = self.a;
                self.set_zn(self.y);
                2
            }
            0x8A => {
                self.a = self.x;
                self.set_zn(self.a);
                2
            }
            0x98 => {
                self.a = self.y;
                self.set_zn(self.a);
                2
            }
            0xBA => {
                self.x = self.sp;
                self.set_zn(self.x);
                2
            }
            0x9A => {
                self.sp = self.x;
                2
            }
            0x18 => {
                self.set_flag(CARRY, false);
                2
            }
            0x38 => {
                self.set_flag(CARRY, true);
                2
            }
            0x58 => {
                self.irq_poll_delay = self.flag(INTERRUPT);
                self.set_flag(INTERRUPT, false);
                2
            }
            0x78 => {
                self.set_flag(INTERRUPT, true);
                2
            }
            0xB8 => {
                self.set_flag(OVERFLOW, false);
                2
            }
            0xD8 => {
                self.set_flag(DECIMAL, false);
                2
            }
            0xF8 => {
                self.set_flag(DECIMAL, true);
                2
            }
            // Unofficial RMW+ALU: shift/rotate, inc, or dec memory, then
            // combine the result with A (or compare it). izy/aby/abx costs
            // are flat — no extra cycle on a page cross.
            0x03 => {
                self.rmw_alu(bus, Mode::IndirectX, Self::shift_left, |cpu, v| {
                    cpu.a |= v;
                    cpu.set_zn(cpu.a);
                });
                8
            }
            0x07 => {
                self.rmw_alu(bus, Mode::ZeroPage, Self::shift_left, |cpu, v| {
                    cpu.a |= v;
                    cpu.set_zn(cpu.a);
                });
                5
            }
            0x0F => {
                self.rmw_alu(bus, Mode::Absolute, Self::shift_left, |cpu, v| {
                    cpu.a |= v;
                    cpu.set_zn(cpu.a);
                });
                6
            }
            0x17 => {
                self.rmw_alu(bus, Mode::ZeroPageX, Self::shift_left, |cpu, v| {
                    cpu.a |= v;
                    cpu.set_zn(cpu.a);
                });
                6
            }
            0x1F => {
                self.rmw_alu(bus, Mode::AbsoluteX, Self::shift_left, |cpu, v| {
                    cpu.a |= v;
                    cpu.set_zn(cpu.a);
                });
                7
            }
            0x13 => {
                self.rmw_alu(bus, Mode::IndirectY, Self::shift_left, |cpu, v| {
                    cpu.a |= v;
                    cpu.set_zn(cpu.a);
                });
                8
            }
            0x1B => {
                self.rmw_alu(bus, Mode::AbsoluteY, Self::shift_left, |cpu, v| {
                    cpu.a |= v;
                    cpu.set_zn(cpu.a);
                });
                7
            }
            0x23 => {
                self.rmw_alu(bus, Mode::IndirectX, Self::rotate_left, |cpu, v| {
                    cpu.a &= v;
                    cpu.set_zn(cpu.a);
                });
                8
            }
            0x27 => {
                self.rmw_alu(bus, Mode::ZeroPage, Self::rotate_left, |cpu, v| {
                    cpu.a &= v;
                    cpu.set_zn(cpu.a);
                });
                5
            }
            0x2F => {
                self.rmw_alu(bus, Mode::Absolute, Self::rotate_left, |cpu, v| {
                    cpu.a &= v;
                    cpu.set_zn(cpu.a);
                });
                6
            }
            0x37 => {
                self.rmw_alu(bus, Mode::ZeroPageX, Self::rotate_left, |cpu, v| {
                    cpu.a &= v;
                    cpu.set_zn(cpu.a);
                });
                6
            }
            0x3F => {
                self.rmw_alu(bus, Mode::AbsoluteX, Self::rotate_left, |cpu, v| {
                    cpu.a &= v;
                    cpu.set_zn(cpu.a);
                });
                7
            }
            0x33 => {
                self.rmw_alu(bus, Mode::IndirectY, Self::rotate_left, |cpu, v| {
                    cpu.a &= v;
                    cpu.set_zn(cpu.a);
                });
                8
            }
            0x3B => {
                self.rmw_alu(bus, Mode::AbsoluteY, Self::rotate_left, |cpu, v| {
                    cpu.a &= v;
                    cpu.set_zn(cpu.a);
                });
                7
            }
            0x43 => {
                self.rmw_alu(bus, Mode::IndirectX, Self::shift_right, |cpu, v| {
                    cpu.a ^= v;
                    cpu.set_zn(cpu.a);
                });
                8
            }
            0x47 => {
                self.rmw_alu(bus, Mode::ZeroPage, Self::shift_right, |cpu, v| {
                    cpu.a ^= v;
                    cpu.set_zn(cpu.a);
                });
                5
            }
            0x4F => {
                self.rmw_alu(bus, Mode::Absolute, Self::shift_right, |cpu, v| {
                    cpu.a ^= v;
                    cpu.set_zn(cpu.a);
                });
                6
            }
            0x57 => {
                self.rmw_alu(bus, Mode::ZeroPageX, Self::shift_right, |cpu, v| {
                    cpu.a ^= v;
                    cpu.set_zn(cpu.a);
                });
                6
            }
            0x5F => {
                self.rmw_alu(bus, Mode::AbsoluteX, Self::shift_right, |cpu, v| {
                    cpu.a ^= v;
                    cpu.set_zn(cpu.a);
                });
                7
            }
            0x53 => {
                self.rmw_alu(bus, Mode::IndirectY, Self::shift_right, |cpu, v| {
                    cpu.a ^= v;
                    cpu.set_zn(cpu.a);
                });
                8
            }
            0x5B => {
                self.rmw_alu(bus, Mode::AbsoluteY, Self::shift_right, |cpu, v| {
                    cpu.a ^= v;
                    cpu.set_zn(cpu.a);
                });
                7
            }
            0x63 => {
                self.rmw_alu(bus, Mode::IndirectX, Self::rotate_right, Self::adc);
                8
            }
            0x67 => {
                self.rmw_alu(bus, Mode::ZeroPage, Self::rotate_right, Self::adc);
                5
            }
            0x6F => {
                self.rmw_alu(bus, Mode::Absolute, Self::rotate_right, Self::adc);
                6
            }
            0x77 => {
                self.rmw_alu(bus, Mode::ZeroPageX, Self::rotate_right, Self::adc);
                6
            }
            0x7F => {
                self.rmw_alu(bus, Mode::AbsoluteX, Self::rotate_right, Self::adc);
                7
            }
            0x73 => {
                self.rmw_alu(bus, Mode::IndirectY, Self::rotate_right, Self::adc);
                8
            }
            0x7B => {
                self.rmw_alu(bus, Mode::AbsoluteY, Self::rotate_right, Self::adc);
                7
            }
            0xC3 => {
                self.rmw_alu(
                    bus,
                    Mode::IndirectX,
                    |cpu, v| {
                        let r = v.wrapping_sub(1);
                        cpu.set_zn(r);
                        r
                    },
                    |cpu, v| cpu.compare(cpu.a, v),
                );
                8
            }
            0xC7 => {
                self.rmw_alu(
                    bus,
                    Mode::ZeroPage,
                    |cpu, v| {
                        let r = v.wrapping_sub(1);
                        cpu.set_zn(r);
                        r
                    },
                    |cpu, v| cpu.compare(cpu.a, v),
                );
                5
            }
            0xCF => {
                self.rmw_alu(
                    bus,
                    Mode::Absolute,
                    |cpu, v| {
                        let r = v.wrapping_sub(1);
                        cpu.set_zn(r);
                        r
                    },
                    |cpu, v| cpu.compare(cpu.a, v),
                );
                6
            }
            0xD7 => {
                self.rmw_alu(
                    bus,
                    Mode::ZeroPageX,
                    |cpu, v| {
                        let r = v.wrapping_sub(1);
                        cpu.set_zn(r);
                        r
                    },
                    |cpu, v| cpu.compare(cpu.a, v),
                );
                6
            }
            0xDF => {
                self.rmw_alu(
                    bus,
                    Mode::AbsoluteX,
                    |cpu, v| {
                        let r = v.wrapping_sub(1);
                        cpu.set_zn(r);
                        r
                    },
                    |cpu, v| cpu.compare(cpu.a, v),
                );
                7
            }
            0xD3 => {
                self.rmw_alu(
                    bus,
                    Mode::IndirectY,
                    |cpu, v| {
                        let r = v.wrapping_sub(1);
                        cpu.set_zn(r);
                        r
                    },
                    |cpu, v| cpu.compare(cpu.a, v),
                );
                8
            }
            0xDB => {
                self.rmw_alu(
                    bus,
                    Mode::AbsoluteY,
                    |cpu, v| {
                        let r = v.wrapping_sub(1);
                        cpu.set_zn(r);
                        r
                    },
                    |cpu, v| cpu.compare(cpu.a, v),
                );
                7
            }
            0xE3 => {
                self.rmw_alu(
                    bus,
                    Mode::IndirectX,
                    |cpu, v| {
                        let r = v.wrapping_add(1);
                        cpu.set_zn(r);
                        r
                    },
                    Self::sbc,
                );
                8
            }
            0xE7 => {
                self.rmw_alu(
                    bus,
                    Mode::ZeroPage,
                    |cpu, v| {
                        let r = v.wrapping_add(1);
                        cpu.set_zn(r);
                        r
                    },
                    Self::sbc,
                );
                5
            }
            0xEF => {
                self.rmw_alu(
                    bus,
                    Mode::Absolute,
                    |cpu, v| {
                        let r = v.wrapping_add(1);
                        cpu.set_zn(r);
                        r
                    },
                    Self::sbc,
                );
                6
            }
            0xF7 => {
                self.rmw_alu(
                    bus,
                    Mode::ZeroPageX,
                    |cpu, v| {
                        let r = v.wrapping_add(1);
                        cpu.set_zn(r);
                        r
                    },
                    Self::sbc,
                );
                6
            }
            0xFF => {
                self.rmw_alu(
                    bus,
                    Mode::AbsoluteX,
                    |cpu, v| {
                        let r = v.wrapping_add(1);
                        cpu.set_zn(r);
                        r
                    },
                    Self::sbc,
                );
                7
            }
            0xF3 => {
                self.rmw_alu(
                    bus,
                    Mode::IndirectY,
                    |cpu, v| {
                        let r = v.wrapping_add(1);
                        cpu.set_zn(r);
                        r
                    },
                    Self::sbc,
                );
                8
            }
            0xFB => {
                self.rmw_alu(
                    bus,
                    Mode::AbsoluteY,
                    |cpu, v| {
                        let r = v.wrapping_add(1);
                        cpu.set_zn(r);
                        r
                    },
                    Self::sbc,
                );
                7
            }

            // Unofficial LAX: load A and X with the same value.
            0xA3 => {
                let (v, _) = self.read_operand(bus, Mode::IndirectX);
                self.a = v;
                self.x = v;
                self.set_zn(v);
                6
            }
            0xA7 => {
                let (v, _) = self.read_operand(bus, Mode::ZeroPage);
                self.a = v;
                self.x = v;
                self.set_zn(v);
                3
            }
            0xAF => {
                let (v, _) = self.read_operand(bus, Mode::Absolute);
                self.a = v;
                self.x = v;
                self.set_zn(v);
                4
            }
            0xB7 => {
                let (v, _) = self.read_operand(bus, Mode::ZeroPageY);
                self.a = v;
                self.x = v;
                self.set_zn(v);
                4
            }
            0xAB => {
                let (v, _) = self.read_operand(bus, Mode::Immediate);
                self.a = v;
                self.x = v;
                self.set_zn(v);
                2
            }
            0xB3 => {
                let (v, c) = self.read_operand(bus, Mode::IndirectY);
                self.a = v;
                self.x = v;
                self.set_zn(v);
                5 + u32::from(c)
            }
            0xBF => {
                let (v, c) = self.read_operand(bus, Mode::AbsoluteY);
                self.a = v;
                self.x = v;
                self.set_zn(v);
                4 + u32::from(c)
            }

            // Unofficial SAX: store A & X, no flags.
            0x83 => {
                self.write_operand(bus, Mode::IndirectX, self.a & self.x);
                6
            }
            0x87 => {
                self.write_operand(bus, Mode::ZeroPage, self.a & self.x);
                3
            }
            0x8F => {
                self.write_operand(bus, Mode::Absolute, self.a & self.x);
                4
            }
            0x97 => {
                self.write_operand(bus, Mode::ZeroPageY, self.a & self.x);
                4
            }

            // Unofficial immediate ALU: AND the operand into A, then shift
            // (ANC keeps only the carry from bit 7; ALR is a real LSR).
            // AXS subtracts from (A & X) and sets flags like CMP.
            0x0B | 0x2B => {
                let (v, _) = self.read_operand(bus, Mode::Immediate);
                self.a &= v;
                self.set_flag(CARRY, self.a & 0x80 != 0);
                self.set_zn(self.a);
                2
            }
            0x4B => {
                let (v, _) = self.read_operand(bus, Mode::Immediate);
                self.a &= v;
                self.a = self.shift_right(self.a);
                2
            }
            0xCB => {
                let (v, _) = self.read_operand(bus, Mode::Immediate);
                let temp = self.a & self.x;
                self.compare(temp, v);
                self.x = temp.wrapping_sub(v);
                2
            }

            // Unofficial NOPs: fetch the operand (and read the target, for
            // side effects) but change no state.
            0x1A | 0x3A | 0x5A | 0x7A | 0xDA | 0xFA | 0xEA => 2,
            0x80 | 0x82 | 0x89 | 0xC2 | 0xE2 => {
                let (_, _) = self.read_operand(bus, Mode::Immediate);
                2
            }
            0x04 | 0x44 | 0x64 | 0x74 => {
                let (_, _) = self.read_operand(bus, Mode::ZeroPage);
                3
            }
            0x14 | 0x34 | 0x54 | 0xD4 | 0xF4 => {
                let (_, _) = self.read_operand(bus, Mode::ZeroPageX);
                4
            }
            0x0C => {
                let (_, _) = self.read_operand(bus, Mode::Absolute);
                4
            }
            0x1C | 0x3C | 0x5C | 0x7C | 0xDC | 0xFC => {
                let (_, crossed) = self.read_operand(bus, Mode::AbsoluteX);
                4 + u32::from(crossed)
            }
            _ => {
                self.pc = opcode_pc;
                return Err(CpuError::UnsupportedOpcode(opcode));
            }
        };
        self.cycles = self.cycles.wrapping_add(u64::from(cycles));
        Ok(cycles)
    }
}

impl Default for Cpu {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const INDEXED_READ_CASES: &[(u8, bool, u32)] = &[
        (0x7D, false, 4), // ADC absolute,X
        (0x79, false, 4), // ADC absolute,Y
        (0x71, true, 5),  // ADC (indirect),Y
        (0x3D, false, 4), // AND absolute,X
        (0x39, false, 4), // AND absolute,Y
        (0x31, true, 5),  // AND (indirect),Y
        (0x1D, false, 4), // ORA absolute,X
        (0x19, false, 4), // ORA absolute,Y
        (0x11, true, 5),  // ORA (indirect),Y
        (0x5D, false, 4), // EOR absolute,X
        (0x59, false, 4), // EOR absolute,Y
        (0x51, true, 5),  // EOR (indirect),Y
        (0xFD, false, 4), // SBC absolute,X
        (0xF9, false, 4), // SBC absolute,Y
        (0xF1, true, 5),  // SBC (indirect),Y
        (0xDD, false, 4), // CMP absolute,X
        (0xD9, false, 4), // CMP absolute,Y
        (0xD1, true, 5),  // CMP (indirect),Y
        (0xBD, false, 4), // LDA absolute,X
        (0xB9, false, 4), // LDA absolute,Y
        (0xB1, true, 5),  // LDA (indirect),Y
        (0xBE, false, 4), // LDX absolute,Y
        (0xBC, false, 4), // LDY absolute,X
    ];

    fn indexed_read_cycles(opcode: u8, indirect_y: bool, base: u16) -> u32 {
        let mut bus = Bus::new();
        let mut cpu = Cpu::new();
        cpu.pc = 0x0200;
        cpu.x = 1;
        cpu.y = 1;
        bus.write(0x0200, opcode);
        let [low, high] = base.to_le_bytes();
        if indirect_y {
            bus.write(0x0201, 0x20);
            bus.write(0x20, low);
            bus.write(0x21, high);
        } else {
            bus.write(0x0201, low);
            bus.write(0x0202, high);
        }
        bus.write(base.wrapping_add(1), 0x42);
        cpu.step(&mut bus).unwrap()
    }

    #[test]
    fn indexed_reads_add_page_cross_cycle() {
        for &(opcode, indirect_y, base_cycles) in INDEXED_READ_CASES {
            assert_eq!(
                indexed_read_cycles(opcode, indirect_y, 0x00FF),
                base_cycles + 1,
                "opcode {opcode:02X} should take an extra cycle on a page crossing"
            );
        }
    }

    #[test]
    fn indexed_reads_without_page_cross_keep_base_cycles() {
        for &(opcode, indirect_y, base_cycles) in INDEXED_READ_CASES {
            assert_eq!(
                indexed_read_cycles(opcode, indirect_y, 0x0100),
                base_cycles,
                "opcode {opcode:02X} should not take an extra cycle without a page crossing"
            );
        }
    }

    #[test]
    fn reset_charges_seven_cycles() {
        let mut bus = Bus::new();
        let mut cpu = Cpu::new();
        cpu.reset(&mut bus);
        assert_eq!(cpu.cycles, 7);
    }

    #[test]
    fn arithmetic_updates_flags() {
        let mut cpu = Cpu::new();
        cpu.a = 0x7F;
        cpu.status = 0;
        cpu.adc(1);
        assert_eq!(cpu.a, 0x80);
        assert!(cpu.flag(OVERFLOW));
        assert!(cpu.flag(NEGATIVE));
        assert!(!cpu.flag(CARRY));

        cpu.a = 0;
        cpu.status = CARRY;
        cpu.sbc(1);
        assert_eq!(cpu.a, 0xFF);
        assert!(!cpu.flag(CARRY));
        assert!(cpu.flag(NEGATIVE));

        cpu.a = 0;
        cpu.status = 0;
        cpu.adc(0);
        assert!(cpu.flag(ZERO));
    }

    #[test]
    fn branches_handle_signed_offsets_and_page_crosses() {
        for (opcode, pc, expected_pc, expected_cycles) in [
            (0x7F, 0x02FE, 0x037E, 4),
            (0x80, 0x0200, 0x0181, 4),
            (0xFF, 0x0200, 0x0200, 3),
        ] {
            let mut bus = Bus::new();
            let mut cpu = Cpu::new();
            cpu.pc = pc;
            bus.write(pc, opcode);
            assert_eq!(cpu.branch(&mut bus, true), expected_cycles);
            assert_eq!(cpu.pc, expected_pc);
        }
    }

    #[test]
    fn interrupts_push_state_and_honor_irq_mask() {
        let mut bus = Bus::new();
        let mut cpu = Cpu::new();
        cpu.pc = 0x0200;
        cpu.status = UNUSED;
        cpu.request_nmi();
        assert_eq!(cpu.step(&mut bus), Ok(7));
        assert_eq!(cpu.pc, 0);
        assert_eq!(cpu.sp, 0xFA);
        assert_eq!(bus.ram[0x01FD], 0x02);
        assert_eq!(bus.ram[0x01FC], 0x00);
        assert_eq!(bus.ram[0x01FB] & BREAK, 0);

        let mut bus = Bus::new();
        let mut cpu = Cpu::new();
        cpu.pc = 0x0200;
        bus.write(0x0200, 0xEA);
        cpu.request_irq();
        assert_eq!(cpu.step(&mut bus), Ok(2));
        assert_eq!(cpu.pc, 0x0201);
        assert!(cpu.irq_pending);
        cpu.status &= !INTERRUPT;
        assert_eq!(cpu.step(&mut bus), Ok(7));
        assert_eq!(cpu.pc, 0);
    }

    #[test]
    fn indirect_jmp_wraps_page_boundary() {
        let mut bus = Bus::new();
        let mut cpu = Cpu::new();
        cpu.pc = 0x0300;
        bus.write(0x0300, 0x6C);
        bus.write(0x0301, 0xFF);
        bus.write(0x0302, 0x02);
        bus.write(0x02FF, 0x34);
        bus.write(0x0200, 0x12);
        assert_eq!(cpu.step(&mut bus), Ok(5));
        assert_eq!(cpu.pc, 0x1234);
    }

    #[test]
    fn interrupt_clears_break_bit_in_pushed_status() {
        let mut bus = Bus::new();
        let mut cpu = Cpu::new();
        cpu.pc = 0x0200;
        cpu.status = BREAK | UNUSED;
        cpu.request_nmi();
        assert_eq!(cpu.step(&mut bus), Ok(7));
        assert_eq!(bus.ram[0x01FB] & BREAK, 0);
    }

    #[test]
    fn clearing_interrupt_delays_irq_by_one_instruction() {
        // CLI: the NOP after it runs before the pending IRQ is taken.
        let mut bus = Bus::new();
        let mut cpu = Cpu::new();
        cpu.pc = 0x0200;
        cpu.status = INTERRUPT | UNUSED;
        bus.write(0x0200, 0x58); // CLI
        bus.write(0x0201, 0xEA); // NOP
        cpu.request_irq();
        assert_eq!(cpu.step(&mut bus), Ok(2));
        assert!(!cpu.flag(INTERRUPT));
        assert_eq!(cpu.step(&mut bus), Ok(2)); // NOP, not the IRQ
        assert_eq!(cpu.pc, 0x0202);
        assert_eq!(cpu.step(&mut bus), Ok(7));
        assert_eq!(cpu.pc, 0);

        // PLP pulling a status with I clear delays likewise.
        let mut bus = Bus::new();
        let mut cpu = Cpu::new();
        cpu.pc = 0x0200;
        cpu.status = INTERRUPT | UNUSED;
        cpu.sp = 0xFD;
        bus.write(0x01FE, UNUSED); // popped status: I clear
        bus.write(0x0200, 0x28); // PLP
        bus.write(0x0201, 0xEA); // NOP
        cpu.request_irq();
        assert_eq!(cpu.step(&mut bus), Ok(4));
        assert_eq!(cpu.step(&mut bus), Ok(2)); // NOP
        assert_eq!(cpu.step(&mut bus), Ok(7));

        // RTI restoring a status with I clear delays likewise.
        let mut bus = Bus::new();
        let mut cpu = Cpu::new();
        cpu.pc = 0x0200;
        cpu.status = INTERRUPT | UNUSED;
        cpu.sp = 0xFB;
        bus.write(0x01FC, UNUSED); // status
        bus.write(0x01FD, 0x00); // pc low
        bus.write(0x01FE, 0x03); // pc high -> 0x0300
        bus.write(0x0300, 0xEA); // NOP
        bus.write(0x0200, 0x40); // RTI
        cpu.request_irq();
        assert_eq!(cpu.step(&mut bus), Ok(6));
        assert_eq!(cpu.pc, 0x0300);
        assert_eq!(cpu.step(&mut bus), Ok(2)); // NOP
        assert_eq!(cpu.step(&mut bus), Ok(7));
    }

    #[test]
    fn unofficial_nops_fetch_operand_and_change_nothing() {
        // (opcode, operand bytes, x, cycles, pc after)
        const CASES: &[(u8, &[u8], u8, u32, u16)] = &[
            (0x1A, &[], 0, 2, 0x0201),
            (0x3A, &[], 0, 2, 0x0201),
            (0x5A, &[], 0, 2, 0x0201),
            (0x7A, &[], 0, 2, 0x0201),
            (0xDA, &[], 0, 2, 0x0201),
            (0xFA, &[], 0, 2, 0x0201),
            (0x80, &[0xFF], 0, 2, 0x0202),
            (0x82, &[0xFF], 0, 2, 0x0202),
            (0x89, &[0xFF], 0, 2, 0x0202),
            (0xC2, &[0xFF], 0, 2, 0x0202),
            (0xE2, &[0xFF], 0, 2, 0x0202),
            (0x04, &[0x42], 0, 3, 0x0202),
            (0x44, &[0x42], 0, 3, 0x0202),
            (0x64, &[0x42], 0, 3, 0x0202),
            (0x74, &[0x42], 0, 3, 0x0202),
            (0x14, &[0x42], 0x10, 4, 0x0202),
            (0x34, &[0x42], 0x10, 4, 0x0202),
            (0x54, &[0x42], 0x10, 4, 0x0202),
            (0xD4, &[0x42], 0x10, 4, 0x0202),
            (0xF4, &[0x42], 0x10, 4, 0x0202),
            (0x0C, &[0x00, 0x03], 0, 4, 0x0203),
            (0x1C, &[0x00, 0x03], 1, 4, 0x0203),
            (0x3C, &[0x00, 0x03], 1, 4, 0x0203),
            (0x5C, &[0x00, 0x03], 1, 4, 0x0203),
            (0x7C, &[0x00, 0x03], 1, 4, 0x0203),
            (0xDC, &[0x00, 0x03], 1, 4, 0x0203),
            (0xFC, &[0x00, 0x03], 1, 4, 0x0203),
            (0x1C, &[0xFF, 0x02], 1, 5, 0x0203),
            (0x3C, &[0xFF, 0x02], 1, 5, 0x0203),
            (0x5C, &[0xFF, 0x02], 1, 5, 0x0203),
            (0x7C, &[0xFF, 0x02], 1, 5, 0x0203),
            (0xDC, &[0xFF, 0x02], 1, 5, 0x0203),
            (0xFC, &[0xFF, 0x02], 1, 5, 0x0203),
        ];
        for &(opcode, operands, x, cycles, pc) in CASES {
            let mut bus = Bus::new();
            let mut cpu = Cpu::new();
            cpu.pc = 0x0200;
            cpu.a = 0xAA;
            cpu.x = x;
            cpu.y = 0x55;
            cpu.sp = 0xF9;
            cpu.status = CARRY | OVERFLOW | NEGATIVE;
            bus.write(0x0200, opcode);
            for (offset, operand) in operands.iter().enumerate() {
                bus.write(0x0201 + u16::try_from(offset).unwrap(), *operand);
            }
            for target in [0x0042_u16, 0x0052, 0x0300, 0x0301] {
                bus.write(target, 0x77);
            }
            assert_eq!(cpu.step(&mut bus), Ok(cycles), "opcode {opcode:02X}");
            assert_eq!(cpu.cycles, u64::from(cycles), "opcode {opcode:02X}");
            assert_eq!(cpu.pc, pc, "opcode {opcode:02X}");
            assert_eq!(
                (cpu.a, cpu.x, cpu.y, cpu.sp, cpu.status),
                (0xAA, x, 0x55, 0xF9, CARRY | OVERFLOW | NEGATIVE),
                "opcode {opcode:02X}"
            );
            for target in [0x0042_u16, 0x0052, 0x0300, 0x0301] {
                assert_eq!(
                    bus.read(target),
                    0x77,
                    "opcode {opcode:02X} target {target:04X}"
                );
            }
        }
    }

    // Encodes the operand for `target` at 0x0201.. and returns the pc
    // after it. Immediate callers write their byte themselves.
    fn write_operand_for(bus: &mut Bus, mode: Mode, target: u16, x: u8, y: u8) -> u16 {
        match mode {
            Mode::Immediate => 0x0202,
            Mode::ZeroPage => {
                bus.write(0x0201, u8::try_from(target).unwrap());
                0x0202
            }
            Mode::ZeroPageX => {
                bus.write(0x0201, u8::try_from(target).unwrap().wrapping_sub(x));
                0x0202
            }
            Mode::ZeroPageY => {
                bus.write(0x0201, u8::try_from(target).unwrap().wrapping_sub(y));
                0x0202
            }
            Mode::Absolute => {
                let [lo, hi] = target.to_le_bytes();
                bus.write(0x0201, lo);
                bus.write(0x0202, hi);
                0x0203
            }
            Mode::AbsoluteX => {
                let [lo, hi] = target.wrapping_sub(u16::from(x)).to_le_bytes();
                bus.write(0x0201, lo);
                bus.write(0x0202, hi);
                0x0203
            }
            Mode::AbsoluteY => {
                let [lo, hi] = target.wrapping_sub(u16::from(y)).to_le_bytes();
                bus.write(0x0201, lo);
                bus.write(0x0202, hi);
                0x0203
            }
            Mode::IndirectX => {
                let [lo, hi] = target.to_le_bytes();
                let ptr = 0x20_u16.wrapping_add(u16::from(x));
                bus.write(0x0201, 0x20);
                bus.write(ptr, lo);
                bus.write(ptr.wrapping_add(1), hi);
                0x0202
            }
            Mode::IndirectY => {
                let [lo, hi] = target.wrapping_sub(u16::from(y)).to_le_bytes();
                bus.write(0x0201, 0x20);
                bus.write(0x20, lo);
                bus.write(0x21, hi);
                0x0202
            }
        }
    }

    #[test]
    fn unofficial_rmw_alu_covers_all_families_and_modes() {
        struct Family {
            opcodes: [u8; 7], // izx, zp, abs, zpx, abx, izy, aby
            a: u8,
            carry: bool,
            mem: u8,
            new_mem: u8,
            new_a: u8,
            flags: u8,
        }
        const MODES: &[(Mode, u32)] = &[
            (Mode::IndirectX, 8),
            (Mode::ZeroPage, 5),
            (Mode::Absolute, 6),
            (Mode::ZeroPageX, 6),
            (Mode::AbsoluteX, 7),
            (Mode::IndirectY, 8),
            (Mode::AbsoluteY, 7),
        ];
        const FAMILIES: &[Family] = &[
            Family {
                opcodes: [0x03, 0x07, 0x0F, 0x17, 0x1F, 0x13, 0x1B],
                a: 0x55,
                carry: false,
                mem: 0x81,
                new_mem: 0x02,
                new_a: 0x57,
                flags: CARRY,
            },
            Family {
                opcodes: [0x23, 0x27, 0x2F, 0x37, 0x3F, 0x33, 0x3B],
                a: 0x55,
                carry: true,
                mem: 0x81,
                new_mem: 0x03,
                new_a: 0x01,
                flags: CARRY,
            },
            Family {
                opcodes: [0x43, 0x47, 0x4F, 0x57, 0x5F, 0x53, 0x5B],
                a: 0x55,
                carry: false,
                mem: 0x81,
                new_mem: 0x40,
                new_a: 0x15,
                flags: CARRY,
            },
            Family {
                opcodes: [0x63, 0x67, 0x6F, 0x77, 0x7F, 0x73, 0x7B],
                a: 0x55,
                carry: true,
                mem: 0x81,
                new_mem: 0xC0,
                new_a: 0x16,
                flags: CARRY,
            },
            Family {
                opcodes: [0xC3, 0xC7, 0xCF, 0xD7, 0xDF, 0xD3, 0xDB],
                a: 0x55,
                carry: false,
                mem: 0x00,
                new_mem: 0xFF,
                new_a: 0x55,
                flags: 0,
            },
            Family {
                opcodes: [0xE3, 0xE7, 0xEF, 0xF7, 0xFF, 0xF3, 0xFB],
                a: 0x55,
                carry: false,
                mem: 0xFF,
                new_mem: 0x00,
                new_a: 0x54,
                flags: CARRY,
            },
        ];
        for family in FAMILIES {
            for (index, &(mode, cycles)) in MODES.iter().enumerate() {
                let opcode = family.opcodes[index];
                let target = if matches!(mode, Mode::ZeroPage | Mode::ZeroPageX) {
                    0x42
                } else {
                    0x0342
                };
                let (cpu, mut bus, pc, actual_cycles) =
                    run_rmw_alu_case(opcode, mode, target, family.a, family.carry, family.mem);
                assert_eq!(actual_cycles, cycles, "opcode {opcode:02X}");
                assert_eq!(cpu.pc, pc, "opcode {opcode:02X}");
                assert_eq!(cpu.a, family.new_a, "opcode {opcode:02X}");
                assert_eq!((cpu.x, cpu.y), (0x02, 0x10), "opcode {opcode:02X}");
                assert_eq!(
                    cpu.status & (CARRY | ZERO | NEGATIVE | OVERFLOW),
                    family.flags,
                    "opcode {opcode:02X}"
                );
                assert_eq!(bus.read(target), family.new_mem, "opcode {opcode:02X}");
            }
        }
    }

    fn run_rmw_alu_case(
        opcode: u8,
        mode: Mode,
        target: u16,
        a: u8,
        carry: bool,
        mem: u8,
    ) -> (Cpu, Bus, u16, u32) {
        let mut bus = Bus::new();
        let mut cpu = Cpu::new();
        cpu.pc = 0x0200;
        cpu.a = a;
        cpu.x = 0x02;
        cpu.y = 0x10;
        cpu.status = INTERRUPT | UNUSED | if carry { CARRY } else { 0 };
        bus.write(0x0200, opcode);
        let pc = write_operand_for(&mut bus, mode, target, 0x02, 0x10);
        bus.write(target, mem);
        let cycles = cpu.step(&mut bus).unwrap();
        (cpu, bus, pc, cycles)
    }

    #[test]
    fn unofficial_lax_loads_a_and_x() {
        const CASES: &[(u8, Mode, Option<u16>, u32)] = &[
            (0xA3, Mode::IndirectX, Some(0x0342), 6),
            (0xA7, Mode::ZeroPage, Some(0x42), 3),
            (0xAF, Mode::Absolute, Some(0x0342), 4),
            (0xB7, Mode::ZeroPageY, Some(0x42), 4),
            (0xAB, Mode::Immediate, None, 2),
            (0xB3, Mode::IndirectY, Some(0x0342), 5),
            (0xBF, Mode::AbsoluteY, Some(0x0342), 4),
            (0xB3, Mode::IndirectY, Some(0x030F), 6), // page cross
            (0xBF, Mode::AbsoluteY, Some(0x030F), 5), // page cross
        ];
        for &(opcode, mode, target, cycles) in CASES {
            let mut bus = Bus::new();
            let mut cpu = Cpu::new();
            cpu.pc = 0x0200;
            cpu.x = 0x02;
            cpu.y = 0x10;
            cpu.status = INTERRUPT | UNUSED;
            bus.write(0x0200, opcode);
            let pc = if let Some(target) = target {
                bus.write(target, 0x80);
                write_operand_for(&mut bus, mode, target, 0x02, 0x10)
            } else {
                bus.write(0x0201, 0x80);
                0x0202
            };
            assert_eq!(cpu.step(&mut bus), Ok(cycles), "opcode {opcode:02X}");
            assert_eq!(cpu.pc, pc, "opcode {opcode:02X}");
            assert_eq!((cpu.a, cpu.x), (0x80, 0x80), "opcode {opcode:02X}");
            assert_eq!(
                cpu.status & (CARRY | ZERO | NEGATIVE | OVERFLOW),
                NEGATIVE,
                "opcode {opcode:02X}"
            );
        }
    }

    #[test]
    fn unofficial_sax_stores_a_and_x_mask_without_flags() {
        const CASES: &[(u8, Mode, u16, u32)] = &[
            (0x83, Mode::IndirectX, 0x0342, 6),
            (0x87, Mode::ZeroPage, 0x42, 3),
            (0x8F, Mode::Absolute, 0x0342, 4),
            (0x97, Mode::ZeroPageY, 0x42, 4),
        ];
        for &(opcode, mode, target, cycles) in CASES {
            let mut bus = Bus::new();
            let mut cpu = Cpu::new();
            cpu.pc = 0x0200;
            cpu.a = 0xF0;
            cpu.x = 0x3C;
            cpu.y = 0x10;
            cpu.status = CARRY | OVERFLOW | NEGATIVE | INTERRUPT | UNUSED;
            bus.write(0x0200, opcode);
            let pc = write_operand_for(&mut bus, mode, target, 0x3C, 0x10);
            bus.write(target, 0xAA);
            assert_eq!(cpu.step(&mut bus), Ok(cycles), "opcode {opcode:02X}");
            assert_eq!(cpu.pc, pc, "opcode {opcode:02X}");
            assert_eq!(bus.read(target), 0x30, "opcode {opcode:02X}");
            assert_eq!(
                (cpu.a, cpu.x, cpu.y),
                (0xF0, 0x3C, 0x10),
                "opcode {opcode:02X}"
            );
            assert_eq!(
                cpu.status,
                CARRY | OVERFLOW | NEGATIVE | INTERRUPT | UNUSED,
                "opcode {opcode:02X}"
            );
        }
    }

    #[test]
    fn unofficial_anc_alr_axs() {
        // (opcode, a, imm, expected_a, expected C|Z|N|V; V starts set)
        for (opcode, a, imm, expected_a, flags) in [
            (0x0B, 0xFF, 0x80, 0x80, CARRY | NEGATIVE | OVERFLOW),
            (0x2B, 0xFF, 0x7F, 0x7F, OVERFLOW),
            (0x0B, 0xF0, 0x0F, 0x00, ZERO | OVERFLOW),
        ] {
            let mut bus = Bus::new();
            let mut cpu = Cpu::new();
            cpu.pc = 0x0200;
            cpu.a = a;
            cpu.status = INTERRUPT | UNUSED | OVERFLOW;
            bus.write(0x0200, opcode);
            bus.write(0x0201, imm);
            assert_eq!(cpu.step(&mut bus), Ok(2), "opcode {opcode:02X}");
            assert_eq!(cpu.pc, 0x0202, "opcode {opcode:02X}");
            assert_eq!(cpu.a, expected_a, "opcode {opcode:02X}");
            assert_eq!(
                cpu.status & (CARRY | ZERO | NEGATIVE | OVERFLOW),
                flags,
                "opcode {opcode:02X}"
            );
        }
        // (imm, expected_a, expected C|Z|N|V)
        for (imm, expected_a, flags) in [
            (0x03, 0x01, CARRY | OVERFLOW),
            (0x02, 0x01, OVERFLOW),
            (0x01, 0x00, CARRY | ZERO | OVERFLOW),
        ] {
            let mut bus = Bus::new();
            let mut cpu = Cpu::new();
            cpu.pc = 0x0200;
            cpu.a = 0xFF;
            cpu.status = INTERRUPT | UNUSED | OVERFLOW;
            bus.write(0x0200, 0x4B);
            bus.write(0x0201, imm);
            assert_eq!(cpu.step(&mut bus), Ok(2));
            assert_eq!(cpu.a, expected_a);
            assert_eq!(cpu.status & (CARRY | ZERO | NEGATIVE | OVERFLOW), flags);
        }
        // (a, x, imm, carry_in, expected_x, expected C|Z|N|V; V starts set)
        for (a, x, imm, carry_in, expected_x, flags) in [
            (0xF0, 0x3C, 0x10, false, 0x20, CARRY | OVERFLOW),
            (0xF0, 0x3C, 0x30, true, 0x00, CARRY | ZERO | OVERFLOW),
            (0xF0, 0x3C, 0x30, false, 0x00, CARRY | ZERO | OVERFLOW),
            (0xF0, 0x3C, 0x40, false, 0xF0, NEGATIVE | OVERFLOW),
        ] {
            let mut bus = Bus::new();
            let mut cpu = Cpu::new();
            cpu.pc = 0x0200;
            cpu.a = a;
            cpu.x = x;
            cpu.y = 0x55;
            cpu.status = INTERRUPT | UNUSED | OVERFLOW | if carry_in { CARRY } else { 0 };
            bus.write(0x0200, 0xCB);
            bus.write(0x0201, imm);
            assert_eq!(cpu.step(&mut bus), Ok(2));
            assert_eq!(cpu.pc, 0x0202);
            assert_eq!(cpu.a, a);
            assert_eq!(cpu.x, expected_x);
            assert_eq!(cpu.y, 0x55);
            assert_eq!(cpu.status & (CARRY | ZERO | NEGATIVE | OVERFLOW), flags);
        }
    }

    #[test]
    fn unofficial_eb_is_sbc_immediate() {
        for (a, imm, carry, expected_a, flags) in [
            (0x40, 0x40, true, 0x00, CARRY | ZERO),
            (0x40, 0x41, true, 0xFF, NEGATIVE),
        ] {
            let mut bus = Bus::new();
            let mut cpu = Cpu::new();
            cpu.pc = 0x0200;
            cpu.a = a;
            cpu.status = INTERRUPT | UNUSED | if carry { CARRY } else { 0 };
            bus.write(0x0200, 0xEB);
            bus.write(0x0201, imm);
            assert_eq!(cpu.step(&mut bus), Ok(2));
            assert_eq!(cpu.pc, 0x0202);
            assert_eq!(cpu.a, expected_a);
            assert_eq!(cpu.status & (CARRY | ZERO | NEGATIVE | OVERFLOW), flags);
        }
    }

    #[test]
    fn unsupported_opcodes_are_errors() {
        for opcode in [0x02, 0x8B] {
            let mut bus = Bus::new();
            let mut cpu = Cpu::new();
            cpu.pc = 0x0200;
            bus.write(0x0200, opcode);
            assert_eq!(cpu.step(&mut bus), Err(CpuError::UnsupportedOpcode(opcode)));
            assert_eq!(cpu.pc, 0x0200);
            assert_eq!(cpu.cycles, 0);
        }
    }
}
