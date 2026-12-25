/// Instruction Reference can be found here: https://www.nesdev.org/wiki/Instruction_reference
///
use std::ops::Add;

use crate::{
    bus::{Bus, BusBuffer, Effects},
    cpu::{
        AddressingMode, CpuFlag, CpuRegister, CpuState, InstructionLength, StepResult,
        instructions::{Instruction, Opcode, Operand},
    },
};

/// The CPU state copy and the bus buffer an instruction works on. Two lifetimes: the
/// buffer holds a borrow of the bus (`'b`) that outlives this short `&mut` (`'a`).
pub struct MachineBuffer<'a, 'b, B: Bus>(
    &'a mut CpuState,
    &'a mut BusBuffer<'b, B>,
    Operand,
    AddressingMode,
);

impl<'a, 'b, B: Bus> MachineBuffer<'a, 'b, B> {
    pub fn new(
        state: &'a mut CpuState,
        bus: &'a mut BusBuffer<'b, B>,
        operand: Operand,
        mode: AddressingMode,
    ) -> Self {
        Self(state, bus, operand, mode)
    }

    // Operand Related Functions

    /// Reads the instruction's operand. Immediate operands are fetched with the
    /// instruction, not data accesses, so they are not recorded.
    pub fn operand_read(&mut self) -> u8 {
        let addr = self.2.addr.expect("this mode always has an address");
        if self.3 == AddressingMode::Immediate {
            self.bus_peek(addr)
        } else {
            self.bus_read(addr)
        }
    }

    /// Writes to the instruction's target address.
    pub fn operand_write(&mut self, value: u8) {
        let addr = self.2.addr.expect("this mode always has an address");
        self.bus_write(addr, value);
    }

    /// Read-modify-write on the operand: `f(machine, old) -> new`. Memory targets are written
    /// back unchanged (the 6502's dummy write) before the new value; with no address (accumulator
    /// mode) the target is A and the bus is untouched.
    pub fn operand_rmw(&mut self, f: impl FnOnce(&mut Self, u8) -> u8) {
        if self.2.addr.is_some() {
            let old = self.operand_read();
            let new = f(self, old);
            self.operand_write(old);
            self.operand_write(new);
        } else {
            let old = self.cpu_accumulator();
            let new = f(self, old);
            self.cpu_set_accumulator(new);
        }
    }

    /// The state as the instruction has left it so far.
    pub fn cpu_state(&self) -> CpuState {
        *self.0
    }

    // Bus Related Functions

    /// Side-effect-free read that is not recorded (opcode/operand fetches).
    pub fn bus_peek(&self, addr: u16) -> u8 {
        self.1.peek(addr)
    }

    /// Peeks the value now and records the real read for `store` to replay.
    pub fn bus_read(&mut self, addr: u16) -> u8 {
        self.1.read(addr)
    }

    /// Records a dummy read; it has side effects but its value is never used.
    pub fn bus_dummy(&mut self, addr: u16) {
        self.1.dummy(addr);
    }

    pub fn bus_write(&mut self, addr: u16, value: u8) {
        self.1.write(addr, value);
    }

    pub fn bus_effects(&self) -> Effects {
        self.1.effects()
    }

    // CPU State Related Functions

    pub fn cpu_accumulator(&self) -> u8 {
        self.0.accumulator()
    }

    pub fn cpu_register(&self, register: CpuRegister) -> u8 {
        self.0.register(register)
    }

    pub fn cpu_sp(&self) -> u8 {
        self.0.sp()
    }

    pub fn cpu_pc(&self) -> u16 {
        self.0.pc()
    }

    pub fn cpu_flag(&self, flag: CpuFlag) -> bool {
        self.0.flag(flag)
    }

    /// Status byte as pushed to the stack (see `CpuState::flags_for_push`).
    pub fn cpu_flags_for_push(&self, brk: bool) -> u8 {
        self.0.flags_for_push(brk)
    }

    pub fn cpu_set_accumulator(&mut self, value: u8) -> &mut Self {
        self.0.set_accumulator(value);
        self
    }

    pub fn cpu_set_register(&mut self, register: CpuRegister, value: u8) -> &mut Self {
        self.0.set_register(register, value);
        self
    }

