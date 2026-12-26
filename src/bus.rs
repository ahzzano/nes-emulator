use crate::memory::Memory;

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
}

impl SystemBus {
    pub fn new() -> Self {
        Self {
            memory: Memory::default(),
        }
    }
}

impl Bus for SystemBus {
    fn peek(&self, addr: u16) -> u8 {
        match addr {
            _ => self.memory.peek(addr),
        }
    }

    fn read(&mut self, addr: u16) -> u8 {
        match addr {
            _ => self.memory.read(addr),
        }
    }

    fn write(&mut self, addr: u16, value: u8) {
        match addr {
            _ => self.memory.write(addr, value),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
