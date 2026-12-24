pub mod apu;
pub mod bus;
pub mod cpu;
pub mod memory;
pub mod ppu;

pub struct NES {
    cpu: cpu::Cpu,
    bus: bus::SystemBus,
}

impl NES {
    pub fn cpu(&self) -> &cpu::Cpu {
        &self.cpu
    }

    pub fn bus(&self) -> &bus::SystemBus {
        &self.bus
    }

    pub fn new() -> Self {
        Self {
            cpu: cpu::Cpu::new(),
            bus: bus::SystemBus::new(),
        }
    }
}
