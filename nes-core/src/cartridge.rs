use std::error::Error;
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mirroring {
    Horizontal,
    Vertical,
    FourScreen,
    OneScreenA,
    OneScreenB,
}

/// MMC1 serial shift-register state, shared by all four $8000-$FFFF registers.
#[derive(Clone, Copy, Debug)]
struct Mmc1 {
    shift: u8,
    shift_count: u8,
    control: u8,
    chr0: u8,
    chr1: u8,
    prg_bank: u8,
}

/// MMC5 state. Power-on values are set in `from_ines`; a CPU reset is not
/// a mapper reset.
#[allow(clippy::struct_excessive_bools)]
#[derive(Clone, Copy, Debug)]
struct Mmc5 {
    prg_mode: u8,         // $5100 bits 0-1
    chr_mode: u8,         // $5101 bits 0-1
    protect1: u8,         // $5102
    protect2: u8,         // $5103
    exram_mode: u8,       // $5104 bits 0-1
    nt_map: u8,           // $5105
    fill_tile: u8,        // $5106
    fill_color: u8,       // $5107 bits 0-1
    prg_banks: [u8; 5],   // $5113-$5117; bit 7 of $5114-$5116 is RAM/ROM
    chr_banks: [u16; 12], // $5120-$512B, 10-bit values composed at write time
    chr_high: u8,         // $5130 bits 0-1
    exram: [u8; 0x400],
    irq_compare: u8,   // $5203
    irq_enabled: bool, // $5204 bit 7 (write)
    irq_pending: bool, // $5204 bit 7 (read)
    in_frame: bool,    // $5204 bit 6 (read)
    scanline_count: u8,
    mult_a: u8, // $5205
    mult_b: u8, // $5206
    mult_product: u16,
    sprite_size16: bool, // PPUCTRL bit 5, tracked only for fully-decoded $2000
    substitutions: bool, // PPUMASK bits 3|4, tracked only for fully-decoded $2001
}

impl Mmc5 {
    const fn power_on() -> Self {
        Self {
            prg_mode: 3,
            chr_mode: 0,
            protect1: 1,
            protect2: 2,
            exram_mode: 3,
            nt_map: 0,
            fill_tile: 0,
            fill_color: 0,
            prg_banks: [0, 0, 0, 0, 0xFF],
            chr_banks: [0; 12],
            chr_high: 0,
            exram: [0; 0x400],
            irq_compare: 0,
            irq_enabled: false,
            irq_pending: false,
            in_frame: false,
            scanline_count: 0,
            mult_a: 0,
            mult_b: 0,
            mult_product: 0,
            sprite_size16: false,
            substitutions: false,
        }
    }

    const fn ram_writable(&self) -> bool {
        self.protect1 & 3 == 2 && self.protect2 & 3 == 1
    }
}

/// MMC3 state. Power-on values are set in `from_ines`; a CPU reset is not
/// a mapper reset. `banks` holds R0-R7 as written ($8001), with R6/R7
/// masked to 6 bits and R0/R1 cleared of the low bit at write time.
#[allow(clippy::struct_excessive_bools)]
#[derive(Clone, Copy, Debug)]
struct Mmc3 {
    banks: [u8; 8],
    selected: u8,             // $8000 bits 0-2
    prg_swap: bool,           // $8000 bit 6
    chr_invert: bool,         // $8000 bit 7
    mirroring_vertical: bool, // $A000 bit 0
    irq_latch: u8,            // $C000
    irq_counter: u8,
    irq_pending: bool,
    irq_enabled: bool,
    reload_pending: bool, // set by $C001, consumed by the next A12 clock
    a12_prev_high: bool,  // last A12 level sampled by `mmc3_a12_sample`
    a12_low_dots: u32,    // consecutive sampled dots with A12 low
}

impl Mmc3 {
    const fn power_on() -> Self {
        Self {
            banks: [0; 8],
            selected: 0,
            prg_swap: false,
            chr_invert: false,
            mirroring_vertical: false,
            irq_latch: 0,
            irq_counter: 0,
            irq_pending: false,
            irq_enabled: false,
            reload_pending: false,
            a12_prev_high: false,
            a12_low_dots: 0,
        }
    }
}

#[allow(clippy::large_enum_variant)] // Mmc5 carries the 1 KiB ExRAM; boxing would ripple through every match.
#[derive(Clone, Copy, Debug)]
enum Mapper {
    Nrom,
    Mmc1(Mmc1),
    Mmc3(Mmc3),
    Mmc5(Mmc5),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CartridgeError(pub String);

impl fmt::Display for CartridgeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Error for CartridgeError {}

#[derive(Clone)]
pub struct Cartridge {
    prg: Vec<u8>,
    chr: Vec<u8>,
    chr_ram: bool,
    /// Header mirroring flag; only meaningful for NROM (MMC1 mirrors via
    /// Control, MMC3 via $A000).
    mirroring: Mirroring,
    /// 8 KiB for mappers 0/1/4, 128 KiB (the MMC5 WRAM capacity) for mapper 5.
    prg_ram: Vec<u8>,
    mapper: Mapper,
}

impl Cartridge {
    #[must_use]
    pub fn empty() -> Self {
        Self {
            prg: vec![0; 0x8000],
            chr: vec![0; 0x2000],
            chr_ram: true,
            mirroring: Mirroring::Horizontal,
            prg_ram: vec![0; 0x2000],
            mapper: Mapper::Nrom,
        }
    }

    /// Decodes NES 2.0 PRG/CHR page counts: bytes 4-5 extended by byte 9's
    /// nibbles into 12-bit counts.
    ///
    /// # Errors
    /// Returns an error for a console type or CPU/PPU timing other than
    /// plain NTSC NES, or for exponent-multiplier sizes.
    fn nes2_sizes(data: &[u8], flags7: u8) -> Result<(usize, usize), CartridgeError> {
        // Console type (flags7 bits 0-1) and CPU/PPU timing (byte 12)
        // other than plain NTSC NES are not emulated.
        if flags7 & 0x03 != 0 {
            return Err(CartridgeError(
                "NES 2.0 console types other than NES/Famicom are not supported".into(),
            ));
        }
        if data[12] != 0 && data[12] != 2 {
            return Err(CartridgeError(
                "only NTSC (or multi-region) NES 2.0 timing is supported".into(),
            ));
        }
        let prg_msb = data[9] & 0x0F;
        let chr_msb = data[9] >> 4;
        // A $F nibble selects exponent-multiplier notation, which only
        // encodes sizes beyond the 12-bit range (over 62 MB PRG) and so
        // can never satisfy the mapper size limits in `from_ines`.
        if prg_msb == 0x0F || chr_msb == 0x0F {
            return Err(CartridgeError(
                "NES 2.0 exponent-multiplier ROM sizes are not supported".into(),
            ));
        }
        Ok((
            usize::from(data[4]) | (usize::from(prg_msb) << 8),
            usize::from(data[5]) | (usize::from(chr_msb) << 8),
        ))
    }

    /// Per-mapper PRG/CHR page-count limits. Callers guarantee `mapper`
    /// is 0, 1, 4, or 5 and `prg_pages` is nonzero.
    ///
    /// # Errors
    /// Returns an error for a size the mapper's bank math cannot represent.
    fn validate_sizes(
        mapper: usize,
        prg_pages: usize,
        chr_pages: usize,
    ) -> Result<(), CartridgeError> {
        if mapper == 5 {
            // MMC5 bank math wraps modulo the ROM size, so non-power-of-two
            // page counts are fine; only the documented ranges are enforced.
            if prg_pages > 64 {
                return Err(CartridgeError(format!(
                    "MMC5 PRG size {prg_pages} pages is not emulated (max 64 pages / 1 MiB)"
                )));
            }
            if chr_pages > 128 {
                return Err(CartridgeError(format!(
                    "MMC5 CHR size {chr_pages} pages is not emulated (max 128 pages / 1 MiB)"
                )));
            }
            return Ok(());
        }
        if mapper == 0 {
            if prg_pages > 2 {
                return Err(CartridgeError(format!(
                    "invalid NROM PRG size: {prg_pages} pages"
                )));
            }
            if chr_pages > 1 {
                return Err(CartridgeError(format!(
                    "invalid NROM CHR size: {chr_pages} pages"
                )));
            }
            return Ok(());
        }
        if mapper == 4 {
            // Bank math masks by hardware width, then wraps modulo the
            // actual ROM size, so non-power-of-two counts are fine; only
            // the documented ranges are enforced. 0 CHR pages is CHR-RAM.
            if prg_pages > 32 {
                return Err(CartridgeError(format!(
                    "MMC3 PRG size {prg_pages} pages is not emulated (max 32 pages / 512 KB)"
                )));
            }
            if chr_pages > 32 {
                return Err(CartridgeError(format!(
                    "MMC3 CHR size {chr_pages} pages is not emulated (max 32 pages / 256 KB)"
                )));
            }
            return Ok(());
        }
        if prg_pages < 2 {
            return Err(CartridgeError("MMC1 needs at least 32 KB PRG".into()));
        }
        if prg_pages > 16 {
            return Err(CartridgeError(format!(
                "MMC1 PRG size {prg_pages} pages is not emulated (max 256 KB; 512 KB SUROM/SXROM boards are unsupported)"
            )));
        }
        // Bank selection masks with `banks - 1`, which only stays in
        // bounds for power-of-two bank counts (32 KB mode adds the
        // address half to the masked base).
        if !prg_pages.is_power_of_two() {
            return Err(CartridgeError(format!(
                "MMC1 PRG size {prg_pages} pages is not a power of two"
            )));
        }
        // Same for CHR: `banks - 1` masking in `mmc1_chr_index`
        // only selects banks correctly for power-of-two counts.
        // 0 pages is CHR-RAM, not a size error.
        if chr_pages != 0 && (!chr_pages.is_power_of_two() || chr_pages > 32) {
            return Err(CartridgeError(format!(
                "MMC1 CHR size {chr_pages} pages is not emulated (max 32 pages / 64 KB, power of two)"
            )));
        }
        Ok(())
    }

