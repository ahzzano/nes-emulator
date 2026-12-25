/// Instruction Reference can be found here: https://www.nesdev.org/wiki/Instruction_reference
///
use std::ops::{Add, Sub};

use crate::{
    bus::{Bus, Effects},
    cpu::{
        AddressingMode, CpuRegister, CpuState, Cycles, InstructionLength, StepResult,
        instructions::{Instruction, Opcode, Operand},
    },
};

/// Consumes one operand byte read from memory or the instruction stream (ADC, AND, LDA).
/// Updates registers and flags on the state copy; nothing is written back to memory.
type OperandFn = fn(&mut CpuState, u8) -> &mut CpuState;
/// Works on registers only, with no operand and no bus access (TAX, INX, CLC).
type RegisterFn = fn(&mut CpuState) -> &mut CpuState;
/// Read-modify-write: receives the current value and returns the new one to write back
/// (ASL, INC, ROR). Flags are set on the state copy by the function itself.
type TransformFn = fn(&mut CpuState, u8) -> u8;
/// Supplies the byte to write to the target address (STA, STX, STY). Never reads the target.
type SourceFn = fn(&CpuState) -> u8;

enum Family {
    Read(OperandFn),
    Store(SourceFn),
    Rmw(TransformFn),
    Implied(RegisterFn),
}

impl Family {
    pub fn run<B: Bus>(self, instr: Instruction, state: &CpuState, bus: &B) -> StepResult {
        match self {
            Family::Read(op) => read_op(instr, state, bus, op),
            Family::Store(op) => store_op(instr, state, bus, op),
            Family::Rmw(op) => rmw_op(instr, state, bus, op),
            Family::Implied(op) => implied_op(instr, state, op),
        }
    }

    /// Cycles of an instruction in this family before any page-cross penalty.
    /// The error is the mode the family has no timing for.
    pub fn base_cycles(&self, mode: AddressingMode) -> Result<Cycles, AddressingMode> {
        match self {
            Family::Read(_) => Cycles::try_from(mode),
            // Indexed stores always spend the fixup cycle, so there is no penalty on top.
            Family::Store(_) => match mode {
                AddressingMode::ZeroPage => Ok(Cycles(3)),
                AddressingMode::ZeroPageIndexed(_) | AddressingMode::Absolute => Ok(Cycles(4)),
                AddressingMode::AbsoluteIndexed(_) => Ok(Cycles(5)),
                AddressingMode::IndirectX | AddressingMode::IndirectY => Ok(Cycles(6)),
                _ => Err(mode),
            },
            // Indexed RMW always spends the fixup cycle too, so there is no penalty on top.
            Family::Rmw(_) => match mode {
                AddressingMode::Accumulator => Ok(Cycles(2)),
                AddressingMode::ZeroPage => Ok(Cycles(5)),
                AddressingMode::ZeroPageIndexed(_) | AddressingMode::Absolute => Ok(Cycles(6)),
                AddressingMode::AbsoluteIndexed(_) => Ok(Cycles(7)),
                _ => Err(mode),
            },
            Family::Implied(_) => match mode {
                AddressingMode::Implicit => Ok(Cycles(2)),
                _ => Err(mode),
            },
        }
    }
}

/// Implied family: no operand and no bus access, only a change to a copy of the state.
fn implied_op(instruction: Instruction, state: &CpuState, op: RegisterFn) -> StepResult {
    let mode = instruction.mode;
    let mut next = *state;
    next.add_pc(u16::from(InstructionLength::from(mode).get()));
    op(&mut next);

    let cycles = Family::Implied(op)
        .base_cycles(mode)
        .expect("implied modes always have a base cycle count");

    StepResult::new(next).with_cycles(cycles).build()
}

fn store_op<B: Bus>(
    instruction: Instruction,
    state: &CpuState,
    bus: &B,
    op: SourceFn,
) -> StepResult {
    let mode = instruction.mode;
    let operand = Operand::resolve(state, mode, bus);
    let addr = operand.addr.expect("write modes always have an address");

    let mut effects = Effects::new();

    // Unlike reads, the CPU always does the dummy read in indexed modes: it cannot
    // know yet whether the high byte needs fixing. A store never reads its target.
    if let Some(dummy) = operand.dummy {
        effects.dummy(dummy);
    }

    let mut next = *state;
    next.add_pc(u16::from(InstructionLength::from(mode).get()));
    let value = op(&next);

    let cycles = Family::Store(op)
        .base_cycles(mode)
        .expect("write modes always have a base cycle count");

    effects.write(addr, value);

    StepResult::new(next)
        .with_effects(effects)
        .with_cycles(cycles)
        .build()
}

