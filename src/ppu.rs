use std::ops::Add;

use crate::loader::{Cartridge, Mirroring};

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Dot(u16);

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Scanline(u16);

impl Dot {
    pub fn new(v: u16) -> Self {
        if v > 340 { Dot(0) } else { Dot(v) }
    }

    pub fn zero() -> Self {
        Dot(0)
    }
}

impl Add for Dot {
    type Output = Dot;

    fn add(self, rhs: Self) -> Self::Output {
        Dot::new(self.0 + rhs.0)
    }
}

impl Add<u16> for Dot {
    type Output = Dot;

    fn add(self, rhs: u16) -> Self::Output {
        Dot::new(self.0 + rhs)
    }
}

impl Scanline {
    pub fn new(v: u16) -> Self {
        if v > 261 { Scanline(0) } else { Scanline(v) }
    }
}

impl Add for Scanline {
    type Output = Scanline;

    fn add(self, rhs: Self) -> Self::Output {
        Scanline::new(self.0 + rhs.0)
    }
}

impl Add<u16> for Scanline {
    type Output = Scanline;

    fn add(self, rhs: u16) -> Self::Output {
        Scanline::new(self.0 + rhs)
    }
}

/// Indices into `PPU::registers`.
const CTRL: usize = 0;
const MASK: usize = 1;
const OAMADDR: usize = 3;

pub enum PPURegister {
    PPUCTRL,
    PPUMASK,
    PPUSTATUS,
    OAMADDR,
    OAMDATA,
    PPUSCROLL,
    PPUADDR,
    PPUDATA,
    OAMDMA,
}

pub struct PPU {
    registers: [u8; 8],
    dot: Dot,
    scanline: Scanline,
    nametables: [u8; 0x0800],
    palette: [u8; 0x0020],
    oam: [u8; 0x0100],
    /// `v`: the PPU address `$2007` reads and writes.
    vram_addr: u16,
    /// `t`: where `$2006` collects the address before copying it to `v`.
    temp_addr: u16,
    /// `w`: set between the first and second write of `$2005`/`$2006`.
    write_latch: bool,
    read_buffer: u8,
}

impl Default for PPU {
    fn default() -> Self {
        Self {
            registers: [0; 8],
            dot: Dot::default(),
            scanline: Scanline::default(),
            nametables: [0; 0x0800],
            palette: [0; 0x0020],
            oam: [0; 0x0100],
            vram_addr: 0,
            temp_addr: 0,
            write_latch: false,
            read_buffer: 0,
        }
    }
}

impl PPU {
    pub fn reset(self) -> Self {
        PPU {
            registers: [
                0,
                0,
                self.registers[2] & 0b10011111,
                self.registers[3],
                0,
                0,
                self.registers[6],
                0,
            ],
            dot: Dot::new(0),
            scanline: Scanline::new(0),
            temp_addr: 0,
            write_latch: false,
            read_buffer: 0,
            ..self
        }
    }
}

impl PPU {
    pub fn tick(&mut self) {
        self.dot = self.dot + 1;

        if self.dot == Dot::zero() {
            self.scanline = self.scanline + 1;
        }
    }
}

/// CPU-facing registers, `$2000-$2007` repeating up to `$3FFF`.
impl PPU {
    pub fn peek_register(&self, addr: u16, cart: Option<&Cartridge>) -> u8 {
        match addr & 7 {
            4 => self.oam[usize::from(self.registers[OAMADDR])],
            // Palette reads skip the buffer that delays every other `$2007` read.
            7 if self.vram_addr & 0x3FFF >= 0x3F00 => {
                let greyscale = self.registers[MASK] & 0x01 != 0;
                let kept = if greyscale { 0x30 } else { 0x3F };
                self.read_memory(self.vram_addr, cart) & kept
            }
            7 => self.read_buffer,
            register => self.registers[usize::from(register)],
        }
    }

    pub fn read_register(&mut self, addr: u16, cart: Option<&Cartridge>) -> u8 {
        let value = self.peek_register(addr, cart);
        match addr & 7 {
            2 => self.write_latch = false,
            7 => {
                // Behind the palette the buffer picks up the nametable underneath.
                let source = match self.vram_addr & 0x3FFF {
                    addr @ 0x3F00.. => addr - 0x1000,
                    addr => addr,
                };
                self.read_buffer = self.read_memory(source, cart);
                self.increment_vram_addr();
            }
            _ => {}
        }
        value
    }

