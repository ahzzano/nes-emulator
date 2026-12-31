use std::error::Error;
use std::{fmt, fs, io};

use crate::bus::Bus;

const PRG_UNIT: usize = 16 * 1024;
const CHR_UNIT: usize = 8 * 1024;
const PRG_RAM_UNIT: usize = 8 * 1024;
const TRAINER_SIZE: usize = 512;

pub struct Cartridge {
    prog: Vec<u8>,
    chr: Vec<u8>,
    chr_is_ram: bool,
    mirroring: Mirroring,
    mapper: Mapper,
}

/// First CPU address the cartridge's PRG-ROM answers to.
const PRG_BASE: u16 = 0x8000;

enum Mapper {
    Nrom,
    Mmc1(Mmc1),
}

impl Mapper {
    /// Position in PRG-ROM of a CPU address in `$8000-$FFFF`, before wrapping to the ROM size.
    fn prg_offset(&self, addr: u16, prg_len: usize) -> usize {
        match self {
            Mapper::Nrom => usize::from(addr - PRG_BASE),
            Mapper::Mmc1(mmc1) => mmc1.prg_offset(addr, prg_len),
        }
    }

    fn write(&mut self, addr: u16, value: u8) {
        match self {
            Mapper::Nrom => {}
            Mapper::Mmc1(mmc1) => mmc1.write(addr, value),
        }
    }
}

/// The marker bit reaching bit 0 means the next write is the fifth.
const SHIFT_EMPTY: u8 = 0x10;

/// Control register bits selecting PRG mode 3: switch `$8000`, fix the last bank at `$C000`.
const PRG_MODE_FIX_LAST: u8 = 0x0C;

struct Mmc1 {
    shift: u8,
    control: u8,
    prg: u8,
}

impl Default for Mmc1 {
    fn default() -> Self {
        // The reset vector must be visible at power-on, so the last bank starts fixed.
        Self {
            shift: SHIFT_EMPTY,
            control: PRG_MODE_FIX_LAST,
            prg: 0,
        }
    }
}

impl Mmc1 {
    // Planned: hardware ignores a data write on the cycle after another write (the second
    // write of a read-modify-write). `Bus::write` carries no timing, so it is shifted in.
    fn write(&mut self, addr: u16, value: u8) {
        if value & 0x80 != 0 {
            self.shift = SHIFT_EMPTY;
            self.control |= PRG_MODE_FIX_LAST;
            return;
        }
        let full = self.shift & 1 != 0;
        self.shift = (self.shift >> 1) | ((value & 1) << 4);
        if full {
            match addr {
                0x8000..=0x9FFF => self.control = self.shift,
                0xE000.. => self.prg = self.shift,
                _ => {} // CHR banks: add with the PPU
            }
            self.shift = SHIFT_EMPTY;
        }
    }

    fn prg_offset(&self, addr: u16, prg_len: usize) -> usize {
        let selected = usize::from(self.prg & 0x0F);
        // Capped to the first 256 KiB: 512 KiB boards pick the half with a CHR register bit.
        let last = (prg_len / PRG_UNIT).saturating_sub(1).min(15);
        let high = addr >= 0xC000;
        let bank = match (self.control >> 2) & 3 {
            0 | 1 => (selected & !1) | usize::from(high),
            2 if high => selected,
            2 => 0,
            _ if high => last,
            _ => selected,
        };
        bank * PRG_UNIT + usize::from(addr & 0x3FFF)
    }
}

impl TryFrom<u8> for Mapper {
    type Error = RomError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Mapper::Nrom),
            1 => Ok(Mapper::Mmc1(Mmc1::default())),
            _ => Err(RomError::UnsupportedMapper(value)),
        }
    }
}

/// The PPU's side of the board: CHR at `$0000-$1FFF` and the nametable wiring.
/// Planned: MMC1 CHR banks and mirroring control; only the first 8 KiB and the header's mirroring are used.
impl Cartridge {
    pub fn mirroring(&self) -> Mirroring {
        self.mirroring
    }

    pub fn chr_peek(&self, addr: u16) -> u8 {
        self.chr.get(usize::from(addr)).copied().unwrap_or(0)
    }