    /// Parses an iNES or NES 2.0 image.
    ///
    /// # Errors
    /// Returns an error for an invalid header, unsupported mapper, or truncated ROM.
    pub fn from_ines(data: &[u8]) -> Result<Self, CartridgeError> {
        if data.len() < 16 || data[0..4] != [b'N', b'E', b'S', 0x1A] {
            return Err(CartridgeError("not an iNES ROM".into()));
        }
        let flags6 = data[6];
        let flags7 = data[7];
        // NES 2.0 (flags7 bits 2-3 = 0b10) extends the sizes in bytes 4-5
        // with byte 9's nibbles (12-bit page counts) and the mapper with
        // byte 8's low nibble. Bytes 0-7 otherwise mean the same as iNES,
        // so dumps such as Super Mario Bros. (World) and Tetris (USA),
        // whose byte 9 is 0, parse exactly like their iNES equivalents.
        let nes2 = flags7 & 0x0C == 0x08;
        let (prg_pages, chr_pages) = if nes2 {
            Self::nes2_sizes(data, flags7)?
        } else {
            (usize::from(data[4]), usize::from(data[5]))
        };
        // Submappers (byte 8 high nibble) do not distinguish mappers 0/1/4/5;
        // mapper 4 uses NES 2.0 submapper 0 (original) IRQ behaviour.
        let mapper = usize::from(flags6 >> 4)
            | usize::from(flags7 & 0xF0)
            | if nes2 {
                usize::from(data[8] & 0x0F) << 8
            } else {
                0
            };
        if !matches!(mapper, 0 | 1 | 4 | 5) {
            return Err(CartridgeError(format!("unsupported mapper {mapper}")));
        }
        if prg_pages == 0 {
            return Err(CartridgeError("missing PRG ROM".into()));
        }
        Self::validate_sizes(mapper, prg_pages, chr_pages)?;
        let trainer = if flags6 & 0x04 != 0 { 512 } else { 0 };
        let prg_start = 16 + trainer;
        let prg_len = prg_pages * 0x4000;
        let chr_len = chr_pages * 0x2000;
        if data.len() < prg_start + prg_len + chr_len {
            return Err(CartridgeError("truncated iNES ROM".into()));
        }
        let prg = data[prg_start..prg_start + prg_len].to_vec();
        let chr_start = prg_start + prg_len;
        let (chr, chr_ram) = if chr_pages == 0 {
            (vec![0; 0x2000], true)
        } else {
            (data[chr_start..chr_start + chr_len].to_vec(), false)
        };
        let mirroring = if flags6 & 0x08 != 0 {
            Mirroring::FourScreen
        } else if flags6 & 0x01 != 0 {
            Mirroring::Vertical
        } else {
            Mirroring::Horizontal
        };
        // MMC1 powers on with Control = $0C: PRG mode 3 (last bank fixed at
        // $C000), 8 KB CHR, one-screen A. A CPU reset is not a mapper reset.
        let mapper_state = if mapper == 0 {
            Mapper::Nrom
        } else if mapper == 1 {
            Mapper::Mmc1(Mmc1 {
                shift: 0,
                shift_count: 0,
                control: 0x0C,
                chr0: 0,
                chr1: 0,
                prg_bank: 0,
            })
        } else if mapper == 4 {
            Mapper::Mmc3(Mmc3::power_on())
        } else {
            Mapper::Mmc5(Mmc5::power_on())
        };
        Ok(Self {
            prg,
            chr,
            chr_ram,
            mirroring,
            prg_ram: vec![0; if mapper == 5 { 0x20000 } else { 0x2000 }],
            mapper: mapper_state,
        })
    }

    /// # Panics
    /// Panics if the PRG bank count does not fit in `u8`. `from_ines` and
    /// `empty` only construct cartridges with 2..=16 PRG banks.
    #[must_use]
    pub fn prg_read(&self, addr: u16) -> u8 {
        // Match by reference: `Mapper::Mmc5` is a 1 KiB struct.
        match &self.mapper {
            Mapper::Nrom => {
                let offset = (addr as usize).wrapping_sub(0x8000) % self.prg.len();
                self.prg[offset]
            }
            Mapper::Mmc1(mmc1) => {
                if self.prg.len() == 0x8000 {
                    // SEROM: PRG A14 goes straight to the edge connector.
                    self.prg[(addr as usize).wrapping_sub(0x8000)]
                } else {
                    let banks = self.prg.len() / 0x4000;
                    // Validated at load: 2..=16 banks.
                    let mask = u8::try_from(banks).expect("bank count fits in u8") - 1;
                    // 0 = $8000-$BFFF half, 1 = $C000-$FFFF half.
                    let half = (addr >> 14) & 1;
                    let bank = match (mmc1.control >> 2) & 3 {
                        0 | 1 => {
                            // 32 KB switch: low bank bit ignored, wrap by address lines.
                            let base = mmc1.prg_bank & 0x0E & mask;
                            usize::from(base) + usize::from(half)
                        }
                        2 => {
                            if half == 0 {
                                0
                            } else {
                                usize::from(mmc1.prg_bank & mask)
                            }
                        }
                        _ => {
                            if half == 1 {
                                banks - 1
                            } else {
                                usize::from(mmc1.prg_bank & mask)
                            }
                        }
                    };
                    self.prg[bank * 0x4000 + (addr as usize & 0x3FFF)]
                }
            }
            Mapper::Mmc3(mmc3) => self.mmc3_prg_read(mmc3, addr),
            Mapper::Mmc5(mmc5) => self.mmc5_prg_read(mmc5, addr),
        }
    }

    /// MMC3 PRG window: $8000-$9FFF and $C000-$DFFF are 8 KiB switchable
    /// (R6, or the fixed second-last bank when the $8000 bit-6 swap is
    /// set), $A000-$BFFF is R7, $E000-$FFFF is the fixed last bank.
    /// `from_ines` requires at least one PRG page (2 banks), so the
    /// second-last bank always exists; switchable banks wrap modulo the
    /// actual ROM size.
    fn mmc3_prg_read(&self, mmc3: &Mmc3, addr: u16) -> u8 {
        let banks = self.prg.len() / 0x2000;
        let switchable = |reg: u8| (usize::from(reg & 0x3F) % banks) * 0x2000;
        let offset = match addr {
            0x8000..=0x9FFF if mmc3.prg_swap => (banks - 2) * 0x2000,
            0x8000..=0x9FFF => switchable(mmc3.banks[6]),
            0xA000..=0xBFFF => switchable(mmc3.banks[7]),
            0xC000..=0xDFFF if mmc3.prg_swap => switchable(mmc3.banks[6]),
            0xC000..=0xDFFF => (banks - 2) * 0x2000,
            _ => (banks - 1) * 0x2000,
        } + (addr as usize & 0x1FFF);
        self.prg[offset]
    }

    /// MMC5 PRG window for a CPU address: `(register value, effective 8 KiB
    /// bank, ROM-only)`. 16 KiB windows ignore register bit 0 (CPU A13
    /// supplies it); the 32 KiB window ignores bits 0-1 (CPU A14/A13).
    fn mmc5_prg_window(mmc5: &Mmc5, addr: u16) -> (u8, u8, bool) {
        let bank = |index: usize| mmc5.prg_banks[index];
        let wide = |reg: u8| (reg & 0x7E) | ((addr >> 13) as u8 & 1);
        match mmc5.prg_mode & 3 {
            0 => {
                if addr < 0x8000 {
                    (bank(0), bank(0) & 0x7F, false)
                } else {
                    let reg = bank(4);
                    (reg, (reg & 0x7C) | ((addr >> 13) as u8 & 3), true)
                }
            }
            1 => {
                if addr < 0x8000 {
                    (bank(0), bank(0) & 0x7F, false)
                } else if addr < 0xC000 {
                    (bank(2), wide(bank(2)), false)
                } else {
                    (bank(4), wide(bank(4)), true)
                }
            }
            2 => {
                if addr < 0x8000 {
                    (bank(0), bank(0) & 0x7F, false)
                } else if addr < 0xC000 {
                    (bank(2), wide(bank(2)), false)
                } else if addr < 0xE000 {
                    (bank(3), bank(3) & 0x7F, false)
                } else {
                    (bank(4), bank(4) & 0x7F, true)
                }
            }
            _ => {
                if addr < 0x8000 {
                    (bank(0), bank(0) & 0x7F, false)
                } else if addr < 0xA000 {
                    (bank(1), bank(1) & 0x7F, false)
                } else if addr < 0xC000 {
                    (bank(2), bank(2) & 0x7F, false)
                } else if addr < 0xE000 {
                    (bank(3), bank(3) & 0x7F, false)
                } else {
                    (bank(4), bank(4) & 0x7F, true)
                }
            }
        }
    }

    fn mmc5_prg_read(&self, mmc5: &Mmc5, addr: u16) -> u8 {
        let (reg, bank, rom_only) = Self::mmc5_prg_window(mmc5, addr);
        let offset = usize::from(bank) * 0x2000 + (addr as usize & 0x1FFF);
        if !rom_only && reg & 0x80 == 0 {
            self.prg_ram[offset % self.prg_ram.len()]
        } else {
            self.prg[offset % self.prg.len()]
        }
    }

    fn mmc5_prg_write(&mut self, addr: u16, value: u8) {
        let (writable, offset) = match &self.mapper {
            Mapper::Mmc5(mmc5) => {
                let (reg, bank, rom_only) = Self::mmc5_prg_window(mmc5, addr);
                (
                    !rom_only && reg & 0x80 == 0 && mmc5.ram_writable(),
                    usize::from(bank) * 0x2000 + (addr as usize & 0x1FFF),
                )
            }
            _ => return,
        };
        if writable {
            let len = self.prg_ram.len();
            self.prg_ram[offset % len] = value;
        }
    }

    /// Unified CPU access for $6000-$FFFF: MMC5 banked PRG RAM/ROM, or the
    /// fixed $6000-$7FFF RAM window plus `prg_read` for mappers 0/1/4.
    #[must_use]
    pub fn cpu_read(&self, addr: u16) -> u8 {
        match &self.mapper {
            Mapper::Mmc5(mmc5) => self.mmc5_prg_read(mmc5, addr),
            _ => {
                if addr < 0x8000 {
                    self.prg_ram_read(addr)
                } else {
                    self.prg_read(addr)
                }
            }
        }
    }

    /// Unified CPU write for $6000-$FFFF (see `cpu_read`).
    pub fn cpu_write(&mut self, addr: u16, value: u8) {
        if matches!(self.mapper, Mapper::Mmc5(_)) {
            self.mmc5_prg_write(addr, value);
        } else if addr < 0x8000 {
            self.prg_ram_write(addr, value);
        } else {
            self.prg_write(addr, value);
        }
    }

    pub fn prg_write(&mut self, addr: u16, value: u8) {
        if matches!(self.mapper, Mapper::Mmc5(_)) {
            self.mmc5_prg_write(addr, value);
            return;
        }
        if let Mapper::Mmc3(mmc3) = &mut self.mapper {
            Self::mmc3_write(mmc3, addr, value);
            return;
        }
        let Mapper::Mmc1(mmc1) = &mut self.mapper else {
            return; // NROM has no writable PRG registers.
        };
        if value & 0x80 != 0 {
            // Reset write: clear the shift register and lock the last PRG bank
            // at $C000-$FFFF; CHR mode and mirroring are untouched.
            mmc1.shift = 0;
            mmc1.shift_count = 0;
            mmc1.control |= 0x0C;
            return;
        }
        mmc1.shift = (mmc1.shift >> 1) | ((value & 1) << 4);
        mmc1.shift_count = mmc1.shift_count.wrapping_add(1);
        if mmc1.shift_count != 5 {
            return;
        }
        // Fifth write: latch into the register chosen by bits 14/13 of this
        // write's address, then clear the shift register.
        mmc1.shift_count = 0;
        let latched = mmc1.shift;
        mmc1.shift = 0;
        match addr & 0x6000 {
            0x0000 => mmc1.control = latched,
            0x2000 => mmc1.chr0 = latched,
            0x4000 => mmc1.chr1 = latched,
            // $E000-$FFFF: PRG bank. SEROM (32 KB PRG) ignores these writes.
            _ => {
                if self.prg.len() > 0x8000 {
                    mmc1.prg_bank = latched;
                }
            }
        }
    }