    pub fn cpu_set_sp(&mut self, value: u8) -> &mut Self {
        self.0.set_sp(value);
        self
    }

    pub fn cpu_set_pc(&mut self, value: u16) -> &mut Self {
        self.0.set_pc(value);
        self
    }

    pub fn cpu_add_pc(&mut self, offset: u16) -> &mut Self {
        self.0.add_pc(offset);
        self
    }

    pub fn cpu_set_nz(&mut self, value: u8) -> &mut Self {
        self.0.set_nz(value);
        self
    }

    pub fn cpu_set_flag(&mut self, flag: CpuFlag, value: bool) -> &mut Self {
        self.0.set_flag(flag, value);
        self
    }

    /// Restores flags pulled from the stack (see `CpuState::restore_flags`).
    pub fn cpu_restore_flags(&mut self, value: u8) -> &mut Self {
        self.0.restore_flags(value);
        self
    }
}

/// What an instruction does to the machine. It reads and writes its own operand through
/// the `MachineBuffer` (`operand_read`, `operand_write`, `operand_rmw`); the family only
/// adds the dummy reads, cycles and the `StepResult`.
type Op<B> = fn(&mut MachineBuffer<'_, '_, B>);

/// How an instruction touches the bus; this fixes its timing and its memory effects.
#[derive(Clone, Copy)]
enum Family {
    /// Reads one operand byte, writes nothing to memory (ADC, AND, LDA).
    Read,
    /// Writes one byte to memory, never reads the target (STA, STX, STY).
    Store,
    /// Reads, then writes back the old and the new value (ASL, INC, ROR).
    Rmw,
    /// Registers only, no operand and no bus access (TAX, INX, CLC).
    Implied,
}

impl Family {
    pub fn run<B: Bus>(
        self,
        op: Op<B>,
        instr: Instruction,
        state: &CpuState,
        bus: &B,
    ) -> StepResult {
        let operand = Operand::resolve(state, instr.mode, bus);
        let mut next = *state;
        let mut bus = BusBuffer::new(bus);
        let mut machine = MachineBuffer::new(&mut next, &mut bus, operand, instr.mode);
        machine.cpu_add_pc(u16::from(InstructionLength::from(instr.mode).get()));

        match self {
            Family::Read => read_op(instr, operand, &mut machine, op),
            Family::Store | Family::Rmw => write_op(instr, operand, &mut machine, op),
            Family::Implied => implied_op(instr, &mut machine, op),
        }
    }
}

/// Implied family: no operand and no bus access, only a change to the state.
fn implied_op<B: Bus>(
    instruction: Instruction,
    machine: &mut MachineBuffer<B>,
    op: Op<B>,
) -> StepResult {
    op(machine);

    StepResult::new(machine.cpu_state())
        .with_cycles(instruction.cycles)
        .build()
}

/// Store and Rmw families: the CPU always does the dummy read in indexed modes, because it
/// cannot know yet whether the high byte needs fixing. The cycle count is the base count.
fn write_op<B: Bus>(
    instruction: Instruction,
    operand: Operand,
    machine: &mut MachineBuffer<B>,
    op: Op<B>,
) -> StepResult {
    if let Some(dummy) = operand.dummy {
        machine.bus_dummy(dummy);
    }

    op(machine);

    StepResult::new(machine.cpu_state())
        .with_effects(machine.bus_effects())
        .with_cycles(instruction.cycles)
        .build()
}

/// Read family: the dummy read only happens when the index crosses a page, which also costs
/// a cycle.
fn read_op<B: Bus>(
    instruction: Instruction,
    operand: Operand,
    machine: &mut MachineBuffer<B>,
    op: Op<B>,
) -> StepResult {
    if let Some(dummy) = operand.dummy.filter(|_| operand.page_crossed) {
        machine.bus_dummy(dummy);
    }

    op(machine);

    let cycles = instruction.cycles.add(operand.page_crossed as u8);

    StepResult::new(machine.cpu_state())
        .with_effects(machine.bus_effects())
        .with_cycles(cycles)
        .build()
}

