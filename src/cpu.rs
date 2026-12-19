use crate::bus::Bus;
use std::error::Error;
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CpuError {
    UnsupportedOpcode(u8),
}

impl fmt::Display for CpuError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedOpcode(opcode) => write!(f, "unsupported opcode 0x{opcode:02X}"),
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
}

impl Cpu {
    pub fn new() -> Self {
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
        }
    }

    pub fn reset(&mut self, bus: &mut Bus) {
        self.sp = 0xFD;
        self.status = INTERRUPT | UNUSED;
        self.pc = Self::read16(bus, 0xFFFC);
        self.nmi_pending = false;
        self.irq_pending = false;
        self.cycles = RESET_CYCLES as u64;
    }

    pub fn request_nmi(&mut self) {
        self.nmi_pending = true;
    }

    pub fn request_irq(&mut self) {
        self.irq_pending = true;
    }

    fn read16(bus: &mut Bus, addr: u16) -> u16 {
        let low = bus.read(addr) as u16;
        let high = bus.read(addr.wrapping_add(1)) as u16;
        low | high << 8
    }

    fn read16_zero_page(bus: &mut Bus, addr: u8) -> u16 {
        let low = bus.read(addr as u16) as u16;
        let high = bus.read((addr.wrapping_add(1)) as u16) as u16;
        low | high << 8
    }

    fn fetch(&mut self, bus: &mut Bus) -> u8 {
        let value = bus.read(self.pc);
        self.pc = self.pc.wrapping_add(1);
        value
    }

    fn fetch16(&mut self, bus: &mut Bus) -> u16 {
        let low = self.fetch(bus) as u16;
        let high = self.fetch(bus) as u16;
        low | high << 8
    }

    fn push(&mut self, bus: &mut Bus, value: u8) {
        bus.write(0x0100 | self.sp as u16, value);
        self.sp = self.sp.wrapping_sub(1);
    }

    fn pop(&mut self, bus: &mut Bus) -> u8 {
        self.sp = self.sp.wrapping_add(1);
        bus.read(0x0100 | self.sp as u16)
    }

    fn push16(&mut self, bus: &mut Bus, value: u16) {
        self.push(bus, (value >> 8) as u8);
        self.push(bus, value as u8);
    }

    fn pop16(&mut self, bus: &mut Bus) -> u16 {
        let low = self.pop(bus) as u16;
        let high = self.pop(bus) as u16;
        low | high << 8
    }

    fn set_zn(&mut self, value: u8) {
        self.status = (self.status & !(ZERO | NEGATIVE))
            | if value == 0 { ZERO } else { 0 }
            | if value & 0x80 != 0 { NEGATIVE } else { 0 };
    }

    fn flag(&self, flag: u8) -> bool {
        self.status & flag != 0
    }

    fn set_flag(&mut self, flag: u8, value: bool) {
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
            Mode::ZeroPage => (self.fetch(bus) as u16, false),
            Mode::ZeroPageX => (self.fetch(bus).wrapping_add(self.x) as u16, false),
            Mode::ZeroPageY => (self.fetch(bus).wrapping_add(self.y) as u16, false),
            Mode::Absolute => (self.fetch16(bus), false),
            Mode::AbsoluteX | Mode::AbsoluteY => {
                let base = self.fetch16(bus);
                let index = if matches!(mode, Mode::AbsoluteX) {
                    self.x
                } else {
                    self.y
                } as u16;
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
                let addr = base.wrapping_add(self.y as u16);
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
        let carry = self.flag(CARRY) as u16;
        let sum = self.a as u16 + value as u16 + carry;
        let result = sum as u8;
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

    fn compare(&mut self, register: u8, value: u8) {
        let result = register.wrapping_sub(value);
        self.set_flag(CARRY, register >= value);
        self.set_zn(result);
    }

    fn branch(&mut self, bus: &mut Bus, condition: bool) -> u32 {
        let offset = self.fetch(bus) as i8;
        if !condition {
            return 2;
        }
        let old_pc = self.pc;
        self.pc = self.pc.wrapping_add(offset as u16);
        3 + u32::from(old_pc & 0xFF00 != self.pc & 0xFF00)
    }

    fn interrupt(&mut self, bus: &mut Bus, vector: u16, break_flag: bool) -> u32 {
        self.push16(bus, self.pc);
        let status = (self.status | UNUSED) | if break_flag { BREAK } else { 0 };
        self.push(bus, status);
        self.set_flag(INTERRUPT, true);
        self.pc = Self::read16(bus, vector);
        7
    }

    fn shift_left(&mut self, value: u8) -> u8 {
        self.set_flag(CARRY, value & 0x80 != 0);
        let result = value << 1;
        self.set_zn(result);
        result
    }

    fn shift_right(&mut self, value: u8) -> u8 {
        self.set_flag(CARRY, value & 1 != 0);
        let result = value >> 1;
        self.set_zn(result);
        result
    }

    fn rotate_left(&mut self, value: u8) -> u8 {
        let carry = self.flag(CARRY) as u8;
        self.set_flag(CARRY, value & 0x80 != 0);
        let result = (value << 1) | carry;
        self.set_zn(result);
        result
    }

    fn rotate_right(&mut self, value: u8) -> u8 {
        let carry = (self.flag(CARRY) as u8) << 7;
        self.set_flag(CARRY, value & 1 != 0);
        let result = (value >> 1) | carry;
        self.set_zn(result);
        result
    }

    pub fn step(&mut self, bus: &mut Bus) -> Result<u32, CpuError> {
        if self.nmi_pending {
            self.nmi_pending = false;
            let cycles = self.interrupt(bus, 0xFFFA, false);
            self.cycles = self.cycles.wrapping_add(cycles as u64);
            return Ok(cycles);
        }
        if self.irq_pending && !self.flag(INTERRUPT) {
            self.irq_pending = false;
            let cycles = self.interrupt(bus, 0xFFFE, false);
            self.cycles = self.cycles.wrapping_add(cycles as u64);
            return Ok(cycles);
        }

        let opcode_pc = self.pc;
        let opcode = self.fetch(bus);
        let cycles = match opcode {
            0x69 => {
                let (v, c) = self.read_operand(bus, Mode::Immediate);
                self.adc(v);
                2 + c as u32
            }
            0x65 => {
                let (v, c) = self.read_operand(bus, Mode::ZeroPage);
                self.adc(v);
                3 + c as u32
            }
            0x75 => {
                let (v, c) = self.read_operand(bus, Mode::ZeroPageX);
                self.adc(v);
                4 + c as u32
            }
            0x6D => {
                let (v, c) = self.read_operand(bus, Mode::Absolute);
                self.adc(v);
                4 + c as u32
            }
            0x7D => {
                let (v, c) = self.read_operand(bus, Mode::AbsoluteX);
                self.adc(v);
                4 + c as u32
            }
            0x79 => {
                let (v, c) = self.read_operand(bus, Mode::AbsoluteY);
                self.adc(v);
                4 + c as u32
            }
            0x61 => {
                let (v, c) = self.read_operand(bus, Mode::IndirectX);
                self.adc(v);
                6 + c as u32
            }
            0x71 => {
                let (v, c) = self.read_operand(bus, Mode::IndirectY);
                self.adc(v);
                5 + c as u32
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
                4 + c as u32
            }
            0x39 => {
                let (v, c) = self.read_operand(bus, Mode::AbsoluteY);
                self.a &= v;
                self.set_zn(self.a);
                4 + c as u32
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
                5 + c as u32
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
                4 + c as u32
            }
            0x19 => {
                let (v, c) = self.read_operand(bus, Mode::AbsoluteY);
                self.a |= v;
                self.set_zn(self.a);
                4 + c as u32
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
                5 + c as u32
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
                4 + c as u32
            }
            0x59 => {
                let (v, c) = self.read_operand(bus, Mode::AbsoluteY);
                self.a ^= v;
                self.set_zn(self.a);
                4 + c as u32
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
                5 + c as u32
            }

            0xE9 => {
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
                4 + c as u32
            }
            0xF9 => {
                let (v, c) = self.read_operand(bus, Mode::AbsoluteY);
                self.sbc(v);
                4 + c as u32
            }
            0xE1 => {
                let (v, _) = self.read_operand(bus, Mode::IndirectX);
                self.sbc(v);
                6
            }
            0xF1 => {
                let (v, c) = self.read_operand(bus, Mode::IndirectY);
                self.sbc(v);
                5 + c as u32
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
                4 + c as u32
            }
            0xD9 => {
                let (v, c) = self.read_operand(bus, Mode::AbsoluteY);
                self.compare(self.a, v);
                4 + c as u32
            }
            0xC1 => {
                let (v, _) = self.read_operand(bus, Mode::IndirectX);
                self.compare(self.a, v);
                6
            }
            0xD1 => {
                let (v, c) = self.read_operand(bus, Mode::IndirectY);
                self.compare(self.a, v);
                5 + c as u32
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
                4 + c as u32
            }
            0xB9 => {
                let (v, c) = self.read_operand(bus, Mode::AbsoluteY);
                self.a = v;
                self.set_zn(v);
                4 + c as u32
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
                5 + c as u32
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
                4 + c as u32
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
                4 + c as u32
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
                let low = bus.read(ptr) as u16;
                let high_addr = (ptr & 0xFF00) | (ptr.wrapping_add(1) & 0x00FF);
                let high = bus.read(high_addr) as u16;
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
                self.status = (self.pop(bus) | UNUSED) & !BREAK;
                self.pc = self.pop16(bus);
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
                self.status = (self.pop(bus) | UNUSED) & !BREAK;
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
            0xEA => 2,
            _ => {
                self.pc = opcode_pc;
                return Err(CpuError::UnsupportedOpcode(opcode));
            }
        };
        self.cycles = self.cycles.wrapping_add(cycles as u64);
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
        if indirect_y {
            bus.write(0x0201, 0x20);
            bus.write(0x20, base as u8);
            bus.write(0x21, (base >> 8) as u8);
        } else {
            bus.write(0x0201, base as u8);
            bus.write(0x0202, (base >> 8) as u8);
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
    fn unsupported_opcodes_are_errors() {
        for opcode in [0x02, 0xEB] {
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
