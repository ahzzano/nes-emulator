#![warn(unreachable_pub)]

pub mod apu;
pub mod bus;
pub mod cpu;
pub mod loader;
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
        Self::with_bus(bus::SystemBus::new())
    }

    /// The cartridge goes into the bus first because `Cpu::new` reads the reset vector from it.
    pub fn load(cartridge: loader::Cartridge) -> Self {
        Self::with_bus(bus::SystemBus::with_cartridge(cartridge))
    }

    fn with_bus(bus: bus::SystemBus) -> Self {
        Self {
            cpu: cpu::Cpu::new(&bus),
            bus,
        }
    }
}
