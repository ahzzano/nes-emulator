use crate::{
    bus::Bus,
    cpu::{AddressingMode, CpuRegister, CpuState, executor::MachineBuffer},
};

/// Extra facts about an indexed address: the wasted read and whether indexing crossed a page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Indexing {
    /// Address the CPU reads before it fixes up the high byte.
    dummy: u16,
    page_crossed: bool,
}

/// A resolved addressing mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operand {
    /// Implicit: nothing to resolve.
    None,
    /// The operand is register A, not memory.
    Accumulator,
    /// Address of the byte inside the instruction; fetching it is not a data access.
    Immediate(u16),
    /// A memory target. `indexing` is set only on indexed modes.
    Memory {
        addr: u16,
        indexing: Option<Indexing>,
    },
    /// A branch target; `page_crossed` is measured from the next instruction.
    Branch { target: u16, page_crossed: bool },
}

fn crossed(a: u16, b: u16) -> bool {
    a & 0xFF00 != b & 0xFF00
}

impl Operand {
    fn at(addr: u16) -> Self {
        Self::Memory {
            addr,
            indexing: None,
        }
    }

    fn indexed(base: u16, index: u8) -> Self {
        let addr = base.wrapping_add(u16::from(index));
        Self::Memory {
            addr,
            indexing: Some(Indexing {
                dummy: (base & 0xFF00) | (addr & 0x00FF),
                page_crossed: crossed(base, addr),
            }),
        }
    }

    /// The address this operand targets. Panics for `None` and `Accumulator`: the decode
    /// table only gives address-needing instructions a mode that has one.
    pub fn addr(self) -> u16 {
        match self {
            Self::Immediate(addr) | Self::Memory { addr, .. } => addr,
            Self::Branch { target, .. } => target,
            Self::None | Self::Accumulator => panic!("this mode has no address"),
        }
    }

    pub fn page_crossed(self) -> bool {
        match self {
            Self::Memory {
                indexing: Some(i), ..
            } => i.page_crossed,
            Self::Branch { page_crossed, .. } => page_crossed,
            _ => false,
        }
    }

    /// The wasted read an indexed mode always does (stores and read-modify-writes).
    pub fn dummy(self) -> Option<u16> {
        match self {
            Self::Memory {
                indexing: Some(i), ..
            } => Some(i.dummy),
            _ => None,
        }
    }

    /// The wasted read, only when indexing crossed a page (loads).
    pub fn crossed_dummy(self) -> Option<u16> {
        self.dummy().filter(|_| self.page_crossed())
    }

    /// Reads the operand byte. Immediate bytes are fetched with the instruction, not data
    /// accesses, so they are not recorded.
    pub fn read<B: Bus>(self, m: &mut MachineBuffer<B>) -> u8 {
        match self {
            Self::Immediate(addr) => m.bus().peek(addr),
            Self::Memory { addr, .. } => m.bus_mut().read(addr),
            _ => panic!("this mode has no readable operand"),
        }
    }

    pub fn write<B: Bus>(self, m: &mut MachineBuffer<B>, value: u8) {
        match self {
            Self::Memory { addr, .. } => m.bus_mut().write(addr, value),
            _ => panic!("this mode has no writable operand"),
        }
    }

    /// `f(machine, old) -> new`. Memory targets are written back unchanged (the 6502's dummy
    /// write) before the new value; in accumulator mode the target is A and the bus is untouched.
    pub fn rmw<'a, 'b, B: Bus>(
        self,
        m: &mut MachineBuffer<'a, 'b, B>,
        f: impl FnOnce(&mut MachineBuffer<'a, 'b, B>, u8) -> u8,
    ) {
        match self {
            Self::Memory { addr, .. } => {
                let old = self.read(m);
                m.bus_mut().write(addr, old); // Dummy Write

                let new = f(m, old);
                m.bus_mut().write(addr, new);
            }
            Self::Accumulator => {
                let new = f(m, m.cpu().accumulator());
                m.cpu_mut().set_accumulator(new);
            }
            _ => panic!("this mode has no read-modify-write operand"),
        }
    }

    /// Little-endian pointer in page 0; the high byte wraps within page 0.
    fn peek_zero_page16<B: Bus>(bus: &B, ptr: u8) -> u16 {
        u16::from_le_bytes([
            bus.peek(u16::from(ptr)),
            bus.peek(u16::from(ptr.wrapping_add(1))),
        ])
    }