    /// Ignored on CHR-ROM.
    pub fn chr_write(&mut self, addr: u16, value: u8) {
        if let Some(byte) = self
            .chr
            .get_mut(usize::from(addr))
            .filter(|_| self.chr_is_ram)
        {
            *byte = value;
        }
    }
}

impl Bus for Cartridge {
    fn peek(&self, addr: u16) -> u8 {
        if addr < PRG_BASE {
            return 0; // below $8000: open bus, same as the rest of `SystemBus`
        }
        let offset = self.mapper.prg_offset(addr, self.prog.len());
        // `checked_rem` is `None` only for an empty PRG-ROM.
        match offset.checked_rem(self.prog.len()) {
            Some(i) => self.prog[i],
            None => 0,
        }
    }

    fn read(&mut self, addr: u16) -> u8 {
        self.peek(addr)
    }

    /// ROM is never changed; a mapper may treat the write as a bank-switch command.
    fn write(&mut self, addr: u16, value: u8) {
        if addr >= PRG_BASE {
            self.mapper.write(addr, value);
        }
    }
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
    /// Only mappers 0 (NROM) and 1 (MMC1) are implemented.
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
        Ok(Cartridge {
            prog: self.program_data,
            chr_is_ram: self.chr_data.is_none(),
            chr: self.chr_data.unwrap_or_else(|| vec![0; CHR_UNIT]),
            mirroring: self.mirroring,
            mapper: self.mapper.try_into()?,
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

    /// MMC1 cartridge whose 16 KiB PRG banks are each filled with their own number.
    fn mmc1_with_8_banks() -> Cartridge {
        let mut data = rom(8, 0, 0x10);
        for (bank, bytes) in (0u8..).zip(data[16..].chunks_mut(PRG_UNIT)) {
            bytes.fill(bank);
        }
        INesLoader::parse(&data).unwrap().get_cartridge().unwrap()
    }

    /// Loads a 5-bit register one bit per write, lowest first.
    fn load_register(cart: &mut Cartridge, addr: u16, value: u8) {
        for bit in 0..5 {
            cart.write(addr, value >> bit);
        }
    }

    fn visible_banks(cart: &Cartridge) -> (u8, u8) {
        (cart.peek(0x8000), cart.peek(0xC000))
    }

    #[test]
    fn mmc1_powers_on_with_the_last_bank_fixed_high() {
        assert_eq!(visible_banks(&mmc1_with_8_banks()), (0, 7));
    }

    #[test]
    fn mmc1_switches_banks_according_to_the_prg_mode() {
        let mut cart = mmc1_with_8_banks();
        load_register(&mut cart, 0xE000, 3);
        assert_eq!(visible_banks(&cart), (3, 7));

        load_register(&mut cart, 0x8000, 0b01000); // fix first, switch high
        assert_eq!(visible_banks(&cart), (0, 3));

        load_register(&mut cart, 0x8000, 0b00000); // 32 KiB, low bit ignored
        assert_eq!(visible_banks(&cart), (2, 3));

        load_register(&mut cart, 0x8000, 0b00100); // mode 1 behaves like mode 0
        assert_eq!(visible_banks(&cart), (2, 3));
    }

    #[test]
    fn mmc1_reset_write_drops_partial_bits_and_restores_mode_3() {
        let mut cart = mmc1_with_8_banks();
        load_register(&mut cart, 0x8000, 0b00000);
        cart.write(0xE000, 1);
        cart.write(0xE000, 1);
        cart.write(0x8000, 0x80);
        load_register(&mut cart, 0xE000, 4);
        assert_eq!(visible_banks(&cart), (4, 7));
    }

    #[test]
    fn mmc1_prg_banks_ignore_chr_registers_and_writes_below_8000() {
        let mut cart = mmc1_with_8_banks();
        load_register(&mut cart, 0xE000, 3);
        load_register(&mut cart, 0xA000, 5);
        load_register(&mut cart, 0xC000, 6);
        load_register(&mut cart, 0x6000, 1);
        assert_eq!(visible_banks(&cart), (3, 7));
    }

    #[test]
    fn get_cartridge_rejects_unsupported_mappers() {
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
