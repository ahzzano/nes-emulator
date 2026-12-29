use crate::{bus::Bus, cpu::CpuState};

pub(crate) struct MockBus(Vec<u8>);

impl MockBus {
    pub(crate) fn new() -> Self {
        Self(vec![0; 0x10000])
    }

    pub(crate) fn load(&mut self, addr: u16, bytes: &[u8]) {
        let start = usize::from(addr);
        self.0[start..start + bytes.len()].copy_from_slice(bytes);
    }
}

impl Bus for MockBus {
    fn peek(&self, addr: u16) -> u8 {
        self.0[usize::from(addr)]
    }
    fn read(&mut self, addr: u16) -> u8 {
        self.peek(addr)
    }
    fn write(&mut self, addr: u16, value: u8) {
        self.0[usize::from(addr)] = value;
    }
}

pub(crate) fn state_at(pc: u16) -> CpuState {
    CpuState {
        pc,
        ..Default::default()
    }
}
