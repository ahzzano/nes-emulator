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

    pub fn dummy(&mut self, dummy: u16) -> &mut Self {
        self.push(Effect::Read { addr: dummy })
    }

    pub fn read(&mut self, addr: u16) -> &mut Self {
        self.push(Effect::Read { addr })
    }

    pub fn write(&mut self, addr: u16, value: u8) -> &mut Self {
        self.push(Effect::Write { addr, value })
    }

    /// Panics past 4 effects; no 6502 instruction does more.
    fn push(&mut self, effect: Effect) -> &mut Self {
        self.buf[self.len as usize] = effect;
        self.len += 1;
        self
    }

    pub fn iter(&self) -> impl Iterator<Item = &Effect> {
        self.buf[..self.len as usize].iter()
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