    pub fn write_register(&mut self, addr: u16, value: u8, cart: Option<&mut Cartridge>) {
        let register = usize::from(addr & 7);
        // PPUSTATUS is read-only.
        if register != 2 {
            self.registers[register] = value;
        }
        match register {
            4 => {
                let index = self.registers[OAMADDR];
                // Bits 2-4 of a sprite's attribute byte do not exist.
                let kept = if index & 0x03 == 0x02 { 0xE3 } else { 0xFF };
                self.oam[usize::from(index)] = value & kept;
                self.registers[OAMADDR] = index.wrapping_add(1);
            }
            5 => self.write_latch = !self.write_latch,
            6 => {
                if self.write_latch {
                    self.temp_addr = (self.temp_addr & 0xFF00) | u16::from(value);
                    self.vram_addr = self.temp_addr;
                } else {
                    let high = u16::from(value & 0x3F) << 8;
                    self.temp_addr = high | (self.temp_addr & 0x00FF);
                }
                self.write_latch = !self.write_latch;
            }
            7 => {
                self.write_memory(self.vram_addr, value, cart);
                self.increment_vram_addr();
            }
            _ => {}
        }
    }

    fn increment_vram_addr(&mut self) {
        let step = if self.registers[CTRL] & 0x04 != 0 {
            32
        } else {
            1
        };
        self.vram_addr = (self.vram_addr + step) & 0x7FFF;
    }
}

/// The PPU's own address space, `$0000-$3FFF`.
impl PPU {
    fn read_memory(&self, addr: u16, cart: Option<&Cartridge>) -> u8 {
        match addr & 0x3FFF {
            addr @ 0x0000..=0x1FFF => cart.map_or(0, |cart| cart.chr_peek(addr)),
            addr @ 0x2000..=0x3EFF => self.nametables[nametable_index(addr, cart)],
            addr => self.palette[palette_index(addr)],
        }
    }

    fn write_memory(&mut self, addr: u16, value: u8, cart: Option<&mut Cartridge>) {
        match addr & 0x3FFF {
            addr @ 0x0000..=0x1FFF => {
                if let Some(cart) = cart {
                    cart.chr_write(addr, value);
                }
            }
            addr @ 0x2000..=0x3EFF => {
                self.nametables[nametable_index(addr, cart.as_deref())] = value;
            }
            addr => self.palette[palette_index(addr)] = value & 0x3F,
        }
    }
}

/// Folds the four 1 KiB nametables onto the console's 2 KiB.
/// Planned: four-screen boards bring their own extra 2 KiB; here they act as vertical.
fn nametable_index(addr: u16, cart: Option<&Cartridge>) -> usize {
    let table = (addr >> 10) & 3;
    let bank = match cart.map(Cartridge::mirroring) {
        Some(Mirroring::Vertical | Mirroring::FourScreen) => table & 1,
        Some(Mirroring::Horizontal) | None => table >> 1,
    };
    usize::from((bank << 10) | (addr & 0x03FF))
}

