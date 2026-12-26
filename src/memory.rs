use crate::bus::Bus;

#[derive(Debug)]
pub struct Memory {
    data: [u8; 0x10000],
}

impl Default for Memory {
    fn default() -> Self {
        Self { data: [0; 0x10000] }
    }
}

impl Bus for Memory {
    fn peek(&self, addr: u16) -> u8 {
        self.data[addr as usize]
    }

    fn read(&mut self, addr: u16) -> u8 {
        self.data[addr as usize]
    }

    fn write(&mut self, addr: u16, value: u8) {
        self.data[addr as usize] = value;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_address_is_addressable() {
        let mut memory = Memory::default();
        memory.write(0xFFFF, 0x7F);
        assert_eq!(memory.peek(0xFFFF), 0x7F);
    }
}
