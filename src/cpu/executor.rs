use std::ops::Add;

use crate::{
    bus::{Bus, Effect, Effects},
    cpu::{
        AddressingMode, CpuRegister, CpuState, Cycles, InstructionLength, StepResult,
        instructions::{Instruction, Opcode, Operand},
    },
};

/// Read family: resolve the operand, read it, then apply `op` to a copy of the state.
pub fn read_op<B: Bus>(
    instruction: Instruction,
    state: &CpuState,
    bus: &B,
    op: impl FnOnce(&mut CpuState, u8),
) -> StepResult {
    let mode = instruction.mode;
    let operand = Operand::resolve(state, mode, bus);
    let addr = operand.addr.expect("read modes always have an address");

    let mut effects = Effects::new();

    // Immediate operands are fetched with the instruction, not data accesses.
    if mode != AddressingMode::Immediate {
        if let Some(dummy) = operand.dummy.filter(|_| operand.page_crossed) {
            effects.push(Effect::Read { addr: dummy });
        }
        effects.push(Effect::Read { addr });
    }

    let mut next = *state;

    next.add_pc(u16::from(InstructionLength::from(mode).get()));

    op(&mut next, bus.peek(addr));

    let cycles = Cycles::try_from(mode)
        .expect("read modes always have a base cycle count")
        .add(operand.page_crossed as u8);

    StepResult::new(next)
        .with_effects(effects)
        .with_cycles(cycles)
        .build()
}

