use crate::bus::Bus;

#[derive(Debug)]
pub struct Memory {
    data: [u8; 0xFFFF],
}

impl Default for Memory {
    fn default() -> Self {
        Self { data: [0; 0xFFFF] }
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
