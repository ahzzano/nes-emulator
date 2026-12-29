#![warn(unreachable_pub)]

use crate::{
    bus::{Bus, Effect},
    cpu::{CpuError, StepResult},
};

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

impl Default for NES {
    fn default() -> Self {
        Self::new()
    }
}

impl NES {
    pub fn cpu(&self) -> &cpu::Cpu {
        &self.cpu
    }

    pub fn bus(&self) -> &bus::SystemBus {
        &self.bus
    }

    /// CPU cycles elapsed since power-on.
    pub fn cycles(&self) -> cpu::CycleCount {
        self.cpu.context().cycles()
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

    pub fn set_automatic_mode(&mut self) -> &mut Self {
        let mut automatic = self.cpu.context();
        automatic.set_pc(0xC000);
        self.cpu.apply(automatic);
        self
    }

    pub fn store(&mut self, result: &StepResult) {
        let effects = result.effects();

        for e in effects.iter() {
            match *e {
                Effect::Read { addr } => {
                    self.bus.read(addr);
                }
                Effect::Write { addr, value } => {
                    self.bus.write(addr, value);
                }
            }
        }

        self.cpu.apply(*result.state());
    }

    pub fn step(&mut self) -> Result<(), CpuError> {
        let result = self.cpu.step(&self.bus, None)?;
        self.store(&result);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cycles_start_at_seven_and_grow_by_each_instructions_cost() {
        let mut nes = NES::new();
        assert_eq!(nes.cycles().get(), 7);
        // Zeroed RAM is BRK (7 cycles).
        nes.step().unwrap();
        assert_eq!(nes.cycles().get(), 14);
    }
}