    /// MMC3 registers, selected by the even/odd bit within each
    /// $8000-$9FFF, $A000-$BFFF, $C000-$DFFF, $E000-$FFFF pair. $A001
    /// (PRG RAM protect) is a no-op: the $6000-$7FFF RAM stays always
    /// writable, as in the fixed-window fallback in `prg_ram_read`.
    fn mmc3_write(mmc3: &mut Mmc3, addr: u16, value: u8) {
        match addr & 0xE001 {
            0x8000 => {
                mmc3.selected = value & 7;
                mmc3.prg_swap = value & 0x40 != 0;
                mmc3.chr_invert = value & 0x80 != 0;
            }
            0x8001 => {
                mmc3.banks[usize::from(mmc3.selected)] = match mmc3.selected {
                    0 | 1 => value & 0xFE, // 2 KiB banks: even banks only
                    6 | 7 => value & 0x3F, // PRG banks: 6-bit
                    _ => value,
                };
            }
            0xA000 => mmc3.mirroring_vertical = value & 1 != 0,
            0xC000 => mmc3.irq_latch = value,
            // $C001 ORs $80 into the counter (Sharp MMC3 behaviour), so
            // the next A12 clock reloads from the latch instead of
            // decrementing towards zero.
            0xC001 => {
                mmc3.irq_counter |= 0x80;
                mmc3.reload_pending = true;
            }
            // Disable + acknowledge: clears pending, never re-enables.
            0xE000 => {
                mmc3.irq_pending = false;
                mmc3.irq_enabled = false;
            }
            // Enable only: never synthesises an IRQ from a stale counter.
            0xE001 => mmc3.irq_enabled = true,
            _ => {} // $A001: PRG RAM protect, skipped (see above).
        }
    }

    /// Physical CHR offset for an MMC3 address (1 KiB pages). Normally
    /// $0000-$0FFF are the 2 KiB R0/R1 banks and $1000-$1FFF are the
    /// 1 KiB R2-R5 banks; the $8000 bit-7 inversion swaps the two
    /// groups. Applies to CHR-ROM and CHR-RAM alike.
    fn mmc3_chr_index(mmc3: &Mmc3, chr_len: usize, addr: u16) -> usize {
        if chr_len == 0 {
            return 0;
        }
        let pages = chr_len / 0x400;
        let page = |reg: u8| (usize::from(reg) % pages) * 0x400;
        // R0/R1 values are even 1 KiB page numbers, so every branch
        // adds only the offset within the 1 KiB page.
        let page_offset = addr as usize & 0x3FF;
        if addr < 0x1000 {
            if mmc3.chr_invert {
                page(mmc3.banks[2 + usize::from((addr >> 10) & 3)]) + page_offset
            } else {
                page(mmc3.banks[usize::from((addr >> 11) & 1)]) + page_offset
            }
        } else if mmc3.chr_invert {
            page(mmc3.banks[usize::from((addr >> 11) & 1)]) + page_offset
        } else {
            page(mmc3.banks[2 + usize::from((addr >> 10) & 3)]) + page_offset
        }
    }

    // Physical CHR offset for an MMC1 address, honouring the 4 KB/8 KB
    // mode. Applies to CHR-ROM and CHR-RAM alike (CHR-RAM is 8 KB, so it
    // has two 4 KB banks or one 8 KB bank).
    fn mmc1_chr_index(mmc1: Mmc1, chr_len: usize, addr: u16) -> usize {
        if mmc1.control & 0x10 != 0 {
            // Switchable 4 KB mode: chr0 → $0000, chr1 → $1000.
            let banks = chr_len / 0x1000;
            let reg = if addr & 0x1000 != 0 {
                mmc1.chr1
            } else {
                mmc1.chr0
            };
            let bank = usize::from(reg) & (banks - 1);
            bank * 0x1000 + (addr as usize & 0x0FFF)
        } else {
            // Switchable 8 KB mode: chr0 selects the pair, low bit ignored.
            let banks = chr_len / 0x2000;
            let bank = usize::from(mmc1.chr0 >> 1) & (banks - 1);
            bank * 0x2000 + (addr as usize & 0x1FFF)
        }
    }

    /// CHR window bytes and shift `k` for a CHR mode: the 10-bit bank
    /// register's low `k` bits are passthrough (CPU A10..A12) and the bank
    /// index is `bank >> k`. Mode 0 = 8 KiB, 1 = 4 KiB, 2 = 2 KiB, 3 = 1 KiB.
    const fn chr_window(mode: u8) -> (usize, u8) {
        match mode & 3 {
            0 => (0x2000, 3),
            1 => (0x1000, 2),
            2 => (0x800, 1),
            _ => (0x400, 0),
        }
    }

    /// Composes a 10-bit CHR bank from a CPU write: `$5130` supplies the top
    /// two bits and the data byte is shifted up by the mode's passthrough
    /// count `k`, with its low `k` bits duplicated (they are ignored on
    /// fetch, where `bank >> k` selects the window).
    const fn compose_chr_bank(value: u8, chr_mode: u8, chr_high: u8) -> u16 {
        let (_, k) = Self::chr_window(chr_mode);
        let low_mask = if k == 0 { 0 } else { (1u8 << k) - 1 };
        ((chr_high & 3) as u16) << 8 | (value as u16) << k | ((value & low_mask) as u16)
    }

    /// Physical CHR offset for an MMC5 address. `sprite` selects the fetch
    /// kind: in 8x16 sprite mode (PPUCTRL bit 5 with PPUMASK bits 3|4 set)
    /// background fetches use $5128-$512B instead of $5120-$5127 (see
    /// `NESDev` "CHR select $5120-$512B"). Sprite fetches use the normal
    /// $5120-$5127 mapping, honouring the CHR mode window like any other
    /// fetch — hardcoding a 1 KiB window there duplicated the second half
    /// of every larger unit (Street Fighter II demo's fighters).
    fn mmc5_chr_index(&self, mmc5: &Mmc5, addr: u16, sprite: bool) -> usize {
        if mmc5.sprite_size16 && mmc5.substitutions && !sprite {
            let (window, k) = Self::chr_window(mmc5.chr_mode);
            let reg = 8 + match k {
                0 => usize::from((addr >> 10) & 3),
                1 => usize::from((addr >> 11) & 1) * 2 + 1,
                _ => 3,
            };
            let bank = mmc5.chr_banks[reg];
            // Same window formula as the normal path: $5128-$512B select a
            // window of the CHR mode's size (the bank's low `k` bits were
            // duplicated at write time and are ignored here).
            return ((usize::from(bank >> k) * window) % self.chr.len())
                + (addr as usize & (window - 1));
        }
        let (window, k) = Self::chr_window(mmc5.chr_mode);
        // $5127 covers the first window in every mode above 1 KiB, so the
        // register index counts down from 7 by (1 << k) per window.
        let reg = (usize::from(addr >> (10 + k)) << k) + ((1 << k) - 1);
        let bank = mmc5.chr_banks[reg];
        ((usize::from(bank >> k) * window) % self.chr.len()) + (addr as usize & (window - 1))
    }

    #[must_use]
    pub fn chr_read(&self, addr: u16, sprite: bool) -> u8 {
        match self.mapper {
            Mapper::Nrom => self.chr[(addr as usize & 0x1FFF) % self.chr.len()],
            Mapper::Mmc1(mmc1) => self.chr[Self::mmc1_chr_index(mmc1, self.chr.len(), addr)],
            Mapper::Mmc3(mmc3) => self.chr[Self::mmc3_chr_index(&mmc3, self.chr.len(), addr)],
            Mapper::Mmc5(mmc5) => self.chr[self.mmc5_chr_index(&mmc5, addr, sprite)],
        }
    }

    pub fn chr_write(&mut self, addr: u16, value: u8) {
        if !self.chr_ram {
            return;
        }
        let index = match &self.mapper {
            Mapper::Mmc1(mmc1) => Self::mmc1_chr_index(*mmc1, self.chr.len(), addr),
            Mapper::Mmc3(mmc3) => Self::mmc3_chr_index(mmc3, self.chr.len(), addr),
            Mapper::Mmc5(mmc5) => self.mmc5_chr_index(mmc5, addr, false),
            Mapper::Nrom => (addr as usize & 0x1FFF) % self.chr.len(),
        };
        self.chr[index] = value;
    }

    #[must_use]
    pub const fn mirroring(&self) -> Mirroring {
        match self.mapper {
            // MMC5 nametables are dispatched by `nametable`/`write_nametable`;
            // this value is never used for mapper 5.
            Mapper::Mmc5(_) => Mirroring::Horizontal,
            Mapper::Nrom => self.mirroring,
            Mapper::Mmc3(mmc3) => {
                if mmc3.mirroring_vertical {
                    Mirroring::Vertical
                } else {
                    Mirroring::Horizontal
                }
            }
            Mapper::Mmc1(mmc1) => match mmc1.control & 3 {
                0 => Mirroring::OneScreenA,
                1 => Mirroring::OneScreenB,
                2 => Mirroring::Vertical,
                _ => Mirroring::Horizontal,
            },
        }
    }

    /// The fixed $6000-$7FFF window: $5113 banked (and protect-gated on
    /// write) for MMC5, the 8 KiB RAM directly for mappers 0/1/4.
    #[must_use]
    pub fn prg_ram_read(&self, addr: u16) -> u8 {
        match self.mapper {
            Mapper::Mmc5(mmc5) => {
                let offset =
                    usize::from(mmc5.prg_banks[0] & 0x7F) * 0x2000 + (addr as usize & 0x1FFF);
                self.prg_ram[offset % self.prg_ram.len()]
            }
            _ => self.prg_ram[(addr.wrapping_sub(0x6000) as usize) & 0x1FFF],
        }
    }

    pub fn prg_ram_write(&mut self, addr: u16, value: u8) {
        let (writable, offset) = match self.mapper {
            Mapper::Mmc5(mmc5) => (
                mmc5.ram_writable(),
                usize::from(mmc5.prg_banks[0] & 0x7F) * 0x2000 + (addr as usize & 0x1FFF),
            ),
            _ => (true, (addr.wrapping_sub(0x6000) as usize) & 0x1FFF),
        };
        if writable {
            let len = self.prg_ram.len();
            self.prg_ram[offset % len] = value;
        }
    }

    /// Tracks the fully-decoded $2000/$2001 writes the MMC5 monitors.
    /// Mirrors ($2008+) must not be called here.
    pub const fn mmc5_ppu_write(&mut self, addr: u16, value: u8) {
        if let Mapper::Mmc5(mmc5) = &mut self.mapper {
            match addr {
                0x2000 => mmc5.sprite_size16 = value & 0x20 != 0,
                0x2001 => mmc5.substitutions = value & 0x18 != 0,
                _ => {}
            }
        }
    }

    /// MMC5 writes in $5000-$5FFF. Audio ($5000-$5015) and the MMC5A
    /// registers ($5207+) are no-ops in Phase 1.
    pub fn mmc5_write(&mut self, addr: u16, value: u8) {
        let Mapper::Mmc5(mmc5) = &mut self.mapper else {
            return;
        };
        match addr {
            0x5100 => mmc5.prg_mode = value & 3,
            0x5101 => mmc5.chr_mode = value & 3,
            0x5102 => mmc5.protect1 = value,
            0x5103 => mmc5.protect2 = value,
            0x5104 => mmc5.exram_mode = value & 3,
            0x5105 => mmc5.nt_map = value,
            0x5106 => mmc5.fill_tile = value,
            0x5107 => mmc5.fill_color = value & 3,
            0x5113..=0x5117 => mmc5.prg_banks[(addr - 0x5113) as usize] = value,
            0x5120..=0x512B => {
                let composed = Self::compose_chr_bank(value, mmc5.chr_mode, mmc5.chr_high);
                mmc5.chr_banks[(addr - 0x5120) as usize] = composed;
            }
            0x5130 => mmc5.chr_high = value & 3,
            0x5203 => mmc5.irq_compare = value,
            0x5204 => mmc5.irq_enabled = value & 0x80 != 0,
            0x5205 => {
                mmc5.mult_a = value;
                mmc5.mult_product = u16::from(mmc5.mult_a) * u16::from(mmc5.mult_b);
            }
            0x5206 => {
                mmc5.mult_b = value;
                mmc5.mult_product = u16::from(mmc5.mult_a) * u16::from(mmc5.mult_b);
            }
            0x5C00..=0x5FFF if mmc5.exram_mode & 3 == 2 => {
                mmc5.exram[(addr - 0x5C00) as usize] = value;
            }
            _ => {}
        }
    }

