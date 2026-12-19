use std::error::Error;
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mirroring {
    Horizontal,
    Vertical,
    FourScreen,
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
    mirroring: Mirroring,
    prg_ram: [u8; 0x2000],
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
        }
    }

    /// Parses an iNES image.
    ///
    /// # Errors
    /// Returns an error for an invalid header, unsupported mapper, or truncated ROM.
    pub fn from_ines(data: &[u8]) -> Result<Self, CartridgeError> {
        if data.len() < 16 || data[0..4] != [b'N', b'E', b'S', 0x1A] {
            return Err(CartridgeError("not an iNES ROM".into()));
        }
        let prg_pages = data[4] as usize;
        let chr_pages = data[5] as usize;
        let flags6 = data[6];
        let flags7 = data[7];
        let mapper = (flags6 >> 4) | (flags7 & 0xF0);
        if mapper != 0 {
            return Err(CartridgeError(format!("unsupported mapper {mapper}")));
        }
        if prg_pages == 0 {
            return Err(CartridgeError("missing PRG ROM".into()));
        }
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
        Ok(Self {
            prg,
            chr,
            chr_ram,
            mirroring,
            prg_ram: [0; 0x2000],
        })
    }

    #[must_use]
    pub fn prg_read(&self, addr: u16) -> u8 {
        let offset = (addr as usize).wrapping_sub(0x8000) % self.prg.len();
        self.prg[offset]
    }

    pub const fn prg_write(&mut self, _addr: u16, _value: u8) {
        // Mapper 0 has no writable PRG registers.
    }

    #[must_use]
    pub fn chr_read(&self, addr: u16) -> u8 {
        self.chr[(addr as usize & 0x1FFF) % self.chr.len()]
    }

    pub fn chr_write(&mut self, addr: u16, value: u8) {
        if self.chr_ram {
            let index = (addr as usize & 0x1FFF) % self.chr.len();
            self.chr[index] = value;
        }
    }

    #[must_use]
    pub const fn mirroring(&self) -> Mirroring {
        self.mirroring
    }

    #[must_use]
    pub const fn prg_ram_read(&self, addr: u16) -> u8 {
        self.prg_ram[(addr as usize - 0x6000) & 0x1FFF]
    }

    pub const fn prg_ram_write(&mut self, addr: u16, value: u8) {
        let index = (addr as usize - 0x6000) & 0x1FFF;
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
        let data = rom(0x10, 1, 0);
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
}
