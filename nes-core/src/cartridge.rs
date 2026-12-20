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

#[derive(Clone, Copy, Debug)]
enum Mapper {
    Nrom,
    Mmc1(Mmc1),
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
    /// Header mirroring flag; only meaningful for NROM (MMC1 mirrors via Control).
    mirroring: Mirroring,
    prg_ram: [u8; 0x2000],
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
            prg_ram: [0; 0x2000],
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
        // Submappers (byte 8 high nibble) do not distinguish mappers 0/1.
        let mapper = usize::from(flags6 >> 4)
            | usize::from(flags7 & 0xF0)
            | if nes2 {
                usize::from(data[8] & 0x0F) << 8
            } else {
                0
            };
        if mapper > 1 {
            return Err(CartridgeError(format!("unsupported mapper {mapper}")));
        }
        if prg_pages == 0 {
            return Err(CartridgeError("missing PRG ROM".into()));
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
        } else {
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
        }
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
        } else {
            Mapper::Mmc1(Mmc1 {
                shift: 0,
                shift_count: 0,
                control: 0x0C,
                chr0: 0,
                chr1: 0,
                prg_bank: 0,
            })
        };
        Ok(Self {
            prg,
            chr,
            chr_ram,
            mirroring,
            prg_ram: [0; 0x2000],
            mapper: mapper_state,
        })
    }

    /// # Panics
    /// Panics if the PRG bank count does not fit in `u8`. `from_ines` and
    /// `empty` only construct cartridges with 2..=16 PRG banks.
    #[must_use]
    pub fn prg_read(&self, addr: u16) -> u8 {
        match self.mapper {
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
        }
    }

    pub const fn prg_write(&mut self, addr: u16, value: u8) {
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

    #[must_use]
    pub fn chr_read(&self, addr: u16) -> u8 {
        match self.mapper {
            Mapper::Nrom => self.chr[(addr as usize & 0x1FFF) % self.chr.len()],
            Mapper::Mmc1(mmc1) => self.chr[Self::mmc1_chr_index(mmc1, self.chr.len(), addr)],
        }
    }

    pub fn chr_write(&mut self, addr: u16, value: u8) {
        if !self.chr_ram {
            return;
        }
        let index = match &self.mapper {
            Mapper::Mmc1(mmc1) => Self::mmc1_chr_index(*mmc1, self.chr.len(), addr),
            Mapper::Nrom => (addr as usize & 0x1FFF) % self.chr.len(),
        };
        self.chr[index] = value;
    }

    #[must_use]
    pub const fn mirroring(&self) -> Mirroring {
        match self.mapper {
            Mapper::Nrom => self.mirroring,
            Mapper::Mmc1(mmc1) => match mmc1.control & 3 {
                0 => Mirroring::OneScreenA,
                1 => Mirroring::OneScreenB,
                2 => Mirroring::Vertical,
                _ => Mirroring::Horizontal,
            },
        }
    }

    #[must_use]
    pub const fn prg_ram_read(&self, addr: u16) -> u8 {
        self.prg_ram[(addr.wrapping_sub(0x6000) as usize) & 0x1FFF]
    }

    pub const fn prg_ram_write(&mut self, addr: u16, value: u8) {
        let index = (addr.wrapping_sub(0x6000) as usize) & 0x1FFF;
        self.prg_ram[index] = value;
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
        assert_eq!(cart.chr_read(0), 0x99);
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
        assert_eq!(cart.chr_read(0), 0x99);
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
        assert_eq!(cart.chr_read(0), 0x99);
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
        assert_eq!(cart.chr_read(0x0000), 0);
        assert_eq!(cart.chr_read(0x1000), 1);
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
        assert_eq!(cart.chr_read(0x0000), 2);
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
        assert_eq!(cart.chr_read(0x0000), 0);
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
        assert_eq!(cart.chr_read(0x0000), 0);
    }

    #[test]
    fn mmc1_bit7_write_keeps_chr_mode() {
        let mut cart = marked_mmc1_cart(4, 2);
        write_shift(&mut cart, 0x8000, 0x10); // 4 KB CHR mode
        cart.prg_write(0x8000, 0x80);
        write_shift(&mut cart, 0xA000, 2);
        write_shift(&mut cart, 0xC000, 3);
        assert_eq!(cart.chr_read(0x0000), 2);
        assert_eq!(cart.chr_read(0x1000), 3);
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
        assert_eq!(cart.chr_read(0x0000), 2);
        // 4 KB CHR: chr0 = 0x1F → page 0x1F & 3 = 3.
        write_shift(&mut cart, 0x8000, 0x10);
        write_shift(&mut cart, 0xA000, 0x1F);
        assert_eq!(cart.chr_read(0x0000), 3);
    }

    #[test]
    fn mmc1_chr_4k_mode_uses_both_registers() {
        let mut cart = marked_mmc1_cart(4, 2);
        write_shift(&mut cart, 0x8000, 0x10); // 4 KB CHR mode
        write_shift(&mut cart, 0xA000, 2);
        write_shift(&mut cart, 0xC000, 3);
        assert_eq!(cart.chr_read(0x0000), 2);
        assert_eq!(cart.chr_read(0x0FFF), 2);
        assert_eq!(cart.chr_read(0x1000), 3);
        assert_eq!(cart.chr_read(0x1FFF), 3);
        // Back in 8 KB mode chr1 is ignored; chr0 = 2 selects unit 1.
        write_shift(&mut cart, 0x8000, 0x00);
        assert_eq!(cart.chr_read(0x0000), 2);
        assert_eq!(cart.chr_read(0x1000), 3);
    }

    #[test]
    fn mmc1_chr_ram_uses_bank_selection_on_read_and_write() {
        let mut cart = marked_mmc1_cart(4, 0); // CHR-RAM: 8 KB buffer.
        assert!(cart.chr_ram);
        // Default control $0C: 8 KB mode, chr0 = 0.
        cart.chr_write(0x0000, 0xAA);
        assert_eq!(cart.chr_read(0x0000), 0xAA);
        assert_eq!(cart.chr_read(0x1000), 0x00);
        // 4 KB mode, chr0 = 1, chr1 = 0: $0000 maps to physical bank 1
        // and $1000 to physical bank 0.
        write_shift(&mut cart, 0x8000, 0x10);
        write_shift(&mut cart, 0xA000, 1);
        write_shift(&mut cart, 0xC000, 0);
        assert_eq!(cart.chr_read(0x0000), 0x00);
        assert_eq!(cart.chr_read(0x1000), 0xAA);
        // Writes follow the same mapping; the two banks do not alias.
        cart.chr_write(0x0000, 0xBB);
        assert_eq!(cart.chr_read(0x0000), 0xBB);
        assert_eq!(cart.chr_read(0x1000), 0xAA);
        // Back in 8 KB mode chr0 = 0 exposes both halves again.
        write_shift(&mut cart, 0x8000, 0x00);
        assert_eq!(cart.chr_read(0x0000), 0xAA);
        assert_eq!(cart.chr_read(0x1000), 0xBB);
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
}