    /// MMC5 reads in $5000-$5FFF; audio and unmapped addresses read 0.
    pub fn mmc5_read(&mut self, addr: u16) -> u8 {
        match &mut self.mapper {
            Mapper::Mmc5(mmc5) => match addr {
                0x5204 => {
                    let result = (u8::from(mmc5.irq_pending) << 7) | (u8::from(mmc5.in_frame) << 6);
                    mmc5.irq_pending = false; // reading acknowledges the IRQ
                    result
                }
                0x5205 => (mmc5.mult_product & 0xFF) as u8,
                0x5206 => (mmc5.mult_product >> 8) as u8,
                0x5C00..=0x5FFF if mmc5.exram_mode & 3 >= 2 => mmc5.exram[(addr - 0x5C00) as usize],
                _ => 0,
            },
            _ => 0,
        }
    }

    /// Dot-4 scanline detection approximation (see `Bus::clock`): the first
    /// call after a frame gap sets the in-frame flag and resets the counter,
    /// later calls increment it and raise the pending flag on a match.
    pub const fn mmc5_scanline(&mut self) {
        if let Mapper::Mmc5(mmc5) = &mut self.mapper {
            if mmc5.in_frame {
                mmc5.scanline_count = mmc5.scanline_count.wrapping_add(1);
                if mmc5.irq_compare != 0 && mmc5.scanline_count == mmc5.irq_compare {
                    mmc5.irq_pending = true;
                }
            } else {
                mmc5.in_frame = true;
                mmc5.scanline_count = 0;
            }
        }
    }

    pub const fn mmc5_clear_frame(&mut self) {
        if let Mapper::Mmc5(mmc5) = &mut self.mapper {
            mmc5.in_frame = false;
        }
    }

    /// Vector-fetch ($FFFA/$FFFB) reset: clear the counter and pending flag.
    pub const fn mmc5_reset_scanline(&mut self) {
        if let Mapper::Mmc5(mmc5) = &mut self.mapper {
            mmc5.in_frame = false;
            mmc5.scanline_count = 0;
            mmc5.irq_pending = false;
        }
    }

    #[must_use]
    pub const fn mmc5_irq_asserted(&self) -> bool {
        matches!(&self.mapper, Mapper::Mmc5(mmc5) if mmc5.irq_pending && mmc5.irq_enabled)
    }

    /// One tick of the MMC3 IRQ counter, as driven by `mmc3_a12_sample`.
    /// NES 2.0 submapper 0 behaviour: a tick reloads from the latch when
    /// a reload is pending or the counter is already 0, otherwise it
    /// decrements; a resulting counter of 0 asserts pending when IRQs
    /// are enabled, so a latch of 0 fires on every tick.
    /// One MMC3 IRQ-counter clock (submapper 0 behaviour, see `mmc3_scanline`).
    const fn mmc3_clock(mmc3: &mut Mmc3) {
        if mmc3.reload_pending || mmc3.irq_counter == 0 {
            mmc3.irq_counter = mmc3.irq_latch;
            mmc3.reload_pending = false;
        } else {
            mmc3.irq_counter -= 1;
        }
        if mmc3.irq_counter == 0 && mmc3.irq_enabled {
            mmc3.irq_pending = true;
        }
    }

    pub const fn mmc3_scanline(&mut self) {
        if let Mapper::Mmc3(mmc3) = &mut self.mapper {
            Self::mmc3_clock(mmc3);
        }
    }

    /// Feeds one PPU dot's A12 level (from `Ppu::a12`) into the MMC3
    /// IRQ filter: a rising edge clocks the counter only after A12 has
    /// been low for at least three M2 falling edges, modelled as at
    /// least seven sampled dots. A low run between pattern fetches is
    /// four dots (nametable + attribute) and between sprite slots six
    /// dots (the garbage fetches), so neither qualifies; only phase
    /// transitions (sprite phase, scanline boundary) and `$2006`/
    /// `$2007` accesses separated by whole CPU instructions do. Called
    /// once per dot from `Bus::clock`, so `$2006`/`$2007` accesses are
    /// covered through the `v` register's A12 bit as well.
    pub const fn mmc3_a12_sample(&mut self, high: bool) {
        if let Mapper::Mmc3(mmc3) = &mut self.mapper {
            if high {
                if !mmc3.a12_prev_high && mmc3.a12_low_dots >= 7 {
                    Self::mmc3_clock(mmc3);
                }
                mmc3.a12_low_dots = 0;
            } else {
                mmc3.a12_low_dots += 1;
            }
            mmc3.a12_prev_high = high;
        }
    }

    #[must_use]
    pub const fn mmc3_irq_asserted(&self) -> bool {
        matches!(&self.mapper, Mapper::Mmc3(mmc3) if mmc3.irq_pending && mmc3.irq_enabled)
    }

    const fn fill_byte(mmc5: &Mmc5, within: usize) -> u8 {
        if within < 0x3C0 {
            mmc5.fill_tile
        } else {
            let color = mmc5.fill_color & 3;
            color | color << 2 | color << 4 | color << 6
        }
    }

    /// MMC5 nametable byte for PPU address $2000-$2EFF (mirrors folded by
    /// the offset mask). `Some` only for MMC5; other mappers use mirroring.
    /// In `ExRAM` modes %10/%11 the PPU reads zeros; fill mode returns the
    /// tile or replicated attribute byte.
    #[must_use]
    pub const fn nametable(&self, addr: u16, ciram: &[u8; 0x1000]) -> Option<u8> {
        let Mapper::Mmc5(mmc5) = &self.mapper else {
            return None;
        };
        let offset = (addr.wrapping_sub(0x2000) & 0x0FFF) as usize;
        let source = (mmc5.nt_map >> ((offset >> 10) * 2)) & 3;
        let within = offset & 0x3FF;
        Some(match source {
            0 => ciram[within],
            1 => ciram[0x400 + within],
            2 if mmc5.exram_mode & 3 < 2 => mmc5.exram[within],
            3 => Self::fill_byte(mmc5, within),
            _ => 0,
        })
    }