/// `$3F10/$3F14/$3F18/$3F1C` are the same cells as `$3F00/$3F04/$3F08/$3F0C`.
fn palette_index(addr: u16) -> usize {
    let index = usize::from(addr & 0x001F);
    if index & 0x13 == 0x10 {
        index & 0x0F
    } else {
        index
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bus::{Bus, SystemBus};
    use crate::loader::{INesLoader, RomLoader};

    /// A bus with an NROM cartridge; `chr_units` 0 means CHR-RAM.
    fn bus(chr_units: u8, flags6: u8) -> SystemBus {
        let mut data = vec![0; 16];
        data[..4].copy_from_slice(b"NES\x1A");
        data[4] = 1;
        data[5] = chr_units;
        data[6] = flags6;
        data.extend(vec![0; 0x4000]);
        data.extend(vec![0xCC; usize::from(chr_units) * 0x2000]);
        let cart = INesLoader::parse(&data).unwrap().get_cartridge().unwrap();
        SystemBus::with_cartridge(cart)
    }

    fn point_at(bus: &mut SystemBus, addr: u16) {
        let [hi, lo] = addr.to_be_bytes();
        bus.read(0x2002);
        bus.write(0x2006, hi);
        bus.write(0x2006, lo);
    }

    fn store(bus: &mut SystemBus, addr: u16, value: u8) {
        point_at(bus, addr);
        bus.write(0x2007, value);
    }

    /// Reads through `$2007`, discarding the stale buffered byte first.
    fn load(bus: &mut SystemBus, addr: u16) -> u8 {
        point_at(bus, addr);
        bus.read(0x2007);
        bus.read(0x2007)
    }

    #[test]
    fn data_reads_are_one_behind_and_peek_has_no_side_effects() {
        let mut bus = bus(1, 0);
        store(&mut bus, 0x2000, 0x11);
        bus.write(0x2007, 0x22);
        point_at(&mut bus, 0x2000);
        bus.read(0x2007);
        assert_eq!(bus.peek(0x2007), 0x11);
        assert_eq!(bus.peek(0x2007), 0x11);
        assert_eq!(bus.read(0x2007), 0x11);
        assert_eq!(bus.read(0x3FFF), 0x22); // mirror of $2007
    }

    #[test]
    fn ctrl_selects_an_increment_of_32() {
        let mut bus = bus(1, 0);
        bus.write(0x2000, 0x04);
        store(&mut bus, 0x2000, 0x11);
        bus.write(0x2007, 0x22);
        assert_eq!(load(&mut bus, 0x2020), 0x22);
    }

    #[test]
    fn reading_status_restarts_the_address_write_pair() {
        let mut bus = bus(1, 0);
        store(&mut bus, 0x2100, 0x33);
        bus.write(0x2006, 0x3F); // half a pair
        assert_eq!(load(&mut bus, 0x2100), 0x33);
    }

    #[test]
    fn horizontal_and_vertical_mirroring() {
        let mut horizontal = bus(1, 0);
        store(&mut horizontal, 0x2001, 0x44);
        assert_eq!(load(&mut horizontal, 0x2401), 0x44);
        assert_eq!(load(&mut horizontal, 0x2801), 0);

        let mut vertical = bus(1, 1);
        store(&mut vertical, 0x2001, 0x55);
        assert_eq!(load(&mut vertical, 0x2801), 0x55);
        assert_eq!(load(&mut vertical, 0x2401), 0);
        assert_eq!(load(&mut vertical, 0x3001), 0x55);
    }

    #[test]
    fn palette_reads_are_immediate_and_backdrop_entries_are_shared() {
        let mut bus = bus(1, 0);
        store(&mut bus, 0x3F10, 0xFF);
        point_at(&mut bus, 0x3F00);
        assert_eq!(bus.read(0x2007), 0x3F);
        store(&mut bus, 0x3F11, 0x01);
        point_at(&mut bus, 0x3F31); // palette repeats every 32 bytes
        assert_eq!(bus.read(0x2007), 0x01);
        point_at(&mut bus, 0x3F01);
        assert_eq!(bus.read(0x2007), 0);
    }

    #[test]
    fn chr_ram_is_writable_and_chr_rom_is_not() {
        let mut ram = bus(0, 0);
        store(&mut ram, 0x1FFF, 0x66);
        assert_eq!(load(&mut ram, 0x1FFF), 0x66);

        let mut rom = bus(1, 0);
        store(&mut rom, 0x0000, 0x66);
        assert_eq!(load(&mut rom, 0x0000), 0xCC);
    }

    #[test]
    fn oam_data_advances_the_address_on_writes_only() {
        let mut bus = bus(1, 0);
        bus.write(0x2003, 0xFF);
        bus.write(0x2004, 0x77);
        bus.write(0x2004, 0x88); // wraps to 0
        bus.write(0x2003, 0xFF);
        assert_eq!(bus.read(0x2004), 0x77);
        assert_eq!(bus.read(0x2004), 0x77);
        bus.write(0x2003, 0x00);
        assert_eq!(bus.peek(0x2004), 0x88);
    }

    #[test]
    fn status_ignores_writes() {
        let mut bus = bus(1, 0);
        bus.write(0x2002, 0x80);
        assert_eq!(bus.read(0x2002), 0);
    }

    #[test]
    fn oam_attribute_bytes_drop_bits_2_to_4() {
        let mut bus = bus(1, 0);
        bus.write(0x2003, 0x02);
        bus.write(0x2004, 0xFF);
        bus.write(0x2003, 0x02);
        assert_eq!(bus.read(0x2004), 0xE3);
    }

    #[test]
    fn greyscale_masks_palette_reads() {
        let mut bus = bus(1, 0);
        store(&mut bus, 0x3F01, 0x2A);
        bus.write(0x2001, 0x01);
        point_at(&mut bus, 0x3F01);
        assert_eq!(bus.read(0x2007), 0x20);
    }
}