/// A + v + C. The 2A03 has no decimal mode, so D is ignored. SBC is this with `!v`.
fn add_with_carry<B: Bus>(s: &mut MachineBuffer<B>, v: u8) {
    let a = s.cpu_accumulator();
    let sum = u16::from(a) + u16::from(v) + u16::from(s.cpu_flag(CpuFlag::Carry));
    let result = sum as u8;
    s.cpu_set_flag(CpuFlag::Carry, sum > 0xFF);
    // Overflow: both inputs share a sign that the result does not.
    s.cpu_set_flag(CpuFlag::Overflow, (a ^ result) & (v ^ result) & 0x80 != 0);
    s.cpu_set_accumulator(result).cpu_set_nz(result);
}

/// Computes `lhs - rhs` but keeps only flags: C when `lhs >= rhs`, Z and N from the
/// difference. Never touches V or any register.
fn compare<B: Bus>(s: &mut MachineBuffer<B>, lhs: u8, rhs: u8) {
    let diff = lhs.wrapping_sub(rhs);
    s.cpu_set_flag(CpuFlag::Carry, lhs >= rhs).cpu_set_nz(diff);
}

pub fn execute<B: Bus>(instr: Instruction, state: &CpuState, bus: &B) -> StepResult {
    let (family, op): (Family, Op<B>) = match instr.opcode {
        Opcode::LDA => (Family::Read, |m| {
            let v = m.operand_read();
            m.cpu_set_accumulator(v).cpu_set_nz(v);
        }),
        Opcode::LDX => (Family::Read, |m| {
            let v = m.operand_read();
            m.cpu_set_register(CpuRegister::X, v).cpu_set_nz(v);
        }),
        Opcode::LDY => (Family::Read, |m| {
            let v = m.operand_read();
            m.cpu_set_register(CpuRegister::Y, v).cpu_set_nz(v);
        }),
        Opcode::STX => (Family::Store, |m| {
            let v = m.cpu_register(CpuRegister::X);
            m.operand_write(v);
        }),
        Opcode::STY => (Family::Store, |m| {
            let v = m.cpu_register(CpuRegister::Y);
            m.operand_write(v);
        }),
        Opcode::STA => (Family::Store, |m| {
            let v = m.cpu_accumulator();
            m.operand_write(v);
        }),
        Opcode::TAX => (Family::Implied, |m| {
            let v = m.cpu_accumulator();
            m.cpu_set_register(CpuRegister::X, v).cpu_set_nz(v);
        }),
        Opcode::TAY => (Family::Implied, |m| {
            let v = m.cpu_accumulator();
            m.cpu_set_register(CpuRegister::Y, v).cpu_set_nz(v);
        }),
        Opcode::TXA => (Family::Implied, |m| {
            let v = m.cpu_register(CpuRegister::X);
            m.cpu_set_accumulator(v).cpu_set_nz(v);
        }),
        Opcode::TYA => (Family::Implied, |m| {
            let v = m.cpu_register(CpuRegister::Y);
            m.cpu_set_accumulator(v).cpu_set_nz(v);
        }),
        Opcode::AND => (Family::Read, |m| {
            let result = m.cpu_accumulator() & m.operand_read();
            m.cpu_set_accumulator(result).cpu_set_nz(result);
        }),
        Opcode::ORA => (Family::Read, |m| {
            let result = m.cpu_accumulator() | m.operand_read();
            m.cpu_set_accumulator(result).cpu_set_nz(result);
        }),
        Opcode::EOR => (Family::Read, |m| {
            let result = m.cpu_accumulator() ^ m.operand_read();
            m.cpu_set_accumulator(result).cpu_set_nz(result);
        }),
        Opcode::ADC => (Family::Read, |m| {
            let v = m.operand_read();
            add_with_carry(m, v);
        }),
        Opcode::SBC => (Family::Read, |m| {
            let v = m.operand_read();
            add_with_carry(m, !v);
        }),
        Opcode::CPX => (Family::Read, |m| {
            let v = m.operand_read();
            compare(m, m.cpu_register(CpuRegister::X), v);
        }),
        Opcode::CPY => (Family::Read, |m| {
            let v = m.operand_read();
            compare(m, m.cpu_register(CpuRegister::Y), v);
        }),
        Opcode::CMP => (Family::Read, |m| {
            let v = m.operand_read();
            compare(m, m.cpu_accumulator(), v);
        }),
        Opcode::INC => (Family::Rmw, |m| {
            m.operand_rmw(|m, v| {
                let r = v.wrapping_add(1);
                m.cpu_set_nz(r);
                r
            });
        }),
        Opcode::DEC => (Family::Rmw, |m| {
            m.operand_rmw(|m, v| {
                let r = v.wrapping_sub(1);
                m.cpu_set_nz(r);
                r
            });
        }),
        Opcode::INX => (Family::Implied, |m| {
            let r = m.cpu_register(CpuRegister::X).wrapping_add(1);
            m.cpu_set_register(CpuRegister::X, r).cpu_set_nz(r);
        }),
        Opcode::DEX => (Family::Implied, |m| {
            let r = m.cpu_register(CpuRegister::X).wrapping_sub(1);
            m.cpu_set_register(CpuRegister::X, r).cpu_set_nz(r);
        }),
        Opcode::INY => (Family::Implied, |m| {
            let r = m.cpu_register(CpuRegister::Y).wrapping_add(1);
            m.cpu_set_register(CpuRegister::Y, r).cpu_set_nz(r);
        }),
        Opcode::DEY => (Family::Implied, |m| {
            let r = m.cpu_register(CpuRegister::Y).wrapping_sub(1);
            m.cpu_set_register(CpuRegister::Y, r).cpu_set_nz(r);
        }),
        other => todo!("executor for {other:?}"),
    };
    family.run(op, instr, state, bus)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bus::Effect;
    use crate::cpu::{CpuFlag, RawOpcode};

    fn rmw(opcode: u8, state: &CpuState, bus: &MockBus) -> StepResult {
        // Increment, setting Z.
        Family::Rmw.run(
            |m| {
                m.operand_rmw(|m, v| {
                    let r = v.wrapping_add(1);
                    m.cpu_set_nz(r);
                    r
                })
            },
            Instruction::try_from(RawOpcode::from(opcode)).unwrap(),
            state,
            bus,
        )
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
        execute(
            Instruction::try_from(RawOpcode::from(bytes[0])).unwrap(),
            state,
            bus,
        )
    }

    fn effects(result: &StepResult) -> Vec<Effect> {
        result.effects().iter().copied().collect()
    }

    fn store(opcode: u8, state: &CpuState, bus: &MockBus) -> StepResult {
        Family::Store.run(
            |m| {
                let a = m.cpu_accumulator();
                m.operand_write(a);
            },
            Instruction::try_from(RawOpcode::from(opcode)).unwrap(),
            state,
            bus,
        )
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

    fn flag(r: &StepResult, f: CpuFlag) -> bool {
        r.state().flags.get_flag(f)
    }

    #[test]
    fn adc_and_sbc_set_result_carry_and_overflow() {
        // (opcode, A, operand, carry in, result, C, V, Z, N)
        let cases = [
            (0x69, 0x01, 0x01, false, 0x02, false, false, false, false),
            (0x69, 0xFF, 0x01, false, 0x00, true, false, true, false), // wrap
            (0x69, 0x01, 0x01, true, 0x03, false, false, false, false), // carry in
            (0x69, 0x50, 0x50, false, 0xA0, false, true, false, true), // +,+ -> -
            (0x69, 0x80, 0x80, false, 0x00, true, true, true, false),  // -,- -> +
            (0xE9, 0x05, 0x03, true, 0x02, true, false, false, false),
            (0xE9, 0x05, 0x03, false, 0x01, true, false, false, false), // borrow
            (0xE9, 0x00, 0x01, true, 0xFF, false, false, false, true),
            (0xE9, 0x50, 0xB0, true, 0xA0, false, true, false, true),
        ];
        for (opcode, a, v, carry, result, c, o, z, n) in cases {
            let mut before = state_at(0x200);
            before.accumulator = a;
            before.flags.set_flag(CpuFlag::Carry, carry);
            let step = run(&[opcode, v], &before, &mut MockBus::new());
            let label = format!("{opcode:#04X} a={a:#04X} v={v:#04X} carry={carry}");
            assert_eq!(step.state().accumulator, result, "{label}");
            assert_eq!(flag(&step, CpuFlag::Carry), c, "C {label}");
            assert_eq!(flag(&step, CpuFlag::Overflow), o, "V {label}");
            assert_eq!(flag(&step, CpuFlag::Zero), z, "Z {label}");
            assert_eq!(flag(&step, CpuFlag::Negative), n, "N {label}");
        }
    }

    #[test]
    fn cpx_and_cpy_set_flags_only() {
        // (opcode, register, operand, C, Z, N)
        let cases = [
            (0xE0, 0x10, 0x05, true, false, false), // CPX >
            (0xE0, 0x05, 0x05, true, true, false),  // equal
            (0xE0, 0x05, 0x10, false, false, true), // <, diff = 0xF5
            (0xC0, 0x80, 0x01, true, false, false), // CPY, diff 0x7F: N clear
            (0xC0, 0x00, 0x01, false, false, true), // wraps to 0xFF
        ];
        for (opcode, reg, v, c, z, n) in cases {
            let mut before = state_at(0x200);
            before.x = reg;
            before.y = reg;
            before.accumulator = 0x42;
            before.flags.set_flag(CpuFlag::Overflow, true);
            let step = run(&[opcode, v], &before, &mut MockBus::new());
            let label = format!("{opcode:#04X} reg={reg:#04X} v={v:#04X}");
            assert_eq!(flag(&step, CpuFlag::Carry), c, "C {label}");
            assert_eq!(flag(&step, CpuFlag::Zero), z, "Z {label}");
            assert_eq!(flag(&step, CpuFlag::Negative), n, "N {label}");
            assert!(flag(&step, CpuFlag::Overflow), "V untouched {label}");
            assert_eq!(step.state().accumulator, 0x42);
            assert_eq!((step.state().x, step.state().y), (reg, reg));
            assert_eq!(step.cycles().get(), 2);
        }
    }

    #[test]
    fn inx_dex_iny_dey_wrap_and_set_nz_without_touching_carry() {
        // (opcode, start, result, zero, negative, read register)
        type Get = fn(&CpuState) -> u8;
        let x: Get = |s| s.x;
        let y: Get = |s| s.y;
        let cases = [
            (0xE8, 0xFF, 0x00, true, false, x), // INX
            (0xE8, 0x7F, 0x80, false, true, x),
            (0xCA, 0x00, 0xFF, false, true, x), // DEX
            (0xCA, 0x01, 0x00, true, false, x),
            (0xC8, 0xFF, 0x00, true, false, y), // INY
            (0x88, 0x00, 0xFF, false, true, y), // DEY
        ];
        for (opcode, start, result, zero, negative, get) in cases {
            let mut before = state_at(0x200);
            before.x = start;
            before.y = start;
            before.flags.set_flag(CpuFlag::Carry, true);
            let step = run(&[opcode], &before, &mut MockBus::new());
            assert_eq!(get(step.state()), result, "opcode {opcode:#04X}");
            assert_eq!(flag(&step, CpuFlag::Zero), zero);
            assert_eq!(flag(&step, CpuFlag::Negative), negative);
            assert!(flag(&step, CpuFlag::Carry));
        }
    }

    #[test]
    fn inc_and_dec_write_back_the_wrapped_value_and_set_nz() {
        // (opcode, memory, result, zero, negative)
        let cases = [
            (0xE6, 0xFF, 0x00, true, false), // INC zp
            (0xE6, 0x7F, 0x80, false, true),
            (0xC6, 0x00, 0xFF, false, true), // DEC zp
            (0xC6, 0x01, 0x00, true, false),
        ];
        for (opcode, memory, result, zero, negative) in cases {
            let mut bus = MockBus::new();
            bus.load(0x0010, &[memory]);
            let step = run(&[opcode, 0x10], &state_at(0x200), &mut bus);
            assert_eq!(
                effects(&step).last(),
                Some(&Effect::Write {
                    addr: 0x0010,
                    value: result
                })
            );
            assert_eq!(flag(&step, CpuFlag::Zero), zero);
            assert_eq!(flag(&step, CpuFlag::Negative), negative);
            assert_eq!(step.cycles().get(), 5);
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