    /// MMC5 nametable write; returns false for other mappers (use mirroring).
    /// ExRAM-mode %10/%11 writes and fill-mode writes are ignored.
    pub const fn write_nametable(
        &mut self,
        addr: u16,
        value: u8,
        ciram: &mut [u8; 0x1000],
    ) -> bool {
        let Mapper::Mmc5(mmc5) = &mut self.mapper else {
            return false;
        };
        let offset = (addr.wrapping_sub(0x2000) & 0x0FFF) as usize;
        let source = (mmc5.nt_map >> ((offset >> 10) * 2)) & 3;
        let within = offset & 0x3FF;
        match source {
            0 => ciram[within] = value,
            1 => ciram[0x400 + within] = value,
            2 if mmc5.exram_mode & 3 < 2 => mmc5.exram[within] = value,
            _ => {}
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rom(flags6: u8, prg_pages: u8, chr_pages: u8) -> Vec<u8> {
        let trainer_len = if flags6 & 0x04 != 0 { 512 } else { 0 };
        let mut data =
            vec![0; 16 + trainer_len + prg_pages as usize * 0x4000 + chr_pages as usize * 0x2000];
        data[0..4].copy_from_slice(b"NES\x1A");
        data[4] = prg_pages;
        data[5] = chr_pages;
        data[6] = flags6;
        data
    }

    #[test]
    fn parses_and_mirrors_16k_prg() {
        let mut data = rom(0, 1, 1);
        data[16] = 0x42;
        data[16 + 0x4000] = 0x99;
        let cart = Cartridge::from_ines(&data).unwrap();
        assert_eq!(cart.prg_read(0x8000), 0x42);
        assert_eq!(cart.prg_read(0xC000), 0x42);
        assert_eq!(cart.chr_read(0, false), 0x99);
    }

    #[test]
    fn rejects_other_mappers() {
        // 0x20 is mapper 2 (UxROM); mapper 1 is supported and tested below.
        let data = rom(0x20, 1, 0);
        assert!(Cartridge::from_ines(&data).is_err());
    }

    #[test]
    fn rejects_malformed_headers() {
        let mut data = rom(0, 1, 0);
        for len in 0..16 {
            assert!(Cartridge::from_ines(&data[..len]).is_err());
        }
        data[0] = b'X';
        assert!(Cartridge::from_ines(&data).is_err());
    }

    #[test]
    fn skips_trainer() {
        let mut data = rom(0x04, 1, 1);
        let prg_start = 16 + 512;
        data[16] = 0xAA;
        data[prg_start] = 0x42;
        data[prg_start + 0x4000] = 0x99;
        let cart = Cartridge::from_ines(&data).unwrap();
        assert_eq!(cart.prg_read(0x8000), 0x42);
        assert_eq!(cart.chr_read(0, false), 0x99);
    }

    #[test]
    fn rejects_truncated_sections() {
        let mut trainer = rom(0x04, 1, 0);
        trainer.truncate(16 + 512 - 1);
        assert!(Cartridge::from_ines(&trainer).is_err());

        let mut prg = rom(0, 1, 0);
        prg.truncate(16 + 0x4000 - 1);
        assert!(Cartridge::from_ines(&prg).is_err());

        let mut chr = rom(0, 1, 1);
        chr.truncate(16 + 0x4000 + 0x2000 - 1);
        assert!(Cartridge::from_ines(&chr).is_err());
    }

    #[test]
    fn validates_nrom_sizes() {
        for prg_pages in [1, 2] {
            for chr_pages in [0, 1] {
                assert!(Cartridge::from_ines(&rom(0, prg_pages, chr_pages)).is_ok());
            }
        }
        assert!(Cartridge::from_ines(&rom(0, 0, 0)).is_err());
        assert!(Cartridge::from_ines(&rom(0, 3, 0)).is_err());
        assert!(Cartridge::from_ines(&rom(0, 1, 2)).is_err());
    }

    // --- MMC1 (mapper 1) ---

    /// MMC1 cart where PRG page N starts with byte N and each CHR 4 KB page P
    /// starts with byte P, so bank selection is directly observable.
    fn marked_mmc1_cart(prg_pages: u8, chr_pages: u8) -> Cartridge {
        let mut data = rom(0x10, prg_pages, chr_pages);
        for page in 0..prg_pages as usize {
            data[16 + page * 0x4000] = u8::try_from(page).expect("PRG page fits in u8");
        }
        let chr_start = 16 + prg_pages as usize * 0x4000;
        for page in 0..chr_pages as usize * 2 {
            for offset in 0..0x1000 {
                data[chr_start + page * 0x1000 + offset] =
                    u8::try_from(page).expect("CHR page fits in u8");
            }
        }
        Cartridge::from_ines(&data).unwrap()
    }

    /// Writes `value` LSB-first into the shared shift register via `addr`.
    fn write_shift(cart: &mut Cartridge, addr: u16, value: u8) {
        for i in 0..5 {
            cart.prg_write(addr, (value >> i) & 1);
        }
    }

    #[test]
    fn mmc1_header_shapes() {
        // Tetris shape: 32 KB PRG + 16 KB CHR, mapper 1.
        assert!(Cartridge::from_ines(&rom(0x10, 2, 2)).is_ok());
        // MMC1 with CHR-RAM.
        assert!(Cartridge::from_ines(&rom(0x10, 2, 0)).is_ok());
        // Up to 256 KB PRG.
        assert!(Cartridge::from_ines(&rom(0x10, 16, 1)).is_ok());
        // MMC1 needs at least 32 KB PRG.
        assert!(Cartridge::from_ines(&rom(0x10, 1, 0)).is_err());
        // 512 KB boards (SUROM/SXROM) are rejected by size, not mistranslated.
        assert!(Cartridge::from_ines(&rom(0x10, 32, 0)).is_err());
        // Non-power-of-two bank counts would index past the PRG vector in
        // 32 KB mode; reject them at load instead of panicking at run time.
        for prg_pages in [3, 5, 6, 7, 9, 12, 15] {
            assert!(Cartridge::from_ines(&rom(0x10, prg_pages, 0)).is_err());
        }
        for prg_pages in [2, 4, 8, 16] {
            assert!(Cartridge::from_ines(&rom(0x10, prg_pages, 0)).is_ok());
        }
        // CHR sizes: 0 (CHR-RAM) or power-of-two up to 64 KB (32 pages).
        for chr_pages in [0, 1, 2, 4, 8, 16, 32] {
            assert!(Cartridge::from_ines(&rom(0x10, 2, chr_pages)).is_ok());
        }
        for chr_pages in [3, 5, 6, 7, 9, 12, 15, 33, 48] {
            assert!(Cartridge::from_ines(&rom(0x10, 2, chr_pages)).is_err());
        }
    }

    #[test]
    fn accepts_nes_2_0_headers_with_ines_compatible_sizes() {
        // Super Mario Bros. (World) shape: mapper 0, 2 PRG + 1 CHR page,
        // vertical mirroring, byte 9 = 0, byte 15 = standard controllers.
        let mut smb = rom(0x01, 2, 1);
        smb[7] = 0x08;
        smb[15] = 0x01;
        smb[16] = 0x42;
        smb[16 + 0x4000] = 0x43; // first byte of the second 16 KB PRG page
        smb[16 + 0x8000] = 0x99; // first CHR byte: two 16 KB PRG pages precede it
        let cart = Cartridge::from_ines(&smb).unwrap();
        assert_eq!(cart.mirroring(), Mirroring::Vertical);
        assert_eq!(cart.prg_read(0x8000), 0x42);
        assert_eq!(cart.prg_read(0xC000), 0x43);
        assert_eq!(cart.chr_read(0, false), 0x99);
        // Tetris (USA) shape: mapper 1, 2 PRG + 2 CHR pages, submapper 5.
        let mut tetris = rom(0x10, 2, 2);
        tetris[7] = 0x08;
        tetris[8] = 0x50;
        assert!(Cartridge::from_ines(&tetris).is_ok());
    }

    #[test]
    fn nes_2_0_sizes_use_byte_9_nibbles() {
        // A non-zero byte 9 nibble extends the page count past 255, which
        // no supported mapper allows; the header must not be read as
        // the byte 4/5 values alone.
        let mut prg = rom(0, 0, 1);
        prg[7] = 0x08;
        prg[9] = 0x01; // 256 PRG pages
        assert!(Cartridge::from_ines(&prg).is_err());
        let mut chr = rom(0, 1, 0);
        chr[7] = 0x08;
        chr[9] = 0x10; // 256 CHR pages
        assert!(Cartridge::from_ines(&chr).is_err());
        // Exponent-multiplier notation is out of range for mappers 0/1.
        for byte9 in [0x0F, 0xF0] {
            let mut data = rom(0, 1, 1);
            data[7] = 0x08;
            data[9] = byte9;
            assert!(Cartridge::from_ines(&data).is_err());
        }
    }

    #[test]
    fn rejects_unsupported_nes_2_0_features() {
        // Vs. System console type.
        let mut vs = rom(0, 1, 1);
        vs[7] = 0x09;
        assert!(Cartridge::from_ines(&vs).is_err());
        // PAL timing.
        let mut pal = rom(0, 1, 1);
        pal[7] = 0x08;
        pal[12] = 0x01;
        assert!(Cartridge::from_ines(&pal).is_err());
        // Mapper high bits in byte 8 (mapper 256).
        let mut mapper = rom(0, 1, 1);
        mapper[7] = 0x08;
        mapper[8] = 0x01;
        assert!(Cartridge::from_ines(&mapper).is_err());
    }

    #[test]
    fn mmc1_reset_state_locks_last_prg_bank() {
        let cart = marked_mmc1_cart(4, 1);
        // Control = $0C: PRG mode 3 (last bank fixed at $C000), 8 KB CHR,
        // arrangement 0 → one-screen A, all banks 0.
        assert_eq!(cart.mirroring(), Mirroring::OneScreenA);
        assert_eq!(cart.prg_read(0x8000), 0);
        assert_eq!(cart.prg_read(0xC000), 3);
        assert_eq!(cart.chr_read(0x0000, false), 0);
        assert_eq!(cart.chr_read(0x1000, false), 1);
    }

    #[test]
    fn mmc1_latches_each_register_on_the_fifth_write() {
        let mut cart = marked_mmc1_cart(4, 2);
        // Four writes alone must not change anything.
        for i in 0..4 {
            cart.prg_write(0x8000, (0x09 >> i) & 1);
        }
        assert_eq!(cart.mirroring(), Mirroring::OneScreenA);
        // The fifth write latches Control: $09 = arrangement 1 + PRG mode 2
        // (bit 4 of $09 is 0).
        cart.prg_write(0x8000, 0);
        assert_eq!(cart.mirroring(), Mirroring::OneScreenB);
        // CHR bank 0 via $A000: value 3 → 8 KB unit 1 → pages 2-3.
        write_shift(&mut cart, 0xA000, 3);
        assert_eq!(cart.chr_read(0x0000, false), 2);
        // PRG bank via $E000; mode 2 fixes the first bank at $8000.
        write_shift(&mut cart, 0xE000, 2);
        assert_eq!(cart.prg_read(0x8000), 0);
        assert_eq!(cart.prg_read(0xC000), 2);
    }

    #[test]
    fn mmc1_fifth_write_address_selects_the_register() {
        let mut cart = marked_mmc1_cart(4, 2);
        // The shift register is shared across addresses; the fifth write's
        // address decides where the latched value lands.
        cart.prg_write(0xA000, 0);
        cart.prg_write(0xA000, 1);
        cart.prg_write(0x8000, 0);
        cart.prg_write(0x8000, 0);
        cart.prg_write(0xE000, 0); // fifth write → PRG bank = 2
        assert_eq!(cart.prg_read(0x8000), 2); // mode 3: $8000 = bank & 3
        // chr0 and Control are untouched.
        assert_eq!(cart.chr_read(0x0000, false), 0);
        assert_eq!(cart.mirroring(), Mirroring::OneScreenA);
    }

    #[test]
    fn mmc1_bit7_write_clears_shift_and_locks_prg_mode() {
        let mut cart = marked_mmc1_cart(4, 1);
        // Partial shift of value 3 (bits 1, 1), then a reset write.
        cart.prg_write(0xE000, 1);
        cart.prg_write(0xE000, 1);
        cart.prg_write(0x8000, 0x80);
        // A fresh five-write latch must see a cleared shift register: bank 2,
        // not 3 | 2.
        write_shift(&mut cart, 0xE000, 2);
        assert_eq!(cart.prg_read(0x8000), 2);
        assert_eq!(cart.prg_read(0xC000), 3); // mode 3 lock: last bank fixed
        // The reset write ORs $0C into Control; arrangement stays 0.
        assert_eq!(cart.mirroring(), Mirroring::OneScreenA);
        // CHR mode (bit 4) is untouched: still 8 KB.
        assert_eq!(cart.chr_read(0x0000, false), 0);
    }

    #[test]
    fn mmc1_bit7_write_keeps_chr_mode() {
        let mut cart = marked_mmc1_cart(4, 2);
        write_shift(&mut cart, 0x8000, 0x10); // 4 KB CHR mode
        cart.prg_write(0x8000, 0x80);
        write_shift(&mut cart, 0xA000, 2);
        write_shift(&mut cart, 0xC000, 3);
        assert_eq!(cart.chr_read(0x0000, false), 2);
        assert_eq!(cart.chr_read(0x1000, false), 3);
    }

    #[test]
    fn mmc1_prg_modes() {
        let mut cart = marked_mmc1_cart(8, 1);
        // Mode 3 (default): $8000 switchable, $C000 fixed last.
        write_shift(&mut cart, 0xE000, 2);
        assert_eq!(cart.prg_read(0x8000), 2);
        assert_eq!(cart.prg_read(0xC000), 7);
        // Mode 2: $8000 fixed first, $C000 switchable.
        write_shift(&mut cart, 0x8000, 0x08);
        write_shift(&mut cart, 0xE000, 1);
        assert_eq!(cart.prg_read(0x8000), 0);
        assert_eq!(cart.prg_read(0xC000), 1);
        // Mode 0: 32 KB switch, low bank bit ignored (5 selects pair 4-5).
        write_shift(&mut cart, 0x8000, 0x00);
        write_shift(&mut cart, 0xE000, 5);
        assert_eq!(cart.prg_read(0x8000), 4);
        assert_eq!(cart.prg_read(0xC000), 5);
        // Mode 1 behaves like mode 0.
        write_shift(&mut cart, 0x8000, 0x04);
        write_shift(&mut cart, 0xE000, 4);
        assert_eq!(cart.prg_read(0x8000), 4);
        assert_eq!(cart.prg_read(0xC000), 5);
    }

    #[test]
    fn mmc1_banks_wrap_by_address_lines() {
        let mut cart = marked_mmc1_cart(4, 2);
        // Mode 3: 0x1F & 3 = 3.
        write_shift(&mut cart, 0xE000, 0x1F);
        assert_eq!(cart.prg_read(0x8000), 3);
        // Mode 0: (0x1F & $0E) & 3 = 2 → pair 2-3.
        write_shift(&mut cart, 0x8000, 0x00);
        write_shift(&mut cart, 0xE000, 0x1F);
        assert_eq!(cart.prg_read(0x8000), 2);
        assert_eq!(cart.prg_read(0xC000), 3);
        // 8 KB CHR: chr0 = 0x1F → unit (0x1F >> 1) & 1 = 1 → pages 2-3.
        write_shift(&mut cart, 0xA000, 0x1F);
        assert_eq!(cart.chr_read(0x0000, false), 2);
        // 4 KB CHR: chr0 = 0x1F → page 0x1F & 3 = 3.
        write_shift(&mut cart, 0x8000, 0x10);
        write_shift(&mut cart, 0xA000, 0x1F);
        assert_eq!(cart.chr_read(0x0000, false), 3);
    }

    #[test]
    fn mmc1_chr_4k_mode_uses_both_registers() {
        let mut cart = marked_mmc1_cart(4, 2);
        write_shift(&mut cart, 0x8000, 0x10); // 4 KB CHR mode
        write_shift(&mut cart, 0xA000, 2);
        write_shift(&mut cart, 0xC000, 3);
        assert_eq!(cart.chr_read(0x0000, false), 2);
        assert_eq!(cart.chr_read(0x0FFF, false), 2);
        assert_eq!(cart.chr_read(0x1000, false), 3);
        assert_eq!(cart.chr_read(0x1FFF, false), 3);
        // Back in 8 KB mode chr1 is ignored; chr0 = 2 selects unit 1.
        write_shift(&mut cart, 0x8000, 0x00);
        assert_eq!(cart.chr_read(0x0000, false), 2);
        assert_eq!(cart.chr_read(0x1000, false), 3);
    }

    #[test]
    fn mmc1_chr_ram_uses_bank_selection_on_read_and_write() {
        let mut cart = marked_mmc1_cart(4, 0); // CHR-RAM: 8 KB buffer.
        assert!(cart.chr_ram);
        // Default control $0C: 8 KB mode, chr0 = 0.
        cart.chr_write(0x0000, 0xAA);
        assert_eq!(cart.chr_read(0x0000, false), 0xAA);
        assert_eq!(cart.chr_read(0x1000, false), 0x00);
        // 4 KB mode, chr0 = 1, chr1 = 0: $0000 maps to physical bank 1
        // and $1000 to physical bank 0.
        write_shift(&mut cart, 0x8000, 0x10);
        write_shift(&mut cart, 0xA000, 1);
        write_shift(&mut cart, 0xC000, 0);
        assert_eq!(cart.chr_read(0x0000, false), 0x00);
        assert_eq!(cart.chr_read(0x1000, false), 0xAA);
        // Writes follow the same mapping; the two banks do not alias.
        cart.chr_write(0x0000, 0xBB);
        assert_eq!(cart.chr_read(0x0000, false), 0xBB);
        assert_eq!(cart.chr_read(0x1000, false), 0xAA);
        // Back in 8 KB mode chr0 = 0 exposes both halves again.
        write_shift(&mut cart, 0x8000, 0x00);
        assert_eq!(cart.chr_read(0x0000, false), 0xAA);
        assert_eq!(cart.chr_read(0x1000, false), 0xBB);
    }

    #[test]
    fn mmc1_32k_prg_is_flat() {
        let mut cart = marked_mmc1_cart(2, 1);
        // SEROM wires PRG A14 to the edge connector: bank writes do nothing.
        write_shift(&mut cart, 0x8000, 0x08); // mode 2
        write_shift(&mut cart, 0xE000, 1);
        assert_eq!(cart.prg_read(0x8000), 0);
        assert_eq!(cart.prg_read(0xC000), 1);
        write_shift(&mut cart, 0x8000, 0x00); // mode 0
        assert_eq!(cart.prg_read(0x8000), 0);
        assert_eq!(cart.prg_read(0xC000), 1);
    }

    #[test]
    fn mmc1_nametable_arrangement_maps_to_mirroring() {
        let mut cart = marked_mmc1_cart(4, 1);
        for (value, expected) in [
            (0u8, Mirroring::OneScreenA),
            (1, Mirroring::OneScreenB),
            (2, Mirroring::Vertical),
            (3, Mirroring::Horizontal),
        ] {
            write_shift(&mut cart, 0x8000, value);
            assert_eq!(cart.mirroring(), expected, "arrangement {value}");
        }
    }

    #[test]
    fn prg_ram_below_window_wraps_instead_of_underflowing() {
        let mut cart = Cartridge::empty();
        cart.prg_ram_write(0x0000, 0x42); // wraps to the same cell as $6000
        assert_eq!(cart.prg_ram_read(0x6000), 0x42);
        assert_eq!(cart.prg_ram_read(0x0000), 0x42);
    }

    #[test]
    fn mmc1_keeps_prg_ram_window() {
        let mut cart = marked_mmc1_cart(4, 1);
        cart.prg_ram_write(0x6000, 0x42);
        cart.prg_ram_write(0x7FFF, 0x99);
        assert_eq!(cart.prg_ram_read(0x6000), 0x42);
        assert_eq!(cart.prg_ram_read(0x7FFF), 0x99);
        cart.prg_write(0x8000, 0xFF);
        assert_eq!(cart.prg_ram_read(0x6000), 0x42);
    }

    // --- MMC3 (mapper 4) ---

    /// MMC3 cart where each 8 KiB PRG bank starts with byte `bank` and
    /// each 1 KiB CHR page starts with byte `page`, so bank selection
    /// is directly observable. `prg_pages` is in 16 KiB pages,
    /// `chr_pages` in 8 KiB pages.
    fn marked_mmc3_cart(prg_pages: u8, chr_pages: u8) -> Cartridge {
        let mut data = rom(0x40, prg_pages, chr_pages);
        for bank in 0..prg_pages as usize * 2 {
            let byte = u8::try_from(bank).expect("PRG bank fits in u8");
            data[16 + bank * 0x2000..16 + (bank + 1) * 0x2000].fill(byte);
        }
        let chr_start = 16 + prg_pages as usize * 0x4000;
        for page in 0..chr_pages as usize * 8 {
            let byte = u8::try_from(page).expect("CHR page fits in u8");
            data[chr_start + page * 0x400..chr_start + (page + 1) * 0x400].fill(byte);
        }
        Cartridge::from_ines(&data).unwrap()
    }

    /// Selects MMC3 register `reg` ($8000) and writes `value` to it ($8001).
    fn set_mmc3_bank(cart: &mut Cartridge, reg: u8, value: u8) {
        cart.prg_write(0x8000, reg);
        cart.prg_write(0x8001, value);
    }

    #[test]
    fn mmc3_header_shapes() {
        // Target ROM shape: 8 PRG + 16 CHR pages.
        assert!(Cartridge::from_ines(&rom(0x40, 8, 16)).is_ok());
        assert!(Cartridge::from_ines(&rom(0x40, 1, 0)).is_ok()); // CHR-RAM
        assert!(Cartridge::from_ines(&rom(0x40, 32, 32)).is_ok());
        assert!(Cartridge::from_ines(&rom(0x40, 33, 0)).is_err());
        assert!(Cartridge::from_ines(&rom(0x40, 1, 33)).is_err());
    }

    #[test]
    fn mmc3_power_on_state() {
        let cart = marked_mmc3_cart(8, 1); // 16 PRG banks, 8 CHR pages
        assert_eq!(cart.mirroring(), Mirroring::Horizontal);
        assert_eq!(cart.prg_read(0x8000), 0); // R6 = 0
        assert_eq!(cart.prg_read(0xA000), 0); // R7 = 0
        assert_eq!(cart.prg_read(0xC000), 14); // fixed second-last
        assert_eq!(cart.prg_read(0xE000), 15); // fixed last
        assert_eq!(cart.chr_read(0x0000, false), 0);
        assert_eq!(cart.chr_read(0x1000, false), 0);
    }

    #[test]
    fn mmc3_power_on_mirroring_ignores_header() {
        // Header vertical bit is not consulted for mapper 4.
        let cart = Cartridge::from_ines(&rom(0x41, 1, 0)).unwrap();
        assert_eq!(cart.mirroring(), Mirroring::Horizontal);
    }

    #[test]
    fn mmc3_prg_banks_and_bit6_swap() {
        let mut cart = marked_mmc3_cart(8, 1);
        set_mmc3_bank(&mut cart, 6, 2);
        set_mmc3_bank(&mut cart, 7, 3);
        assert_eq!(cart.prg_read(0x8000), 2);
        assert_eq!(cart.prg_read(0xA000), 3);
        assert_eq!(cart.prg_read(0xC000), 14);
        assert_eq!(cart.prg_read(0xE000), 15);
        // Bit 6 swaps the $8000/$C000 windows: $8000 becomes the fixed
        // second-last bank, $C000 becomes R6.
        cart.prg_write(0x8000, 0x40);
        assert_eq!(cart.prg_read(0x8000), 14);
        assert_eq!(cart.prg_read(0xC000), 2);
        assert_eq!(cart.prg_read(0xA000), 3);
        assert_eq!(cart.prg_read(0xE000), 15);
    }

    #[test]
    fn mmc3_chr_banks_and_bit7_inversion() {
        let mut cart = marked_mmc3_cart(1, 4); // 32 CHR pages
        set_mmc3_bank(&mut cart, 0, 2);
        set_mmc3_bank(&mut cart, 1, 4);
        set_mmc3_bank(&mut cart, 2, 5);
        set_mmc3_bank(&mut cart, 3, 6);
        set_mmc3_bank(&mut cart, 4, 7);
        set_mmc3_bank(&mut cart, 5, 8);
        assert_eq!(cart.chr_read(0x0000, false), 2); // R0 (2 KiB)
        assert_eq!(cart.chr_read(0x0800, false), 4); // R1 (2 KiB)
        assert_eq!(cart.chr_read(0x1000, false), 5); // R2 (1 KiB)
        assert_eq!(cart.chr_read(0x1400, false), 6); // R3
        assert_eq!(cart.chr_read(0x1800, false), 7); // R4
        assert_eq!(cart.chr_read(0x1C00, false), 8); // R5
        // Bit 7 swaps the 2 KiB and 1 KiB groups.
        cart.prg_write(0x8000, 0x80);
        assert_eq!(cart.chr_read(0x0000, false), 5); // R2
        assert_eq!(cart.chr_read(0x0400, false), 6); // R3
        assert_eq!(cart.chr_read(0x0800, false), 7); // R4
        assert_eq!(cart.chr_read(0x0C00, false), 8); // R5
        assert_eq!(cart.chr_read(0x1000, false), 2); // R0
        assert_eq!(cart.chr_read(0x1800, false), 4); // R1
    }

    #[test]
    fn mmc3_bank_masks_ignored_bits() {
        let mut cart = marked_mmc3_cart(8, 1); // 16 PRG banks, 8 CHR pages
        // R6/R7 are 6-bit: top bits are dropped.
        set_mmc3_bank(&mut cart, 6, 0xC2);
        assert_eq!(cart.prg_read(0x8000), 2);
        // R0/R1 use even banks only: the low bit is dropped.
        set_mmc3_bank(&mut cart, 0, 3);
        set_mmc3_bank(&mut cart, 1, 5);
        assert_eq!(cart.chr_read(0x0000, false), 2);
        assert_eq!(cart.chr_read(0x0800, false), 4);
        // R2-R5 keep all 8 bits, wrapping modulo the CHR size.
        set_mmc3_bank(&mut cart, 2, 0x09);
        assert_eq!(cart.chr_read(0x1000, false), 1); // 9 % 8
    }

    #[test]
    fn mmc3_chr_ram_uses_bank_selection_on_read_and_write() {
        let mut cart = marked_mmc3_cart(1, 0); // CHR-RAM: 8 KiB buffer
        assert!(cart.chr_ram);
        cart.chr_write(0x0000, 0xAA);
        assert_eq!(cart.chr_read(0x0000, false), 0xAA);
        // R0 = 2 maps $0000-$0FFF onto a different 2 KiB bank.
        set_mmc3_bank(&mut cart, 0, 2);
        assert_eq!(cart.chr_read(0x0000, false), 0);
        set_mmc3_bank(&mut cart, 0, 0);
        assert_eq!(cart.chr_read(0x0000, false), 0xAA);
    }

    #[test]
    fn mmc3_mirroring_toggle() {
        let mut cart = marked_mmc3_cart(1, 0);
        cart.prg_write(0xA000, 1);
        assert_eq!(cart.mirroring(), Mirroring::Vertical);
        cart.prg_write(0xA000, 0);
        assert_eq!(cart.mirroring(), Mirroring::Horizontal);
        // Only bit 0 counts.
        cart.prg_write(0xA000, 0xFE);
        assert_eq!(cart.mirroring(), Mirroring::Horizontal);
    }

    #[test]
    fn mmc3_scanline_irq_reloads_then_fires() {
        let mut cart = marked_mmc3_cart(1, 0);
        cart.prg_write(0xC000, 2); // latch
        cart.prg_write(0xE001, 0); // enable
        // First tick reloads the counter from the latch; no IRQ yet.
        cart.mmc3_scanline();
        assert!(!cart.mmc3_irq_asserted());
        cart.mmc3_scanline(); // 2 -> 1
        assert!(!cart.mmc3_irq_asserted());
        cart.mmc3_scanline(); // 1 -> 0: fires
        assert!(cart.mmc3_irq_asserted());
        // $E000 acknowledges and disables.
        cart.prg_write(0xE000, 0);
        assert!(!cart.mmc3_irq_asserted());
    }

    #[test]
    fn mmc3_scanline_irq_latch_zero_fires_every_tick() {
        let mut cart = marked_mmc3_cart(1, 0);
        cart.prg_write(0xE001, 0);
        for _ in 0..3 {
            cart.mmc3_scanline();
            assert!(cart.mmc3_irq_asserted());
            cart.prg_write(0xE000, 0); // acknowledge + disable
            assert!(!cart.mmc3_irq_asserted());
            cart.prg_write(0xE001, 0); // re-enable for the next tick
        }
    }

    #[test]
    fn mmc3_scanline_irq_c001_reloads_instead_of_decrementing() {
        let mut cart = marked_mmc3_cart(1, 0);
        cart.prg_write(0xC000, 3);
        cart.prg_write(0xE001, 0);
        cart.mmc3_scanline(); // reload: counter = 3
        cart.mmc3_scanline(); // 3 -> 2
        cart.prg_write(0xC001, 0); // counter cleared, reload pending
        cart.mmc3_scanline(); // reloads to 3, not 2 -> 1
        assert!(!cart.mmc3_irq_asserted());
        cart.mmc3_scanline(); // 3 -> 2
        cart.mmc3_scanline(); // 2 -> 1
        assert!(!cart.mmc3_irq_asserted());
        cart.mmc3_scanline(); // 1 -> 0: fires
        assert!(cart.mmc3_irq_asserted());
    }

    #[test]
    fn mmc3_enable_does_not_synthesise_irq_from_stale_counter() {
        let mut cart = marked_mmc3_cart(1, 0);
        // Latch 0, IRQs disabled: the tick reloads to 0 but must not pend.
        cart.mmc3_scanline();
        assert!(!cart.mmc3_irq_asserted());
        // Enabling alone must not assert; the next tick does.
        cart.prg_write(0xE001, 0);
        assert!(!cart.mmc3_irq_asserted());
        cart.mmc3_scanline();
        assert!(cart.mmc3_irq_asserted());
    }

    fn feed_a12(cart: &mut Cartridge, high: bool, dots: u32) {
        for _ in 0..dots {
            cart.mmc3_a12_sample(high);
        }
    }

    #[test]
    fn mmc3_a12_sample_requires_a_long_enough_low_run() {
        let mut cart = marked_mmc3_cart(1, 0);
        cart.prg_write(0xC000, 1); // latch
        cart.prg_write(0xE001, 0); // enable
        // A 6-dot low run (sprite-slot garbage fetches) must not clock:
        // the counter stays 0 but a latch of 1 reloads only on a clock.
        feed_a12(&mut cart, false, 6);
        feed_a12(&mut cart, true, 2);
        assert!(!cart.mmc3_irq_asserted());
        // A 7-dot low run clocks: counter reloads to 1 (no IRQ yet).
        feed_a12(&mut cart, false, 7);
        feed_a12(&mut cart, true, 2);
        assert!(!cart.mmc3_irq_asserted());
        // Next qualified clock decrements 1 -> 0 and fires.
        feed_a12(&mut cart, false, 7);
        feed_a12(&mut cart, true, 2);
        assert!(cart.mmc3_irq_asserted());
    }

    #[test]
    fn mmc3_a12_sample_ignores_rising_edge_without_low_run() {
        let mut cart = marked_mmc3_cart(1, 0);
        cart.prg_write(0xC000, 0);
        cart.prg_write(0xE001, 0);
        // High from power-on (no preceding low run) must not clock,
        // even with a latch of 0 that would fire on any clock.
        feed_a12(&mut cart, true, 4);
        assert!(!cart.mmc3_irq_asserted());
        feed_a12(&mut cart, false, 7);
        feed_a12(&mut cart, true, 1);
        assert!(cart.mmc3_irq_asserted());
    }

    // --- MMC5 (mapper 5) ---

    /// MMC5 cart where each 8 KiB PRG bank starts with byte `bank` and each
    /// 1 KiB CHR page starts with byte `page`, so bank selection is directly
    /// observable. `prg_pages` is in 16 KiB pages, `chr_pages` in 8 KiB pages.
    fn marked_mmc5_cart(prg_pages: u8, chr_pages: u8) -> Cartridge {
        let mut data = rom(0x50, prg_pages, chr_pages);
        for page in 0..prg_pages as usize * 2 {
            let byte = u8::try_from(page).expect("PRG bank fits in u8");
            data[16 + page * 0x2000..16 + (page + 1) * 0x2000].fill(byte);
        }
        let chr_start = 16 + prg_pages as usize * 0x4000;
        for page in 0..chr_pages as usize * 8 {
            let byte = u8::try_from(page).expect("CHR page fits in u8");
            data[chr_start + page * 0x400..chr_start + (page + 1) * 0x400].fill(byte);
        }
        Cartridge::from_ines(&data).unwrap()
    }

    fn unlock_ram(cart: &mut Cartridge) {
        cart.mmc5_write(0x5102, 2);
        cart.mmc5_write(0x5103, 1);
    }

    #[test]
    fn mmc5_header_shapes() {
        for prg_pages in [1, 3, 8, 64] {
            assert!(Cartridge::from_ines(&rom(0x50, prg_pages, 0)).is_ok());
        }
        assert!(Cartridge::from_ines(&rom(0x50, 65, 0)).is_err());
        assert!(Cartridge::from_ines(&rom(0x50, 1, 128)).is_ok());
        assert!(Cartridge::from_ines(&rom(0x50, 1, 129)).is_err());
        // Mapper 5 via NES 2.0 high bits (byte 8 low nibble) still works.
        let mut data = rom(0x50, 2, 1);
        data[7] = 0x08;
        assert!(Cartridge::from_ines(&data).is_ok());
    }

    #[test]
    fn mmc5_power_on_state() {
        let cart = marked_mmc5_cart(8, 1);
        // PRG mode 3, $5117 = $FF: $E000-$FFFF is the last 8 KiB bank.
        assert_eq!(cart.cpu_read(0x8000), 0);
        assert_eq!(cart.cpu_read(0xE000), 15);
        // $5113 = 0: $6000-$7FFF is the first 8 KiB of PRG RAM.
        assert_eq!(cart.cpu_read(0x6000), 0);
    }

    #[test]
    fn mmc5_prg_ram_protect_and_5113_banking() {
        let mut cart = marked_mmc5_cart(2, 0);
        // Power-on protect values (1, 2) lock RAM.
        cart.cpu_write(0x6000, 0x42);
        assert_eq!(cart.cpu_read(0x6000), 0);
        unlock_ram(&mut cart);
        cart.cpu_write(0x6000, 0x42);
        assert_eq!(cart.cpu_read(0x6000), 0x42);
        // $5113 selects the 8 KiB RAM bank at $6000-$7FFF.
        cart.mmc5_write(0x5113, 1);
        assert_eq!(cart.cpu_read(0x6000), 0);
        cart.cpu_write(0x6000, 0x99);
        cart.mmc5_write(0x5113, 0);
        assert_eq!(cart.cpu_read(0x6000), 0x42);
        assert_eq!(cart.cpu_read(0x7FFF), 0);
    }

    #[test]
    fn mmc5_prg_modes() {
        let mut cart = marked_mmc5_cart(8, 1); // 16 banks of 8 KiB
        // Mode 3 (power-on): $5114/$5115/$5116/$5117 each map one 8 KiB window.
        cart.mmc5_write(0x5114, 0x80 | 2); // ROM
        cart.mmc5_write(0x5115, 0x80 | 3);
        cart.mmc5_write(0x5116, 0x80 | 4);
        assert_eq!(cart.cpu_read(0x8000), 2);
        assert_eq!(cart.cpu_read(0xA000), 3);
        assert_eq!(cart.cpu_read(0xC000), 4);
        assert_eq!(cart.cpu_read(0xE000), 15);
        // Mode 1: $5115 is a 16 KiB window at $8000-$BFFF (bit 0 from CPU A13),
        // $5117 a 16 KiB ROM window at $C000-$FFFF.
        cart.mmc5_write(0x5100, 1);
        cart.mmc5_write(0x5115, 0x80 | 4);
        assert_eq!(cart.cpu_read(0x8000), 4);
        assert_eq!(cart.cpu_read(0xA000), 5);
        cart.mmc5_write(0x5117, 0x80 | 6);
        assert_eq!(cart.cpu_read(0xC000), 6);
        assert_eq!(cart.cpu_read(0xE000), 7);
        // Mode 2: 16 KiB $5115, 8 KiB $5116, 8 KiB $5117.
        cart.mmc5_write(0x5100, 2);
        cart.mmc5_write(0x5116, 0x80 | 9);
        assert_eq!(cart.cpu_read(0xC000), 9);
        assert_eq!(cart.cpu_read(0xE000), 6); // $5117 still 6, now an 8 KiB window
        // Mode 0: one 32 KiB $5117 window; bits 0-1 come from CPU A14/A13.
        cart.mmc5_write(0x5100, 0);
        cart.mmc5_write(0x5117, 0x80 | 4);
        assert_eq!(cart.cpu_read(0x8000), 4);
        assert_eq!(cart.cpu_read(0xA000), 5);
        assert_eq!(cart.cpu_read(0xC000), 6);
        assert_eq!(cart.cpu_read(0xE000), 7);
    }

    #[test]
    fn mmc5_prg_ram_rom_bit() {
        let mut cart = marked_mmc5_cart(2, 1);
        unlock_ram(&mut cart);
        // $5114 with bit 7 clear maps RAM over $8000-$9FFF (bank 0).
        cart.mmc5_write(0x5114, 0);
        cart.cpu_write(0x8000, 0x77);
        assert_eq!(cart.cpu_read(0x8000), 0x77);
        // Bit 7 set maps the ROM bank instead.
        cart.mmc5_write(0x5114, 0x80);
        assert_eq!(cart.cpu_read(0x8000), 0);
        cart.mmc5_write(0x5114, 0x80 | 1);
        assert_eq!(cart.cpu_read(0x8000), 1);
    }

    #[test]
    fn mmc5_chr_modes() {
        let mut cart = marked_mmc5_cart(1, 4); // 32 pages of 1 KiB
        // Mode 3 (1 KiB): $5120-$5127 each map one page.
        cart.mmc5_write(0x5101, 3);
        cart.mmc5_write(0x5120, 5);
        cart.mmc5_write(0x5121, 6);
        assert_eq!(cart.chr_read(0x0000, false), 5);
        assert_eq!(cart.chr_read(0x0400, false), 6);
        // Mode 2 (2 KiB): $5121/$5123/$5125/$5127 map 2 KiB units.
        cart.mmc5_write(0x5101, 2);
        cart.mmc5_write(0x5121, 3); // 2 KiB unit 3 -> pages 6-7
        assert_eq!(cart.chr_read(0x0000, false), 6);
        assert_eq!(cart.chr_read(0x0400, false), 7); // second 1 KiB of the unit
        assert_eq!(cart.chr_read(0x0800, false), 0); // $5123 still 0
        // Mode 1 (4 KiB): $5123/$5127 map 4 KiB units.
        cart.mmc5_write(0x5101, 1);
        cart.mmc5_write(0x5123, 2); // unit 2 -> pages 8-11
        assert_eq!(cart.chr_read(0x0000, false), 8);
        assert_eq!(cart.chr_read(0x0FFF, false), 11); // last 1 KiB of the unit
        // Mode 0 (8 KiB): $5127 maps the whole window.
        cart.mmc5_write(0x5101, 0);
        cart.mmc5_write(0x5127, 1); // unit 1 -> pages 8-15
        assert_eq!(cart.chr_read(0x0000, false), 8);
        assert_eq!(cart.chr_read(0x1FFF, false), 15);
    }

    #[test]
    fn mmc5_chr_high_bits_extend_banks() {
        // 128 CHR pages = 1024 pages of 1 KiB; $5130 bit 0 selects banks
        // 256-511 in 1 KiB mode.
        let mut data = rom(0x50, 1, 128);
        let chr_start = 16 + 0x4000;
        data[chr_start + 255 * 0x400] = 0x11;
        data[chr_start + 511 * 0x400] = 0x22;
        let mut cart = Cartridge::from_ines(&data).unwrap();
        cart.mmc5_write(0x5101, 3);
        cart.mmc5_write(0x5120, 0xFF);
        assert_eq!(cart.chr_read(0x0000, false), 0x11);
        cart.mmc5_write(0x5130, 1);
        cart.mmc5_write(0x5120, 0xFF);
        assert_eq!(cart.chr_read(0x0000, false), 0x22);
    }

    #[test]
    fn mmc5_8x16_sprites_use_independent_chr_banks() {
        let mut cart = marked_mmc5_cart(1, 4);
        cart.mmc5_write(0x5101, 3);
        cart.mmc5_write(0x5120, 1); // sprite page for $0000
        cart.mmc5_write(0x5128, 2); // background page for $0000
        // 8x8 sprites (power-on): both fetch kinds use the normal banks.
        assert_eq!(cart.chr_read(0x0000, true), 1);
        assert_eq!(cart.chr_read(0x0000, false), 1);
        // 8x16 + PPUMASK E bits: sprites use $5120-$5127, background $5128-$512B.
        cart.mmc5_ppu_write(0x2000, 0x20);
        cart.mmc5_ppu_write(0x2001, 0x18);
        assert_eq!(cart.chr_read(0x0000, true), 1);
        assert_eq!(cart.chr_read(0x0000, false), 2);
        cart.mmc5_write(0x5129, 3);
        assert_eq!(cart.chr_read(0x0400, false), 3);
        // Clearing an E bit disables the substitution.
        cart.mmc5_ppu_write(0x2001, 0x00);
        assert_eq!(cart.chr_read(0x0000, false), 1);
        // A mirror of $2001 must not notify the cartridge.
        cart.mmc5_ppu_write(0x2001, 0x18);
        cart.mmc5_ppu_write(0x2009, 0x00);
        assert_eq!(cart.chr_read(0x0000, false), 2);
    }

    #[test]
    fn mmc5_8x16_sprites_honour_the_chr_mode_window() {
        // Regression: sprite fetches hardcoded a 1 KiB window, so in 2 KiB
        // mode every sprite unit rendered its second half twice and never
        // showed the first half (garbled Street Fighter II demo fighters).
        let mut cart = marked_mmc5_cart(1, 4); // 32 pages of 1 KiB
        cart.mmc5_ppu_write(0x2000, 0x20); // 8x16 sprites
        cart.mmc5_ppu_write(0x2001, 0x18); // substitutions on
        // 2 KiB mode: $5121 maps $0000-$07FF to unit 3 (pages 6-7).
        cart.mmc5_write(0x5101, 2);
        cart.mmc5_write(0x5121, 3);
        assert_eq!(cart.chr_read(0x0000, true), 6);
        assert_eq!(cart.chr_read(0x0400, true), 7);
        assert_eq!(cart.chr_read(0x0800, true), 0); // $5123 still 0
        // 4 KiB mode: $5123 maps $0000-$0FFF to unit 2 (pages 8-11).
        cart.mmc5_write(0x5101, 1);
        cart.mmc5_write(0x5123, 2);
        assert_eq!(cart.chr_read(0x0000, true), 8);
        assert_eq!(cart.chr_read(0x0C00, true), 11);
    }

    #[test]
    fn mmc5_8x16_background_uses_the_full_window() {
        // CHR bytes encode their 16-byte tile index, so pattern addresses
        // differing in bits 8-9 must not alias: $5129 in 2 KiB mode maps
        // $1000-$17FF to one 2 KiB unit, and the offset within it is
        // `addr & 0x7FF` (the old `& 0xCFF` mask dropped bits 8-9).
        let mut data = rom(0x50, 1, 4);
        let chr_start = 16 + 0x4000;
        for offset in 0..data.len() - chr_start {
            data[chr_start + offset] = u8::try_from((offset >> 4) & 0xFF).expect("tile fits");
        }
        let mut cart = Cartridge::from_ines(&data).unwrap();
        cart.mmc5_write(0x5101, 2);
        cart.mmc5_write(0x5129, 0x0E); // 2 KiB unit 14 -> physical $7000
        cart.mmc5_ppu_write(0x2000, 0x20); // 8x16 sprites
        cart.mmc5_ppu_write(0x2001, 0x18); // rendering on: background uses $5128-$512B
        assert_eq!(cart.chr_read(0x1000, false), 0);
        assert_eq!(cart.chr_read(0x1100, false), 16);
        assert_eq!(cart.chr_read(0x1400, false), 64);
        assert_eq!(cart.chr_read(0x1500, false), 80);
        assert_eq!(cart.chr_read(0x17F0, false), 127);
    }

    #[test]
    fn mmc5_nametables() {
        let mut cart = marked_mmc5_cart(1, 0);
        let mut ciram = [0u8; 0x1000];
        ciram[0x10] = 0xA1;
        ciram[0x410] = 0xA2;
        // $5105 = $00: all four nametables are CIRAM page 0.
        cart.mmc5_write(0x5105, 0x00);
        assert_eq!(cart.nametable(0x2010, &ciram), Some(0xA1));
        assert_eq!(cart.nametable(0x2C10, &ciram), Some(0xA1));
        // $5105 = $55: all CIRAM page 1.
        cart.mmc5_write(0x5105, 0x55);
        assert_eq!(cart.nametable(0x2010, &ciram), Some(0xA2));
        cart.write_nametable(0x2010, 0x5C, &mut ciram);
        assert_eq!(ciram[0x410], 0x5C);
        // Fill mode: tile below $23C0, replicated attribute byte above it.
        cart.mmc5_write(0x5105, 0xFF);
        cart.mmc5_write(0x5106, 0x42);
        cart.mmc5_write(0x5107, 2);
        assert_eq!(cart.nametable(0x2000, &ciram), Some(0x42));
        assert_eq!(cart.nametable(0x23C0, &ciram), Some(0xAA));
        // ExRAM as nametable, PPU R/W in mode %00.
        cart.mmc5_write(0x5104, 0);
        cart.mmc5_write(0x5105, 0xAA);
        cart.write_nametable(0x2C00, 0x99, &mut ciram);
        assert_eq!(cart.nametable(0x2C00, &ciram), Some(0x99));
        // In mode %10 the PPU reads zeros and writes are ignored.
        cart.mmc5_write(0x5104, 2);
        assert_eq!(cart.nametable(0x2C00, &ciram), Some(0));
        cart.write_nametable(0x2C00, 0x55, &mut ciram);
        cart.mmc5_write(0x5104, 0);
        assert_eq!(cart.nametable(0x2C00, &ciram), Some(0x99));
    }

    #[test]
    fn mmc5_exram_cpu_access_modes() {
        let mut cart = marked_mmc5_cart(1, 0);
        // Power-on %11: read-only.
        cart.mmc5_write(0x5C00, 0x42);
        assert_eq!(cart.mmc5_read(0x5C00), 0);
        // %10: CPU read/write.
        cart.mmc5_write(0x5104, 2);
        cart.mmc5_write(0x5C00, 0x42);
        assert_eq!(cart.mmc5_read(0x5C00), 0x42);
        // %11 again: still readable, not writable.
        cart.mmc5_write(0x5104, 3);
        assert_eq!(cart.mmc5_read(0x5C00), 0x42);
        cart.mmc5_write(0x5C00, 0x99);
        assert_eq!(cart.mmc5_read(0x5C00), 0x42);
        // %00: CPU reads return 0.
        cart.mmc5_write(0x5104, 0);
        assert_eq!(cart.mmc5_read(0x5C00), 0);
        // Audio and unmapped $5xxx addresses read 0.
        assert_eq!(cart.mmc5_read(0x5010), 0);
        assert_eq!(cart.mmc5_read(0x5016), 0);
    }

    #[test]
    fn mmc5_multiplier() {
        let mut cart = marked_mmc5_cart(1, 0);
        cart.mmc5_write(0x5205, 6);
        cart.mmc5_write(0x5206, 7);
        assert_eq!(cart.mmc5_read(0x5205), 42);
        assert_eq!(cart.mmc5_read(0x5206), 0);
        cart.mmc5_write(0x5205, 0xFF);
        cart.mmc5_write(0x5206, 0xFF);
        assert_eq!(cart.mmc5_read(0x5205), 0x01);
        assert_eq!(cart.mmc5_read(0x5206), 0xFE);
    }

    #[test]
    fn mmc5_scanline_irq_counter_and_ack() {
        let mut cart = marked_mmc5_cart(1, 0);
        cart.mmc5_write(0x5203, 2);
        // First detection sets in-frame, counter 0; second increments to 1.
        cart.mmc5_scanline();
        assert!(!cart.mmc5_irq_asserted());
        assert_eq!(cart.mmc5_read(0x5204), 0x40); // in-frame only
        // Third detection reaches the compare value.
        cart.mmc5_scanline();
        cart.mmc5_scanline();
        // Pending but disabled: no IRQ until $5204 bit 7 is enabled.
        assert!(!cart.mmc5_irq_asserted());
        cart.mmc5_write(0x5204, 0x80);
        assert!(cart.mmc5_irq_asserted());
        // Reading $5204 acknowledges (clears pending) but not the counter.
        assert_eq!(cart.mmc5_read(0x5204), 0xC0);
        assert!(!cart.mmc5_irq_asserted());
        // Vector-fetch reset clears pending and in-frame.
        cart.mmc5_scanline();
        cart.mmc5_reset_scanline();
        assert_eq!(cart.mmc5_read(0x5204), 0);
    }
}