    /// Turns an addressing mode into the address it targets. Pure: only `peek`s.
    pub fn resolve<B: Bus>(state: &CpuState, mode: AddressingMode, bus: &B) -> Self {
        let arg = state.pc.wrapping_add(1);
        let register = |r: CpuRegister| match r {
            CpuRegister::X => state.x,
            CpuRegister::Y => state.y,
        };

        match mode {
            AddressingMode::Implicit => Self::None,
            AddressingMode::Accumulator => Self::Accumulator,
            AddressingMode::Immediate => Self::Immediate(arg),
            AddressingMode::ZeroPage => Self::at(u16::from(bus.peek(arg))),
            AddressingMode::ZeroPageIndexed(r) => {
                Self::at(u16::from(bus.peek(arg).wrapping_add(register(r))))
            }
            AddressingMode::Absolute => Self::at(bus.peek16(arg)),
            AddressingMode::AbsoluteIndexed(r) => Self::indexed(bus.peek16(arg), register(r)),
            AddressingMode::IndirectX => {
                let ptr = bus.peek(arg).wrapping_add(state.x);
                Self::at(Self::peek_zero_page16(bus, ptr))
            }
            AddressingMode::IndirectY => {
                let base = Self::peek_zero_page16(bus, bus.peek(arg));
                Self::indexed(base, state.y)
            }
            AddressingMode::Indirect => {
                // JMP ($xxFF) bug: the high byte comes from the start of the same page.
                let ptr = bus.peek16(arg);
                let hi = (ptr & 0xFF00) | (ptr.wrapping_add(1) & 0x00FF);
                Self::at(u16::from_le_bytes([bus.peek(ptr), bus.peek(hi)]))
            }
            AddressingMode::Relative => {
                let next = state.pc.wrapping_add(2);
                let target = next.wrapping_add(bus.peek(arg) as i8 as u16);
                Self::Branch {
                    target,
                    page_crossed: crossed(next, target),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cpu::test_support::{MockBus, state_at};

    fn resolved(mode: AddressingMode, state: &CpuState, operand: &[u8]) -> Operand {
        let mut bus = MockBus::new();
        bus.load(state.pc.wrapping_add(1), operand);
        Operand::resolve(state, mode, &bus)
    }

    #[test]
    fn resolves_zero_page_indexing_wrapping_in_page_zero() {
        let state = CpuState {
            pc: 0x200,
            x: 1,
            ..Default::default()
        };
        let op = resolved(
            AddressingMode::ZeroPageIndexed(CpuRegister::X),
            &state,
            &[0xFF],
        );
        assert_eq!(op.addr(), 0x0000);
        assert!(!op.page_crossed());
    }

    #[test]
    fn resolves_absolute_little_endian() {
        let op = resolved(AddressingMode::Absolute, &state_at(0x200), &[0x34, 0x12]);
        assert_eq!(op.addr(), 0x1234);
    }

    #[test]
    fn resolves_absolute_indexed_without_crossing() {
        let state = CpuState {
            pc: 0x200,
            x: 5,
            ..Default::default()
        };
        let mode = AddressingMode::AbsoluteIndexed(CpuRegister::X);
        let op = resolved(mode, &state, &[0xF0, 0x12]);
        assert_eq!(op.addr(), 0x12F5);
        assert!(!op.page_crossed());
    }

    #[test]
    fn resolves_absolute_indexed_crossing_a_page_with_dummy_address() {
        let state = CpuState {
            pc: 0x200,
            x: 0x20,
            ..Default::default()
        };
        let mode = AddressingMode::AbsoluteIndexed(CpuRegister::X);
        let op = resolved(mode, &state, &[0xF0, 0x12]);
        assert_eq!(op.addr(), 0x1310);
        assert!(op.page_crossed());
        assert_eq!(op.dummy(), Some(0x1210));
    }

    #[test]
    fn resolves_indirect_x_with_pointer_wrapping_in_page_zero() {
        let state = CpuState {
            pc: 0x200,
            x: 1,
            ..Default::default()
        };
        let mut bus = MockBus::new();
        bus.load(0x201, &[0xFE]);
        bus.load(0x00FF, &[0x34]);
        bus.load(0x0000, &[0x12]);
        assert_eq!(
            Operand::resolve(&state, AddressingMode::IndirectX, &bus).addr(),
            0x1234
        );
    }

    #[test]
    fn resolves_indirect_y_crossing_a_page() {
        let state = CpuState {
            pc: 0x200,
            y: 0x20,
            ..Default::default()
        };
        let mut bus = MockBus::new();
        bus.load(0x201, &[0x10]);
        bus.load(0x0010, &[0xF0, 0x12]);
        let op = Operand::resolve(&state, AddressingMode::IndirectY, &bus);
        assert_eq!(op.addr(), 0x1310);
        assert!(op.page_crossed());
        assert_eq!(op.dummy(), Some(0x1210));
    }

    #[test]
    fn resolves_indirect_with_the_page_boundary_bug() {
        let mut bus = MockBus::new();
        bus.load(0x201, &[0xFF, 0x12]);
        bus.load(0x12FF, &[0x34]);
        bus.load(0x1200, &[0x56]);
        bus.load(0x1300, &[0x99]);
        let op = Operand::resolve(&state_at(0x200), AddressingMode::Indirect, &bus);
        assert_eq!(op.addr(), 0x5634);
    }

    #[test]
    fn resolves_relative_offsets_and_page_crossing() {
        let cases = [
            (0x2000, 0x10, 0x2012, false),
            (0x2000, 0xFE, 0x2000, false),
            (0x20FD, 0x10, 0x210F, true),
            (0x2100, 0xF0, 0x20F2, true),
        ];
        for (pc, offset, target, cross) in cases {
            let op = resolved(AddressingMode::Relative, &state_at(pc), &[offset]);
            assert_eq!(op.addr(), target, "pc {pc:#X} offset {offset:#X}");
            assert_eq!(op.page_crossed(), cross, "pc {pc:#X} offset {offset:#X}");
        }
    }
}
