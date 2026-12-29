use std::{error::Error, fmt, fs, io};

use crate::bus::Bus;

const PRG_UNIT: usize = 16 * 1024;
const CHR_UNIT: usize = 8 * 1024;
const PRG_RAM_UNIT: usize = 8 * 1024;
const TRAINER_SIZE: usize = 512;

pub struct Cartridge {
    prog: Vec<u8>,
    #[expect(dead_code, reason = "read by the PPU once it exists")]
    chr: Vec<u8>,
}

/// First CPU address the cartridge's PRG-ROM answers to.
const PRG_BASE: u16 = 0x8000;

impl Bus for Cartridge {
    fn peek(&self, addr: u16) -> u8 {
        let Some(offset) = addr.checked_sub(PRG_BASE) else {
            return 0; // below $8000: open bus, same as the rest of `SystemBus`
        };
        // `checked_rem` is `None` only for an empty PRG-ROM.
        match (offset as usize).checked_rem(self.prog.len()) {
            Some(i) => self.prog[i],
            None => 0,
        }
    }

    fn read(&mut self, addr: u16) -> u8 {
        self.peek(addr)
    }

    /// ROM ignores writes. Mappers with bank registers will use this later.
    fn write(&mut self, _addr: u16, _value: u8) {}
}

pub struct INesLoader {
    pub program_data: Vec<u8>,
    pub chr_data: Option<Vec<u8>>,
    pub mapper: u8,
    pub mirroring: Mirroring,
    pub battery: bool,
    pub prg_ram_size: usize,
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Mirroring {
    Horizontal,
    Vertical,
    FourScreen,
}

pub struct INesHeader {
    prg_rom_size: usize,
    chr_rom_size: usize,
    mapper: u8,
    mirroring: Mirroring,
    battery: bool,
    prg_ram_size: usize,
    has_trainer: bool,
}

impl INesHeader {
    pub fn new(bytes: &[u8; 16]) -> Self {
        let (flags6, flags7) = (bytes[6], bytes[7]);
        let mirroring = match (flags6 & 0b1000 != 0, flags6 & 1 != 0) {
            (true, _) => Mirroring::FourScreen,
            (false, true) => Mirroring::Vertical,
            (false, false) => Mirroring::Horizontal,
        };
        INesHeader {
            prg_rom_size: bytes[4] as usize * PRG_UNIT,
            chr_rom_size: bytes[5] as usize * CHR_UNIT,
            mapper: (flags7 & 0xF0) | (flags6 >> 4),
            mirroring,
            battery: flags6 & 0b10 != 0,
            prg_ram_size: bytes[8].max(1) as usize * PRG_RAM_UNIT,
            has_trainer: flags6 & 0b100 != 0,
        }
    }
}

#[derive(Debug)]
pub enum RomError {
    IOError(io::Error),
    BadRom,
    BadHeader,
    Nes2Unsupported,
    /// Only mapper 0 (NROM) is implemented.
    UnsupportedMapper(u8),
}

impl fmt::Display for RomError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RomError::IOError(e) => write!(f, "could not read ROM file: {e}"),
            RomError::BadRom => write!(f, "ROM file is truncated"),
            RomError::BadHeader => write!(f, "not an iNES file (bad magic)"),
            RomError::Nes2Unsupported => write!(f, "NES 2.0 ROMs are not supported"),
            RomError::UnsupportedMapper(n) => write!(f, "mapper {n} is not supported"),
        }
    }
}

impl Error for RomError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            RomError::IOError(e) => Some(e),
            _ => None,
        }
    }
}

impl From<io::Error> for RomError {
    fn from(e: io::Error) -> Self {
        RomError::IOError(e)
    }
}

impl INesLoader {
    pub fn parse(raw: &[u8]) -> Result<Self, RomError> {
        let header_bytes: &[u8; 16] = raw
            .get(..16)
            .and_then(|s| s.try_into().ok())
            .ok_or(RomError::BadRom)?;
        if header_bytes[..4] != *b"NES\x1A" {
            return Err(RomError::BadHeader);
        }
        if header_bytes[7] & 0x0C == 0x08 {
            return Err(RomError::Nes2Unsupported);
        }
        let header = INesHeader::new(header_bytes);

        let trainer = if header.has_trainer { TRAINER_SIZE } else { 0 };
        let prg_start = 16 + trainer;
        let chr_start = prg_start + header.prg_rom_size;

        let program_data = raw
            .get(prg_start..chr_start)
            .ok_or(RomError::BadRom)?
            .to_vec();
        let chr_data = if header.chr_rom_size > 0 {
            let data = raw
                .get(chr_start..chr_start + header.chr_rom_size)
                .ok_or(RomError::BadRom)?;
            Some(data.to_vec())
        } else {
            None
        };

        Ok(Self {
            program_data,
            chr_data,
            mapper: header.mapper,
            mirroring: header.mirroring,
            battery: header.battery,
            prg_ram_size: header.prg_ram_size,
        })
    }
}

impl RomLoader for INesLoader {
    fn load_file(fname: &str) -> Result<Self, RomError> {
        let raw = fs::read(fname)?;
        Self::parse(&raw)
    }

    fn get_cartridge(self) -> Result<Cartridge, RomError> {
        if self.mapper != 0 {
            return Err(RomError::UnsupportedMapper(self.mapper));
        }
        Ok(Cartridge {
            prog: self.program_data,
            chr: self.chr_data.unwrap_or_default(),
        })
    }
}