/// Read-modify-write family: `op` sets flags on the copy of the state and returns the new value.
/// Memory targets are read, written back unchanged (the 6502's dummy write), then written again.
fn rmw_op<B: Bus>(
    instruction: Instruction,
    state: &CpuState,
    bus: &B,
    op: TransformFn,
) -> StepResult {
    let mode = instruction.mode;
    let operand = Operand::resolve(state, mode, bus);

    let mut next = *state;
    next.add_pc(u16::from(InstructionLength::from(mode).get()));

    let mut effects = Effects::new();
    match operand.addr {
        None => {
            let result = op(&mut next, state.accumulator());
            next.set_accumulator(result);
        }
        Some(addr) => {
            // Indexed modes always do the dummy read: the high byte is fixed up after it.
            if let Some(dummy) = operand.dummy {
                effects.dummy(dummy);
            }
            effects.read(addr);
            let old = bus.peek(addr);
            effects.write(addr, old);
            effects.write(addr, op(&mut next, old));
        }
    }

    let cycles = Family::Rmw(op)
        .base_cycles(mode)
        .expect("rmw modes always have a base cycle count");

    StepResult::new(next)
        .with_effects(effects)
        .with_cycles(cycles)
        .build()
}

/// Read family: resolve the operand, read it, then apply `op` to a copy of the state.
fn read_op<B: Bus>(
    instruction: Instruction,
    state: &CpuState,
    bus: &B,
    op: OperandFn,
) -> StepResult {
    let mode = instruction.mode;
    let operand = Operand::resolve(state, mode, bus);
    let addr = operand.addr.expect("read modes always have an address");

    let mut effects = Effects::new();

    // Immediate operands are fetched with the instruction, not data accesses.
    if mode != AddressingMode::Immediate {
        if let Some(dummy) = operand.dummy.filter(|_| operand.page_crossed) {
            effects.dummy(dummy);
        }
        effects.read(addr);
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

pub fn execute<B: Bus>(instr: Instruction, state: &CpuState, bus: &B) -> StepResult {
    match instr.opcode {
        Opcode::LDA => Family::Read(|s, v| s.set_accumulator(v).set_nz(v)),
        Opcode::LDX => Family::Read(|s, v| s.set_register(CpuRegister::X, v).set_nz(v)),
        Opcode::LDY => Family::Read(|s, v| s.set_register(CpuRegister::Y, v).set_nz(v)),
        Opcode::STX => Family::Store(|s| s.register(CpuRegister::X)),
        Opcode::STY => Family::Store(|s| s.register(CpuRegister::Y)),
        Opcode::STA => Family::Store(|s| s.accumulator()),
        Opcode::TAX => Family::Implied(|s| {
            let a = s.accumulator();
            s.set_register(CpuRegister::X, a).set_nz(a)
        }),
        Opcode::TAY => Family::Implied(|s| {
            let a = s.accumulator();
            s.set_register(CpuRegister::Y, a).set_nz(a)
        }),
        Opcode::TXA => Family::Implied(|s| {
            let x = s.register(CpuRegister::X);
            s.set_accumulator(x).set_nz(x)
        }),
        Opcode::TYA => Family::Implied(|s| {
            let y = s.register(CpuRegister::Y);
            s.set_accumulator(y).set_nz(y)
        }),
        Opcode::AND => Family::Read(|s, v| {
            let result = s.accumulator() & v;
            s.set_accumulator(result).set_nz(result)
        }),
        Opcode::ORA => Family::Read(|s, v| {
            let result = s.accumulator() | v;
            s.set_accumulator(result).set_nz(result)
        }),
        Opcode::EOR => Family::Read(|s, v| {
            let result = s.accumulator() ^ v;
            s.set_accumulator(result).set_nz(result)
        }),
        Opcode::ADC => Family::Read(|s, v| {
            s.set_accumulator(
                s.accumulator()
                    .add(v)
                    .add(s.flag(super::CpuFlag::Carry) as u8),
            )
        }),
        Opcode::SBC => Family::Read(|s, v| {
            s.set_accumulator(
                s.accumulator()
                    .sub(v)
                    .sub(!s.flag(super::CpuFlag::Carry) as u8),
            )
        }),
        Opcode::INC => Family::Rmw(|_, v| v.wrapping_add(1)),
        Opcode::DEC => Family::Rmw(|_, v| v.wrapping_sub(1)),
        Opcode::INX => Family::Implied(|s| s.set_register(CpuRegister::X, s.x.add(1))),
        Opcode::DEX => Family::Implied(|s| s.set_register(CpuRegister::X, s.x.sub(1))),
        Opcode::INY => Family::Implied(|s| s.set_register(CpuRegister::Y, s.y.add(1))),
        Opcode::DEY => Family::Implied(|s| s.set_register(CpuRegister::Y, s.y.sub(1))),
        other => todo!("executor for {other:?}"),
    }
    .run(instr, state, bus)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bus::Effect;
    use crate::cpu::CpuFlag;

    #[test]
    fn store_base_cycles_include_the_indexed_fixup() {
        let store = Family::Store(|s| s.accumulator());
        let cycles = |mode| store.base_cycles(mode).unwrap().get();
        assert_eq!(cycles(AddressingMode::ZeroPage), 3);
        assert_eq!(cycles(AddressingMode::Absolute), 4);
        assert_eq!(cycles(AddressingMode::ZeroPageIndexed(CpuRegister::X)), 4);
        assert_eq!(cycles(AddressingMode::AbsoluteIndexed(CpuRegister::X)), 5);
        assert_eq!(cycles(AddressingMode::IndirectX), 6);
        assert_eq!(cycles(AddressingMode::IndirectY), 6);
        assert_eq!(
            store.base_cycles(AddressingMode::Immediate).unwrap_err(),
            AddressingMode::Immediate
        );
    }

    #[test]
    fn rmw_base_cycles_include_the_indexed_fixup() {
        let rmw = Family::Rmw(|_, v| v);
        let cycles = |mode| rmw.base_cycles(mode).unwrap().get();
        assert_eq!(cycles(AddressingMode::Accumulator), 2);
        assert_eq!(cycles(AddressingMode::ZeroPage), 5);
        assert_eq!(cycles(AddressingMode::ZeroPageIndexed(CpuRegister::X)), 6);
        assert_eq!(cycles(AddressingMode::Absolute), 6);
        assert_eq!(cycles(AddressingMode::AbsoluteIndexed(CpuRegister::X)), 7);
        assert_eq!(
            rmw.base_cycles(AddressingMode::IndirectX).unwrap_err(),
            AddressingMode::IndirectX
        );
    }

    fn rmw(opcode: u8, state: &CpuState, bus: &MockBus) -> StepResult {
        // Increment, setting Z.
        Family::Rmw(|s, v| {
            let r = v.wrapping_add(1);
            s.set_nz(r);
            r
        })
        .run(Instruction::try_from(opcode).unwrap(), state, bus)
    }

    #[test]
    fn rmw_memory_writes_the_old_value_back_then_the_new_one() {
        let mut bus = MockBus::new();
        bus.load(0x200, &[0x0E, 0x00, 0x30]); // ASL abs, decoded only for its mode
        bus.load(0x3000, &[0xFF]);

        let result = rmw(0x0E, &state_at(0x200), &bus);

        assert_eq!(
            effects(&result),
            vec![
                Effect::Read { addr: 0x3000 },
                Effect::Write {
                    addr: 0x3000,
                    value: 0xFF
                },
                Effect::Write {
                    addr: 0x3000,
                    value: 0x00
                }
            ]
        );
        assert!(result.state().flags.get_flag(CpuFlag::Zero));
        assert_eq!(result.state().pc, 0x203);
        assert_eq!(result.cycles().get(), 6);
    }

    #[test]
    fn rmw_absolute_x_does_the_dummy_read_and_takes_seven_cycles() {
        let mut bus = MockBus::new();
        bus.load(0x200, &[0x1E, 0xFF, 0x30]); // ASL abs,X
        let mut state = state_at(0x200);
        state.x = 1;

        let result = rmw(0x1E, &state, &bus);

        assert_eq!(effects(&result).len(), 4);
        assert_eq!(effects(&result)[0], Effect::Read { addr: 0x3000 });
        assert_eq!(result.cycles().get(), 7);
    }

    #[test]
    fn rmw_accumulator_updates_the_register_with_no_bus_effects() {
        let mut state = state_at(0x200);
        state.accumulator = 0x41;

        let result = rmw(0x0A, &state, &MockBus::new()); // ASL A

        assert_eq!(result.state().accumulator, 0x42);
        assert!(effects(&result).is_empty());
        assert_eq!(result.state().pc, 0x201);
        assert_eq!(result.cycles().get(), 2);
    }

    #[test]
    fn read_base_cycles_exclude_the_page_cross_penalty() {
        let read = Family::Read(|s, _| s);
        let cycles = |mode| read.base_cycles(mode).unwrap().get();
        assert_eq!(cycles(AddressingMode::Immediate), 2);
        assert_eq!(cycles(AddressingMode::AbsoluteIndexed(CpuRegister::Y)), 4);
        assert_eq!(cycles(AddressingMode::IndirectY), 5);
        assert_eq!(cycles(AddressingMode::IndirectX), 6);
    }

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

    fn store(opcode: u8, state: &CpuState, bus: &MockBus) -> StepResult {
        Family::Store(|s| s.accumulator()).run(Instruction::try_from(opcode).unwrap(), state, bus)
    }

    #[test]
    fn sta_absolute_writes_the_accumulator_and_advances_pc() {
        let state = CpuState {
            pc: 0x200,
            accumulator: 0x42,
            ..Default::default()
        };
        let mut bus = MockBus::new();
        bus.load(0x200, &[0x8D, 0x00, 0x30]);

        let result = store(0x8D, &state, &bus);

        assert_eq!(
            effects(&result),
            vec![Effect::Write {
                addr: 0x3000,
                value: 0x42
            }]
        );
        assert_eq!(result.state().pc, 0x203);
        assert_eq!(result.cycles().get(), 4);
    }

    #[test]
    fn sta_absolute_x_always_does_the_dummy_read_and_never_adds_a_cycle() {
        let mut bus = MockBus::new();
        bus.load(0x200, &[0x9D, 0xFF, 0x30]);
        for (x, dummy, addr) in [(0x01, 0x3000, 0x3100), (0x00, 0x30FF, 0x30FF)] {
            let state = CpuState {
                pc: 0x200,
                x,
                accumulator: 0x07,
                ..Default::default()
            };

            let result = store(0x9D, &state, &bus);

            assert_eq!(
                effects(&result),
                vec![
                    Effect::Read { addr: dummy },
                    Effect::Write { addr, value: 0x07 }
                ]
            );
            assert_eq!(result.cycles().get(), 5);
        }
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
    fn transfers_copy_the_register_set_nz_and_take_two_cycles() {
        // (opcode, source, destination)
        type Set = fn(&mut CpuState, u8);
        type Get = fn(&CpuState) -> u8;
        let cases: [(u8, Set, Get); 4] = [
            (0xAA, |s, v| s.accumulator = v, |s| s.x), // TAX
            (0xA8, |s, v| s.accumulator = v, |s| s.y), // TAY
            (0x8A, |s, v| s.x = v, |s| s.accumulator), // TXA
            (0x98, |s, v| s.y = v, |s| s.accumulator), // TYA
        ];
        for (opcode, set_source, destination) in cases {
            for (value, zero, negative) in [
                (0x00, true, false),
                (0x80, false, true),
                (0x42, false, false),
            ] {
                let mut bus = MockBus::new();
                let mut before = state_at(0x200);
                set_source(&mut before, value);
                before.flags.set_flag(CpuFlag::Carry, true);

                let result = run(&[opcode], &before, &mut bus);
                let after = result.state();

                assert_eq!(destination(after), value, "opcode {opcode:#04X}");
                assert_eq!(after.flags.get_flag(CpuFlag::Zero), zero);
                assert_eq!(after.flags.get_flag(CpuFlag::Negative), negative);
                assert!(
                    after.flags.get_flag(CpuFlag::Carry),
                    "transfers leave C alone"
                );
                assert_eq!(after.pc, 0x201);
                assert_eq!(result.cycles().get(), 2);
                assert!(effects(&result).is_empty());
            }
        }
    }

    #[test]
    fn and_ora_eor_combine_with_the_accumulator_and_set_only_nz() {
        // (opcode, accumulator, operand, result, zero, negative)
        let cases = [
            (0x29, 0xF0, 0x3C, 0x30, false, false), // AND #imm
            (0x29, 0xF0, 0x0F, 0x00, true, false),  // AND -> zero
            (0x09, 0xF0, 0x0F, 0xFF, false, true),  // ORA #imm -> negative
            (0x49, 0xFF, 0xFF, 0x00, true, false),  // EOR #imm -> zero
            (0x49, 0x0F, 0xFF, 0xF0, false, true),  // EOR -> negative
        ];
        for (opcode, accumulator, operand, result, zero, negative) in cases {
            let mut bus = MockBus::new();
            let mut before = state_at(0x200);
            before.accumulator = accumulator;
            before.flags.set_flag(CpuFlag::Carry, true);
            before.flags.set_flag(CpuFlag::Overflow, true);

            let step = run(&[opcode, operand], &before, &mut bus);
            let after = step.state();

            assert_eq!(after.accumulator, result, "opcode {opcode:#04X}");
            assert_eq!(after.flags.get_flag(CpuFlag::Zero), zero);
            assert_eq!(after.flags.get_flag(CpuFlag::Negative), negative);
            assert!(after.flags.get_flag(CpuFlag::Carry));
            assert!(after.flags.get_flag(CpuFlag::Overflow));
            assert_eq!(after.pc, 0x202);
            assert_eq!(step.cycles().get(), 2);
        }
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
