use crate::{loader::Cartridge, memory::Memory, ppu::PPU};

pub trait Bus {
    /// Side-effect-free read. What `step` uses. Open bus if unmapped.
    fn peek(&self, addr: u16) -> u8;

    /// Read with side effects ($2002 clears vblank, $4016 shifts the pad).
    /// Must return the same value `peek` returned just before.
    fn read(&mut self, addr: u16) -> u8;

    fn write(&mut self, addr: u16, value: u8);

    /// Little-endian 16-bit `peek`. Plain read: wraps at $FFFF only, not within a page.
    fn peek16(&self, addr: u16) -> u16 {
        u16::from_le_bytes([self.peek(addr), self.peek(addr.wrapping_add(1))])
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    Read { addr: u16 },
    Write { addr: u16, value: u8 },
}

/// Up to 4 bus effects per instruction (indexed RMW: dummy read, read, dummy write, write), no allocation.
#[derive(Clone, Copy, Debug)]
pub struct Effects {
    buf: [Effect; 4],
    len: u8,
}

impl Default for Effects {
    fn default() -> Self {
        Self::new()
    }
}

impl Effects {
    pub fn new() -> Self {
        Self {
            buf: [Effect::Read { addr: 0 }; 4],
            len: 0,
        }
    }

    /// Panics past 4 effects; no 6502 instruction does more.
    fn push(&mut self, effect: Effect) {
        assert!(
            self.len < 4,
            "an instruction recorded more than 4 bus effects"
        );
        self.buf[self.len as usize] = effect;
        self.len += 1;
    }

    pub fn iter(&self) -> impl Iterator<Item = &Effect> {
        self.buf[..self.len as usize].iter()
    }
}

/// The only way `exec` touches the bus: values come from `peek`, and every data access
/// is recorded for `store` to replay. A raw `Bus::read` is not reachable from here.
pub struct BusBuffer<'a, B: Bus> {
    bus: &'a B,
    effects: Effects,
}

impl<'a, B: Bus> BusBuffer<'a, B> {
    pub fn new(bus: &'a B) -> Self {
        Self {
            bus,
            effects: Effects::new(),
        }
    }

    /// Side-effect-free read that is not recorded (opcode/operand fetches).
    pub fn peek(&self, addr: u16) -> u8 {
        self.bus.peek(addr)
    }

    /// Peeks the value now and records the real read for `store` to replay.
    pub fn read(&mut self, addr: u16) -> u8 {
        self.effects.push(Effect::Read { addr });
        self.bus.peek(addr)
    }

    /// Records a dummy read; it has side effects but its value is never used.
    pub fn dummy(&mut self, addr: u16) {
        self.effects.push(Effect::Read { addr });
    }

    pub fn write(&mut self, addr: u16, value: u8) {
        self.effects.push(Effect::Write { addr, value });
    }

    pub fn effects(&self) -> Effects {
        self.effects
    }
}

pub struct SystemBus {
    memory: Memory,
    cartridge: Option<Cartridge>,
    ppu: PPU,
}

impl Default for SystemBus {
    fn default() -> Self {
        Self::new()
    }
}

impl SystemBus {
    pub fn new() -> Self {
        Self {
            memory: Memory::default(),
            cartridge: None,
            ppu: PPU::default(),
        }
    }

    /// Plugs a cartridge in. Without one, `$8000-$FFFF` falls back to plain memory.
    pub fn with_cartridge(cartridge: Cartridge) -> Self {
        Self {
            cartridge: Some(cartridge),
            ..Self::new()
        }
    }
}

impl Bus for SystemBus {
    fn peek(&self, addr: u16) -> u8 {
        match (addr, &self.cartridge) {
            (0x8000..=0xFFFF, Some(cart)) => cart.peek(addr),
            (0x2000..=0x3FFF, cart) => self.ppu.peek_register(addr, cart.as_ref()),
            _ => self.memory.peek(addr),
        }
    }

    fn read(&mut self, addr: u16) -> u8 {
        match (addr, self.cartridge.as_mut()) {
            (0x8000..=0xFFFF, Some(cart)) => cart.read(addr),
            (0x2000..=0x3FFF, cart) => self.ppu.read_register(addr, cart.as_deref()),
            _ => self.memory.read(addr),
        }
    }

    fn write(&mut self, addr: u16, value: u8) {
        match (addr, self.cartridge.as_mut()) {
            (0x8000..=0xFFFF, Some(cart)) => cart.write(addr, value),
            (0x2000..=0x3FFF, cart) => self.ppu.write_register(addr, value, cart),
            _ => self.memory.write(addr, value),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loader::{INesLoader, RomLoader};

    /// One 16 KiB PRG bank filled with `fill`, with `vector` at the reset vector (`$FFFC`).
    fn bus_with_rom(fill: u8, vector: u16) -> SystemBus {
        let mut data = vec![0; 16];
        data[..4].copy_from_slice(b"NES\x1A");
        data[4] = 1;
        data.extend(vec![fill; 16 * 1024]);
        let [lo, hi] = vector.to_le_bytes();
        let end = data.len();
        data[end - 4] = lo; // $FFFC in a mirrored 16 KiB bank
        data[end - 3] = hi;
        let cart = INesLoader::parse(&data).unwrap().get_cartridge().unwrap();
        SystemBus::with_cartridge(cart)
    }

    #[test]
    fn rom_range_goes_to_the_cartridge_and_the_rest_to_memory() {
        let mut bus = bus_with_rom(0xAA, 0x8000);
        assert_eq!(bus.peek(0x8000), 0xAA);
        assert_eq!(bus.read(0xC000), 0xAA);
        bus.write(0x8000, 0x55); // ROM: ignored
        assert_eq!(bus.peek(0x8000), 0xAA);
        bus.write(0x0200, 0x42);
        assert_eq!(bus.peek(0x0200), 0x42);
    }

    #[test]
    fn peek16_reads_the_reset_vector_from_the_cartridge() {
        assert_eq!(bus_with_rom(0, 0xC123).peek16(0xFFFC), 0xC123);
    }

    #[test]
    #[should_panic(expected = "more than 4 bus effects")]
    fn a_fifth_effect_panics_with_a_clear_message() {
        let bus = SystemBus::new();
        let mut buffer = BusBuffer::new(&bus);
        for _ in 0..5 {
            buffer.dummy(0);
        }
    }
}