pub trait RomLoader: Sized {
    fn load_file(fname: &str) -> Result<Self, RomError>;
    fn get_cartridge(self) -> Result<Cartridge, RomError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rom(prg_units: u8, chr_units: u8, flags6: u8) -> Vec<u8> {
        let mut data = vec![0; 16];
        data[..4].copy_from_slice(b"NES\x1A");
        data[4] = prg_units;
        data[5] = chr_units;
        data[6] = flags6;
        if flags6 & 0b100 != 0 {
            data.extend(vec![0xEE; TRAINER_SIZE]);
        }
        data.extend(vec![0xAA; prg_units as usize * PRG_UNIT]);
        data.extend(vec![0xCC; chr_units as usize * CHR_UNIT]);
        data
    }

    #[test]
    fn load_file_reads_a_rom_from_disk() {
        let path = std::env::temp_dir().join(format!("loader_test_{}.nes", std::process::id()));
        fs::write(&path, rom(2, 1, 0)).unwrap();
        let loaded = INesLoader::load_file(path.to_str().unwrap());
        fs::remove_file(&path).unwrap();
        assert_eq!(loaded.unwrap().program_data.len(), 2 * PRG_UNIT);
    }

    #[test]
    fn load_file_reports_a_missing_file() {
        let err = INesLoader::load_file("does/not/exist.nes").err().unwrap();
        assert!(matches!(err, RomError::IOError(_)));
        assert!(err.to_string().starts_with("could not read ROM file"));
        assert!(err.source().is_some());
    }

    #[test]
    fn cartridge_maps_prg_at_8000_and_mirrors_16_kib() {
        let mut data = rom(1, 0, 0);
        data[16] = 0x11; // first PRG byte
        data[16 + PRG_UNIT - 1] = 0x22; // last PRG byte
        let mut cart = INesLoader::parse(&data).unwrap().get_cartridge().unwrap();
        assert_eq!(cart.peek(0x8000), 0x11);
        assert_eq!(cart.peek(0xC000), 0x11);
        assert_eq!(cart.peek(0xBFFF), 0x22);
        assert_eq!(cart.read(0xFFFF), 0x22);
        assert_eq!(cart.peek(0x7FFF), 0);
        cart.write(0x8000, 0xFF);
        assert_eq!(cart.peek(0x8000), 0x11);
    }

    #[test]
    fn get_cartridge_rejects_mappers_other_than_nrom() {
        let loader = INesLoader::parse(&rom(1, 0, 0x40)).unwrap(); // mapper 4
        let err = loader.get_cartridge().err().unwrap();
        assert!(matches!(err, RomError::UnsupportedMapper(4)));
        assert_eq!(err.to_string(), "mapper 4 is not supported");
    }

    #[test]
    fn cartridge_with_32_kib_does_not_mirror() {
        let mut data = rom(2, 0, 0);
        data[16 + PRG_UNIT] = 0x33; // first byte of the second bank
        let cart = INesLoader::parse(&data).unwrap().get_cartridge().unwrap();
        assert_eq!(cart.peek(0xC000), 0x33);
        assert_eq!(cart.peek(0x8000), 0xAA);
    }

    #[test]
    fn cartridge_with_no_prg_reads_zero() {
        let cart = INesLoader::parse(&rom(0, 0, 0))
            .unwrap()
            .get_cartridge()
            .unwrap();
        assert_eq!(cart.peek(0x8000), 0);
    }

    #[test]
    fn parses_prg_and_chr() {
        let l = INesLoader::parse(&rom(2, 1, 0)).unwrap();
        assert_eq!(l.program_data.len(), 2 * PRG_UNIT);
        assert!(l.program_data.iter().all(|&b| b == 0xAA));
        assert_eq!(l.chr_data.unwrap().len(), CHR_UNIT);
    }

    #[test]
    fn no_chr_rom_means_none() {
        assert!(INesLoader::parse(&rom(1, 0, 0)).unwrap().chr_data.is_none());
    }

    #[test]
    fn skips_trainer() {
        let l = INesLoader::parse(&rom(1, 0, 0b100)).unwrap();
        assert!(l.program_data.iter().all(|&b| b == 0xAA));
    }

    #[test]
    fn parses_flags() {
        let mut data = rom(1, 0, 0b0001_0011);
        data[7] = 0xA0;
        let l = INesLoader::parse(&data).unwrap();
        assert_eq!(l.mapper, 0xA1);
        assert_eq!(l.mirroring, Mirroring::Vertical);
        assert!(l.battery);

        let l = INesLoader::parse(&rom(1, 0, 0b1000)).unwrap();
        assert_eq!(l.mirroring, Mirroring::FourScreen);
        let l = INesLoader::parse(&rom(1, 0, 0)).unwrap();
        assert_eq!(l.mirroring, Mirroring::Horizontal);
        assert!(!l.battery);
    }

    #[test]
    fn prg_ram_size_defaults_to_8_kib_when_zero() {
        assert_eq!(
            INesLoader::parse(&rom(1, 0, 0)).unwrap().prg_ram_size,
            8 * 1024
        );
        let mut data = rom(1, 0, 0);
        data[8] = 4;
        assert_eq!(INesLoader::parse(&data).unwrap().prg_ram_size, 32 * 1024);
    }

    #[test]
    fn rejects_nes2() {
        let mut data = rom(1, 0, 0);
        data[7] = 0b1000;
        assert!(matches!(
            INesLoader::parse(&data),
            Err(RomError::Nes2Unsupported)
        ));
    }

    #[test]
    fn rejects_bad_magic_and_truncation() {
        let mut bad = rom(1, 1, 0);
        bad[0] = b'X';
        assert!(matches!(INesLoader::parse(&bad), Err(RomError::BadHeader)));

        let short = &rom(1, 1, 0)[..100];
        assert!(matches!(INesLoader::parse(short), Err(RomError::BadRom)));
        assert!(matches!(INesLoader::parse(&[0; 4]), Err(RomError::BadRom)));
    }
}
