use std::{fs, io};

const PRG_UNIT: usize = 16 * 1024;
const CHR_UNIT: usize = 8 * 1024;
const TRAINER_SIZE: usize = 512;

pub struct Cartridge {
    prog: Vec<u8>,
    chr: Vec<u8>,
}

pub struct INesLoader {
    pub program_data: Vec<u8>,
    pub chr_data: Option<Vec<u8>>,
    pub mapper: u8,
    pub mirroring: Mirroring,
    pub battery: bool,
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
            has_trainer: flags6 & 0b100 != 0,
        }
    }
}

#[derive(Debug)]
pub enum RomError {
    IOError(io::Error),
    BadRom,
    BadHeader,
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
        })
    }
}

impl RomLoader for INesLoader {
    fn load_file(fname: &str) -> Result<Self, RomError> {
        let raw = fs::read(fname).map_err(RomError::IOError)?;
        Self::parse(&raw)
    }

    fn get_cartridge(self) -> Result<Cartridge, RomError> {
        Ok(Cartridge {
            prog: self.program_data,
            chr: self.chr_data.unwrap_or(Vec::new()),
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
    fn rejects_bad_magic_and_truncation() {
        let mut bad = rom(1, 1, 0);
        bad[0] = b'X';
        assert!(matches!(INesLoader::parse(&bad), Err(RomError::BadHeader)));

        let short = &rom(1, 1, 0)[..100];
        assert!(matches!(INesLoader::parse(short), Err(RomError::BadRom)));
        assert!(matches!(INesLoader::parse(&[0; 4]), Err(RomError::BadRom)));
    }
}