pub fn execute<B: Bus>(instruction: Instruction, state: &CpuState, bus: &B) -> StepResult {
    match instruction.opcode {
        Opcode::LDA => read_op(instruction, state, bus, |s, v| {
            s.set_accumulator(v).set_nz(v);
        }),
        Opcode::LDX => read_op(instruction, state, bus, |s, v| {
            s.set_register(CpuRegister::X, v).set_nz(v);
        }),
        Opcode::LDY => read_op(instruction, state, bus, |s, v| {
            s.set_register(CpuRegister::Y, v).set_nz(v);
        }),
        other => todo!("executor for {other:?}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cpu::CpuFlag;

    struct MockBus(Vec<u8>);

    impl MockBus {
        fn new() -> Self {
            Self(vec![0; 0x10000])
        }

        fn load(&mut self, addr: u16, bytes: &[u8]) {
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

    fn state_at(pc: u16) -> CpuState {
        CpuState {
            pc,
            ..Default::default()
        }
    }

    /// Loads `bytes` at `state.pc` and executes the instruction they decode to.
    fn run(bytes: &[u8], state: &CpuState, bus: &mut MockBus) -> StepResult {
        bus.load(state.pc, bytes);
        execute(Instruction::try_from(bytes[0]).unwrap(), state, bus)
    }

    fn effects(result: &StepResult) -> Vec<Effect> {
        result.effects().iter().copied().collect()
    }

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
        assert_eq!(op.addr, Some(0x0000));
        assert!(!op.page_crossed);
    }

    #[test]
    fn resolves_absolute_little_endian() {
        let op = resolved(AddressingMode::Absolute, &state_at(0x200), &[0x34, 0x12]);
        assert_eq!(op.addr, Some(0x1234));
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
        assert_eq!(op.addr, Some(0x12F5));
        assert!(!op.page_crossed);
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
        assert_eq!(op.addr, Some(0x1310));
        assert!(op.page_crossed);
        assert_eq!(op.dummy, Some(0x1210));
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
            Operand::resolve(&state, AddressingMode::IndirectX, &bus).addr,
            Some(0x1234)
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
        assert_eq!(op.addr, Some(0x1310));
        assert!(op.page_crossed);
        assert_eq!(op.dummy, Some(0x1210));
    }

    #[test]
    fn resolves_indirect_with_the_page_boundary_bug() {
        let mut bus = MockBus::new();
        bus.load(0x201, &[0xFF, 0x12]);
        bus.load(0x12FF, &[0x34]);
        bus.load(0x1200, &[0x56]);
        bus.load(0x1300, &[0x99]);
        let op = Operand::resolve(&state_at(0x200), AddressingMode::Indirect, &bus);
        assert_eq!(op.addr, Some(0x5634));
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
            assert_eq!(op.addr, Some(target), "pc {pc:#X} offset {offset:#X}");
            assert_eq!(op.page_crossed, cross, "pc {pc:#X} offset {offset:#X}");
        }
    }

    #[test]
    fn lda_immediate_sets_register_flags_pc_and_cycles() {
        let mut bus = MockBus::new();
        let result = run(&[0xA9, 0x80], &state_at(0x200), &mut bus);
        let state = result.state();
        assert_eq!(state.accumulator, 0x80);
        assert!(state.flags.get_flag(CpuFlag::Negative));
        assert!(!state.flags.get_flag(CpuFlag::Zero));
        assert_eq!(state.pc, 0x202);
        assert_eq!(result.cycles().get(), 2);
        assert!(effects(&result).is_empty());
    }

    #[test]
    fn lda_zero_sets_zero_and_clears_negative() {
        let mut bus = MockBus::new();
        let mut before = state_at(0x200);
        before.accumulator = 0x55;
        before.flags.set_flag(CpuFlag::Negative, true);
        let result = run(&[0xA9, 0x00], &before, &mut bus);
        assert_eq!(result.state().accumulator, 0);
        assert!(result.state().flags.get_flag(CpuFlag::Zero));
        assert!(!result.state().flags.get_flag(CpuFlag::Negative));
    }

    #[test]
    fn ldx_and_ldy_write_only_their_register() {
        let mut bus = MockBus::new();
        let mut before = state_at(0x200);
        before.accumulator = 0x55;
        let ldx = run(&[0xA2, 0x07], &before, &mut bus);
        assert_eq!((ldx.state().x, ldx.state().y), (7, 0));
        assert_eq!(ldx.state().accumulator, 0x55);
        let ldy = run(&[0xA0, 0x09], &before, &mut bus);
        assert_eq!((ldy.state().x, ldy.state().y), (0, 9));
        assert_eq!(ldy.state().accumulator, 0x55);
    }

    #[test]
    fn lda_cycles_per_mode_without_page_cross() {
        let cases: [(&[u8], u8); 6] = [
            (&[0xA5, 0x10], 3),       // zp
            (&[0xB5, 0x10], 4),       // zp,X
            (&[0xAD, 0x00, 0x30], 4), // abs
            (&[0xBD, 0x00, 0x30], 4), // abs,X
            (&[0xA1, 0x10], 6),       // (zp,X)
            (&[0xB1, 0x10], 5),       // (zp),Y
        ];
        for (bytes, cycles) in cases {
            let mut bus = MockBus::new();
            let result = run(bytes, &state_at(0x200), &mut bus);
            assert_eq!(result.cycles().get(), cycles, "opcode {:#X}", bytes[0]);
        }
    }

    #[test]
    fn lda_absolute_x_page_cross_adds_a_cycle_and_records_the_dummy_read() {
        let mut bus = MockBus::new();
        bus.load(0x1310, &[0x42]);
        let mut before = state_at(0x200);
        before.x = 0x20;
        let result = run(&[0xBD, 0xF0, 0x12], &before, &mut bus);
        assert_eq!(result.state().accumulator, 0x42);
        assert_eq!(result.cycles().get(), 5);
        assert_eq!(
            effects(&result),
            [Effect::Read { addr: 0x1210 }, Effect::Read { addr: 0x1310 }]
        );
    }

    #[test]
    fn lda_absolute_x_without_cross_records_one_read() {
        let mut bus = MockBus::new();
        let mut before = state_at(0x200);
        before.x = 5;
        let result = run(&[0xBD, 0xF0, 0x12], &before, &mut bus);
        assert_eq!(result.cycles().get(), 4);
        assert_eq!(effects(&result), [Effect::Read { addr: 0x12F5 }]);
    }

    #[test]
    fn lda_indirect_y_page_cross_adds_a_cycle_and_reads_the_target() {
        let mut bus = MockBus::new();
        bus.load(0x0010, &[0xF0, 0x12]);
        bus.load(0x1310, &[0x42]);
        let mut before = state_at(0x200);
        before.y = 0x20;
        let result = run(&[0xB1, 0x10], &before, &mut bus);
        assert_eq!(result.state().accumulator, 0x42);
        assert_eq!(result.cycles().get(), 6);
    }

    #[test]
    fn dispatcher_routes_loads_from_decoded_opcodes() {
        let mut bus = MockBus::new();
        bus.load(0x0015, &[0x11]);
        bus.load(0x3005, &[0x22]);
        bus.load(0x3000, &[0x33]);
        let mut before = state_at(0x200);
        before.x = 5;
        before.y = 5;
        assert_eq!(
            run(&[0xB5, 0x10], &before, &mut bus).state().accumulator,
            0x11
        );
        assert_eq!(run(&[0xBE, 0x00, 0x30], &before, &mut bus).state().x, 0x22);
        assert_eq!(run(&[0xAC, 0x00, 0x30], &before, &mut bus).state().y, 0x33);
    }
}
