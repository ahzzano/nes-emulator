/// Instruction Reference can be found here: https://www.nesdev.org/wiki/Instruction_reference
///
use crate::{
    bus::{Bus, BusBuffer},
    cpu::{
        AddressingMode, CpuFlag, CpuRegister, CpuState, InstructionLength, StepResult,
        instructions::{Instruction, Opcode},
        operand::Operand,
    },
};

/// The CPU state copy and the bus buffer an instruction works on. Two lifetimes: the
/// buffer holds a borrow of the bus (`'b`) that outlives this short `&mut` (`'a`).
pub struct MachineBuffer<'a, 'b, B: Bus> {
    state: &'a mut CpuState,
    bus: &'a mut BusBuffer<'b, B>,
    operand: Operand,
    /// Set by `branch_if` when a branch is taken.
    branch_taken: bool,
}

impl<'a, 'b, B: Bus> MachineBuffer<'a, 'b, B> {
    pub fn new(state: &'a mut CpuState, bus: &'a mut BusBuffer<'b, B>, operand: Operand) -> Self {
        Self {
            state,
            bus,
            operand,
            branch_taken: false,
        }
    }

    // Operand Related Functions

    /// The resolved target address (jump target, branch target, memory operand).
    pub fn operand_addr(&self) -> u16 {
        self.operand.addr()
    }

    /// Reads the instruction's operand (see `Operand::read`).
    pub fn operand_read(&mut self) -> u8 {
        self.operand.read(self)
    }

    /// Writes to the instruction's target address (see `Operand::write`).
    pub fn operand_write(&mut self, value: u8) {
        self.operand.write(self, value);
    }

    /// Read-modify-write on the operand: `f(machine, old) -> new` (see `Operand::rmw`).
    pub fn operand_rmw(&mut self, f: impl FnOnce(&mut Self, u8) -> u8) {
        self.operand.rmw(self, f);
    }

    /// The state as the instruction has left it so far.
    pub fn cpu_state(&self) -> CpuState {
        *self.state
    }

    // Control Flow Related Functions

    /// Jumps to the branch target when `condition` holds, and records that it was taken.
    pub fn branch_if(&mut self, condition: bool) {
        if condition {
            let target = self.operand_addr();
            self.cpu_mut().set_pc(target);
            self.branch_taken = true;
        }
    }

    pub fn stack_push(&mut self, value: u8) {
        let sp = self.cpu().sp();
        self.bus_mut().write(0x0100 | u16::from(sp), value);
        self.cpu_mut().set_sp(sp.wrapping_sub(1));
    }

    pub fn stack_pull(&mut self) -> u8 {
        let sp = self.cpu().sp().wrapping_add(1);
        self.cpu_mut().set_sp(sp);
        self.bus_mut().read(0x0100 | u16::from(sp))
    }

    // Bus Related Functions

    pub fn bus(&self) -> &BusBuffer<'b, B> {
        self.bus
    }

    pub fn bus_mut(&mut self) -> &mut BusBuffer<'b, B> {
        self.bus
    }

    // CPU State Related Functions

    pub fn cpu(&self) -> &CpuState {
        self.state
    }

    pub fn cpu_mut(&mut self) -> &mut CpuState {
        self.state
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
    /// Registers and the stack, no operand (TAX, INX, CLC, PHA, RTS).
    Implied,
    /// Sets PC from its operand (JMP, JSR).
    Control,
    /// Sets PC to the target when a condition holds; a taken branch costs extra cycles.
    Branch,
}

impl Family {
    pub(crate) fn run<B: Bus>(
        self,
        op: Op<B>,
        instr: Instruction,
        state: &CpuState,
        bus: &B,
    ) -> StepResult {
        let operand = instr.operand;
        let mut next = *state;
        let mut bus = BusBuffer::new(bus);
        let mut machine = MachineBuffer::new(&mut next, &mut bus, operand);
        machine
            .cpu_mut()
            .add_pc(u16::from(InstructionLength::from(instr.mode).get()));

        match self {
            Family::Read => read_op(instr, operand, &mut machine, op),
            Family::Store | Family::Rmw => write_op(instr, operand, &mut machine, op),
            Family::Implied | Family::Control => implied_op(instr, &mut machine, op),
            Family::Branch => branch_op(instr, operand, &mut machine, op),
        }
    }
}

/// Implied and Control families: no operand to fetch; the op changes the state and may use the stack.
fn implied_op<B: Bus>(
    instruction: Instruction,
    machine: &mut MachineBuffer<B>,
    op: Op<B>,
) -> StepResult {
    op(machine);

    StepResult::builder(machine.cpu_state(), instruction.cycles)
        .with_effects(machine.bus().effects())
        .build()
}

/// Branch family: +1 cycle when taken, +1 more when the target is on another page.
fn branch_op<B: Bus>(
    instruction: Instruction,
    operand: Operand,
    machine: &mut MachineBuffer<B>,
    op: Op<B>,
) -> StepResult {
    op(machine);

    let cycles = if machine.branch_taken {
        instruction.cycles + (1 + u8::from(operand.page_crossed()))
    } else {
        instruction.cycles
    };

    StepResult::builder(machine.cpu_state(), cycles)
        .with_effects(machine.bus().effects())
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
    if let Some(dummy) = operand.dummy() {
        machine.bus_mut().dummy(dummy);
    }

    op(machine);

    StepResult::builder(machine.cpu_state(), instruction.cycles)
        .with_effects(machine.bus().effects())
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
    if let Some(dummy) = operand.crossed_dummy() {
        machine.bus_mut().dummy(dummy);
    }

    op(machine);

    let cycles = instruction.cycles + u8::from(operand.page_crossed());

    StepResult::builder(machine.cpu_state(), cycles)
        .with_effects(machine.bus().effects())
        .build()
}

/// A + v + C. The 2A03 has no decimal mode, so D is ignored. SBC is this with `!v`.
fn add_with_carry<B: Bus>(s: &mut MachineBuffer<B>, v: u8) {
    let a = s.cpu().accumulator();
    let sum = u16::from(a) + u16::from(v) + u16::from(s.cpu().flag(CpuFlag::Carry));
    let result = sum as u8;
    s.cpu_mut().set_flag(CpuFlag::Carry, sum > 0xFF);
    // Overflow: both inputs share a sign that the result does not.
    s.cpu_mut()
        .set_flag(CpuFlag::Overflow, (a ^ result) & (v ^ result) & 0x80 != 0);
    s.cpu_mut().set_accumulator(result).set_nz(result);
}

/// Computes `lhs - rhs` but keeps only flags: C when `lhs >= rhs`, Z and N from the
/// difference. Never touches V or any register.
fn compare<B: Bus>(s: &mut MachineBuffer<B>, lhs: u8, rhs: u8) {
    let diff = lhs.wrapping_sub(rhs);
    s.cpu_mut()
        .set_flag(CpuFlag::Carry, lhs >= rhs)
        .set_nz(diff);
}

/// The read-modify-write cores, shared by the official ops and the unofficial ones that
/// combine them (SLO, RLA, SRE, RRA, DCP, ISB). Each updates its own flags and returns the
/// byte to write back.
fn inc<B: Bus>(s: &mut MachineBuffer<B>, v: u8) -> u8 {
    let r = v.wrapping_add(1);
    s.cpu_mut().set_nz(r);
    r
}

fn dec<B: Bus>(s: &mut MachineBuffer<B>, v: u8) -> u8 {
    let r = v.wrapping_sub(1);
    s.cpu_mut().set_nz(r);
    r
}

fn asl<B: Bus>(s: &mut MachineBuffer<B>, v: u8) -> u8 {
    let r = v << 1;
    s.cpu_mut()
        .set_flag(CpuFlag::Carry, v & 0x80 != 0)
        .set_nz(r);
    r
}

fn lsr<B: Bus>(s: &mut MachineBuffer<B>, v: u8) -> u8 {
    let r = v >> 1;
    s.cpu_mut().set_flag(CpuFlag::Carry, v & 1 != 0).set_nz(r);
    r
}

fn rol<B: Bus>(s: &mut MachineBuffer<B>, v: u8) -> u8 {
    let r = v << 1 | u8::from(s.cpu().flag(CpuFlag::Carry));
    s.cpu_mut()
        .set_flag(CpuFlag::Carry, v & 0x80 != 0)
        .set_nz(r);
    r
}

fn ror<B: Bus>(s: &mut MachineBuffer<B>, v: u8) -> u8 {
    let r = v >> 1 | u8::from(s.cpu().flag(CpuFlag::Carry)) << 7;
    s.cpu_mut().set_flag(CpuFlag::Carry, v & 1 != 0).set_nz(r);
    r
}

/// Sets A and the N/Z flags from it.
fn load_a<B: Bus>(s: &mut MachineBuffer<B>, v: u8) {
    s.cpu_mut().set_accumulator(v).set_nz(v);
}

pub(crate) fn execute<B: Bus>(instr: Instruction, state: &CpuState, bus: &B) -> StepResult {
    let (family, op): (Family, Op<B>) = match instr.opcode {
        Opcode::LDA => (Family::Read, |m| {
            let v = m.operand_read();
            m.cpu_mut().set_accumulator(v).set_nz(v);
        }),
        Opcode::LDX => (Family::Read, |m| {
            let v = m.operand_read();
            m.cpu_mut().set_register(CpuRegister::X, v).set_nz(v);
        }),
        Opcode::LDY => (Family::Read, |m| {
            let v = m.operand_read();
            m.cpu_mut().set_register(CpuRegister::Y, v).set_nz(v);
        }),
        Opcode::STX => (Family::Store, |m| {
            let v = m.cpu().register(CpuRegister::X);
            m.operand_write(v);
        }),
        Opcode::STY => (Family::Store, |m| {
            let v = m.cpu().register(CpuRegister::Y);
            m.operand_write(v);
        }),
        Opcode::STA => (Family::Store, |m| {
            let v = m.cpu().accumulator();
            m.operand_write(v);
        }),
        Opcode::TAX => (Family::Implied, |m| {
            let v = m.cpu().accumulator();
            m.cpu_mut().set_register(CpuRegister::X, v).set_nz(v);
        }),
        Opcode::TAY => (Family::Implied, |m| {
            let v = m.cpu().accumulator();
            m.cpu_mut().set_register(CpuRegister::Y, v).set_nz(v);
        }),
        Opcode::TXA => (Family::Implied, |m| {
            let v = m.cpu().register(CpuRegister::X);
            m.cpu_mut().set_accumulator(v).set_nz(v);
        }),
        Opcode::TYA => (Family::Implied, |m| {
            let v = m.cpu().register(CpuRegister::Y);
            m.cpu_mut().set_accumulator(v).set_nz(v);
        }),
        Opcode::AND => (Family::Read, |m| {
            let result = m.cpu().accumulator() & m.operand_read();
            m.cpu_mut().set_accumulator(result).set_nz(result);
        }),
        Opcode::ORA => (Family::Read, |m| {
            let result = m.cpu().accumulator() | m.operand_read();
            m.cpu_mut().set_accumulator(result).set_nz(result);
        }),
        Opcode::EOR => (Family::Read, |m| {
            let result = m.cpu().accumulator() ^ m.operand_read();
            m.cpu_mut().set_accumulator(result).set_nz(result);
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
            compare(m, m.cpu().register(CpuRegister::X), v);
        }),
        Opcode::CPY => (Family::Read, |m| {
            let v = m.operand_read();
            compare(m, m.cpu().register(CpuRegister::Y), v);
        }),
        Opcode::CMP => (Family::Read, |m| {
            let v = m.operand_read();
            compare(m, m.cpu().accumulator(), v);
        }),
        Opcode::INC => (Family::Rmw, |m| m.operand_rmw(inc)),
        Opcode::DEC => (Family::Rmw, |m| m.operand_rmw(dec)),
        Opcode::INX => (Family::Implied, |m| {
            let r = m.cpu().register(CpuRegister::X).wrapping_add(1);
            m.cpu_mut().set_register(CpuRegister::X, r).set_nz(r);
        }),
        Opcode::DEX => (Family::Implied, |m| {
            let r = m.cpu().register(CpuRegister::X).wrapping_sub(1);
            m.cpu_mut().set_register(CpuRegister::X, r).set_nz(r);
        }),
        Opcode::INY => (Family::Implied, |m| {
            let r = m.cpu().register(CpuRegister::Y).wrapping_add(1);
            m.cpu_mut().set_register(CpuRegister::Y, r).set_nz(r);
        }),
        Opcode::DEY => (Family::Implied, |m| {
            let r = m.cpu().register(CpuRegister::Y).wrapping_sub(1);
            m.cpu_mut().set_register(CpuRegister::Y, r).set_nz(r);
        }),
        Opcode::ASL => (Family::Rmw, |m| m.operand_rmw(asl)),
        Opcode::LSR => (Family::Rmw, |m| m.operand_rmw(lsr)),
        Opcode::ROL => (Family::Rmw, |m| m.operand_rmw(rol)),
        Opcode::ROR => (Family::Rmw, |m| m.operand_rmw(ror)),
        // Unofficial: a read-modify-write followed by an ALU op on the written-back byte.
        Opcode::SLO => (Family::Rmw, |m| {
            m.operand_rmw(|m, v| {
                let r = asl(m, v);
                load_a(m, m.cpu().accumulator() | r);
                r
            })
        }),
        Opcode::RLA => (Family::Rmw, |m| {
            m.operand_rmw(|m, v| {
                let r = rol(m, v);
                load_a(m, m.cpu().accumulator() & r);
                r
            })
        }),
        Opcode::SRE => (Family::Rmw, |m| {
            m.operand_rmw(|m, v| {
                let r = lsr(m, v);
                load_a(m, m.cpu().accumulator() ^ r);
                r
            })
        }),
        Opcode::RRA => (Family::Rmw, |m| {
            m.operand_rmw(|m, v| {
                let r = ror(m, v);
                add_with_carry(m, r);
                r
            })
        }),
        Opcode::DCP => (Family::Rmw, |m| {
            m.operand_rmw(|m, v| {
                let r = dec(m, v);
                compare(m, m.cpu().accumulator(), r);
                r
            })
        }),
        Opcode::ISB => (Family::Rmw, |m| {
            m.operand_rmw(|m, v| {
                let r = inc(m, v);
                add_with_carry(m, !r);
                r
            })
        }),
        // LDA and LDX at once.
        Opcode::LAX => (Family::Read, |m| {
            let v = m.operand_read();
            m.cpu_mut().set_register(CpuRegister::X, v);
            load_a(m, v);
        }),
        // Stores A & X; no flags.
        Opcode::SAX => (Family::Store, |m| {
            let v = m.cpu().accumulator() & m.cpu().register(CpuRegister::X);
            m.operand_write(v);
        }),
        Opcode::BIT => (Family::Read, |m| {
            let v = m.operand_read();
            let zero = m.cpu().accumulator() & v == 0;
            m.cpu_mut()
                .set_flag(CpuFlag::Zero, zero)
                .set_flag(CpuFlag::Overflow, v & 0x40 != 0)
                .set_flag(CpuFlag::Negative, v & 0x80 != 0);
        }),
        Opcode::NOP if instr.mode == AddressingMode::Implicit => (Family::Implied, |_| {}),
        // Unofficial NOPs still read their operand.
        Opcode::NOP => (Family::Read, |m| {
            m.operand_read();
        }),
        Opcode::CLC => (Family::Implied, |m| {
            m.cpu_mut().set_flag(CpuFlag::Carry, false);
        }),
        Opcode::SEC => (Family::Implied, |m| {
            m.cpu_mut().set_flag(CpuFlag::Carry, true);
        }),
        Opcode::CLI => (Family::Implied, |m| {
            m.cpu_mut().set_flag(CpuFlag::InterruptDisable, false);
        }),
        Opcode::SEI => (Family::Implied, |m| {
            m.cpu_mut().set_flag(CpuFlag::InterruptDisable, true);
        }),
        Opcode::CLD => (Family::Implied, |m| {
            m.cpu_mut().set_flag(CpuFlag::Decimal, false);
        }),
        Opcode::SED => (Family::Implied, |m| {
            m.cpu_mut().set_flag(CpuFlag::Decimal, true);
        }),
        Opcode::CLV => (Family::Implied, |m| {
            m.cpu_mut().set_flag(CpuFlag::Overflow, false);
        }),
        Opcode::TSX => (Family::Implied, |m| {
            let sp = m.cpu().sp();
            m.cpu_mut().set_register(CpuRegister::X, sp).set_nz(sp);
        }),
        Opcode::TXS => (Family::Implied, |m| {
            let x = m.cpu().register(CpuRegister::X);
            m.cpu_mut().set_sp(x);
        }),
        Opcode::PHA => (Family::Implied, |m| {
            let a = m.cpu().accumulator();
            m.stack_push(a);
        }),
        Opcode::PHP => (Family::Implied, |m| {
            let flags = m.cpu().flags_for_push(true);
            m.stack_push(flags);
        }),
        Opcode::PLA => (Family::Implied, |m| {
            let v = m.stack_pull();
            m.cpu_mut().set_accumulator(v).set_nz(v);
        }),
        Opcode::PLP => (Family::Implied, |m| {
            let v = m.stack_pull();
            m.cpu_mut().restore_flags(v);
        }),
        Opcode::BCC => (Family::Branch, |m| {
            let c = m.cpu().flag(CpuFlag::Carry);
            m.branch_if(!c);
        }),
        Opcode::BCS => (Family::Branch, |m| {
            let c = m.cpu().flag(CpuFlag::Carry);
            m.branch_if(c);
        }),
        Opcode::BNE => (Family::Branch, |m| {
            let z = m.cpu().flag(CpuFlag::Zero);
            m.branch_if(!z);
        }),
        Opcode::BEQ => (Family::Branch, |m| {
            let z = m.cpu().flag(CpuFlag::Zero);
            m.branch_if(z);
        }),
        Opcode::BPL => (Family::Branch, |m| {
            let n = m.cpu().flag(CpuFlag::Negative);
            m.branch_if(!n);
        }),
        Opcode::BMI => (Family::Branch, |m| {
            let n = m.cpu().flag(CpuFlag::Negative);
            m.branch_if(n);
        }),
        Opcode::BVC => (Family::Branch, |m| {
            let v = m.cpu().flag(CpuFlag::Overflow);
            m.branch_if(!v);
        }),
        Opcode::BVS => (Family::Branch, |m| {
            let v = m.cpu().flag(CpuFlag::Overflow);
            m.branch_if(v);
        }),
        Opcode::JMP => (Family::Control, |m| {
            let target = m.operand_addr();
            m.cpu_mut().set_pc(target);
        }),
        Opcode::JSR => (Family::Control, |m| {
            // Pushes the address of the last byte of the JSR; RTS adds one.
            let [lo, hi] = m.cpu().pc().wrapping_sub(1).to_le_bytes();
            m.stack_push(hi);
            m.stack_push(lo);
            let target = m.operand_addr();
            m.cpu_mut().set_pc(target);
        }),
        Opcode::RTS => (Family::Implied, |m| {
            let lo = m.stack_pull();
            let hi = m.stack_pull();
            m.cpu_mut()
                .set_pc(u16::from_le_bytes([lo, hi]).wrapping_add(1));
        }),
        Opcode::RTI => (Family::Implied, |m| {
            let flags = m.stack_pull();
            let lo = m.stack_pull();
            let hi = m.stack_pull();
            m.cpu_mut()
                .restore_flags(flags)
                .set_pc(u16::from_le_bytes([lo, hi]));
        }),
        Opcode::BRK => (Family::Implied, |m| {
            // BRK has a padding byte, so the pushed return address skips it.
            let [lo, hi] = m.cpu().pc().wrapping_add(1).to_le_bytes();
            let flags = m.cpu().flags_for_push(true);
            m.stack_push(hi);
            m.stack_push(lo);
            m.stack_push(flags);
            let vector = u16::from_le_bytes([m.bus().peek(0xFFFE), m.bus().peek(0xFFFF)]);
            m.cpu_mut()
                .set_flag(CpuFlag::InterruptDisable, true)
                .set_pc(vector);
        }),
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
                    m.cpu_mut().set_nz(r);
                    r
                })
            },
            RawOpcode::from(opcode).to_instruction(state, bus).unwrap(),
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
        assert!(result.state().flags.flag(CpuFlag::Zero));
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

        assert_eq!(
            effects(&result),
            vec![
                Effect::Read { addr: 0x3000 },
                Effect::Read { addr: 0x3100 },
                Effect::Write {
                    addr: 0x3100,
                    value: 0x00
                },
                Effect::Write {
                    addr: 0x3100,
                    value: 0x01
                }
            ]
        );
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
            RawOpcode::from(bytes[0])
                .to_instruction(state, bus)
                .unwrap(),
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
                let a = m.cpu().accumulator();
                m.operand_write(a);
            },
            RawOpcode::from(opcode).to_instruction(state, bus).unwrap(),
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

    #[test]
    fn lda_immediate_sets_register_flags_pc_and_cycles() {
        let mut bus = MockBus::new();
        let result = run(&[0xA9, 0x80], &state_at(0x200), &mut bus);
        let state = result.state();
        assert_eq!(state.accumulator, 0x80);
        assert!(state.flags.flag(CpuFlag::Negative));
        assert!(!state.flags.flag(CpuFlag::Zero));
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
                assert_eq!(after.flags.flag(CpuFlag::Zero), zero);
                assert_eq!(after.flags.flag(CpuFlag::Negative), negative);
                assert!(after.flags.flag(CpuFlag::Carry), "transfers leave C alone");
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
            assert_eq!(after.flags.flag(CpuFlag::Zero), zero);
            assert_eq!(after.flags.flag(CpuFlag::Negative), negative);
            assert!(after.flags.flag(CpuFlag::Carry));
            assert!(after.flags.flag(CpuFlag::Overflow));
            assert_eq!(after.pc, 0x202);
            assert_eq!(step.cycles().get(), 2);
        }
    }

    fn flag(r: &StepResult, f: CpuFlag) -> bool {
        r.state().flags.flag(f)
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
        assert!(result.state().flags.flag(CpuFlag::Zero));
        assert!(!result.state().flags.flag(CpuFlag::Negative));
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

    #[test]
    fn shifts_and_rotates_move_the_edge_bit_through_carry() {
        // (opcode, A, carry in, result, carry out)
        let cases = [
            (0x0A, 0x81, false, 0x02, true),  // ASL
            (0x4A, 0x81, false, 0x40, true),  // LSR
            (0x2A, 0x81, true, 0x03, true),   // ROL
            (0x6A, 0x01, true, 0x80, true),   // ROR
            (0x6A, 0x02, false, 0x01, false), // ROR
        ];
        for (opcode, a, carry, result, carry_out) in cases {
            let mut before = state_at(0x200);
            before.accumulator = a;
            before.flags.set_flag(CpuFlag::Carry, carry);
            let step = run(&[opcode], &before, &mut MockBus::new());
            assert_eq!(step.state().accumulator, result, "opcode {opcode:#04X}");
            assert_eq!(
                flag(&step, CpuFlag::Carry),
                carry_out,
                "opcode {opcode:#04X}"
            );
            assert_eq!(flag(&step, CpuFlag::Negative), result & 0x80 != 0);
        }
    }

    #[test]
    fn bit_copies_bits_6_and_7_and_tests_a_and_operand() {
        let mut bus = MockBus::new();
        bus.load(0x0010, &[0xC0]);
        let mut before = state_at(0x200);
        before.accumulator = 0x3F;
        let step = run(&[0x24, 0x10], &before, &mut bus);
        assert!(flag(&step, CpuFlag::Zero));
        assert!(flag(&step, CpuFlag::Overflow));
        assert!(flag(&step, CpuFlag::Negative));
        assert_eq!(step.state().accumulator, 0x3F);
    }

    #[test]
    fn flag_instructions_set_and_clear_one_flag() {
        for (opcode, f, value) in [
            (0x18, CpuFlag::Carry, false),
            (0x38, CpuFlag::Carry, true),
            (0x58, CpuFlag::InterruptDisable, false),
            (0x78, CpuFlag::InterruptDisable, true),
            (0xD8, CpuFlag::Decimal, false),
            (0xF8, CpuFlag::Decimal, true),
            (0xB8, CpuFlag::Overflow, false),
        ] {
            let mut before = state_at(0x200);
            before.flags.set_flag(f, !value);
            let step = run(&[opcode], &before, &mut MockBus::new());
            assert_eq!(flag(&step, f), value, "opcode {opcode:#04X}");
            assert_eq!(step.cycles().get(), 2);
        }
    }

    #[test]
    fn nops_take_their_cycles_and_unofficial_ones_read_the_operand() {
        let official = run(&[0xEA], &state_at(0x200), &mut MockBus::new());
        assert_eq!(official.cycles().get(), 2);
        assert!(effects(&official).is_empty());

        let unofficial = run(&[0x04, 0x10], &state_at(0x200), &mut MockBus::new());
        assert_eq!(unofficial.cycles().get(), 3);
        assert_eq!(effects(&unofficial), [Effect::Read { addr: 0x0010 }]);
    }

    #[test]
    fn combined_rmw_ops_write_the_shifted_value_and_apply_the_alu_op() {
        // (opcode, A, carry in, memory) -> (A, carry out, memory)
        let cases: [(u8, u8, bool, u8, u8, bool, u8); 6] = [
            (0x07, 0x01, false, 0x81, 0x03, true, 0x02), // SLO: ASL then ORA
            (0x27, 0xFF, true, 0x40, 0x81, false, 0x81), // RLA: ROL then AND
            (0x47, 0x0F, false, 0x03, 0x0E, true, 0x01), // SRE: LSR then EOR
            (0x67, 0x10, true, 0x02, 0x91, false, 0x81), // RRA: ROR then ADC (carry from ROR)
            (0xC7, 0x05, false, 0x06, 0x05, true, 0x05), // DCP: DEC then CMP
            (0xE7, 0x10, true, 0x0E, 0x01, true, 0x0F),  // ISB: INC then SBC
        ];
        for (opcode, a, carry, mem, want_a, want_carry, want_mem) in cases {
            let mut bus = MockBus::new();
            bus.load(0x10, &[mem]);
            let mut state = state_at(0x200);
            state.accumulator = a;
            state.set_flag(CpuFlag::Carry, carry);
            let result = run(&[opcode, 0x10], &state, &mut bus);
            assert_eq!(result.state().accumulator, want_a, "A after {opcode:#04X}");
            assert_eq!(
                flag(&result, CpuFlag::Carry),
                want_carry,
                "C after {opcode:#04X}"
            );
            assert_eq!(
                effects(&result).last(),
                Some(&Effect::Write {
                    addr: 0x10,
                    value: want_mem
                }),
                "memory after {opcode:#04X}"
            );
            assert_eq!(result.cycles().get(), 5);
        }
    }

    #[test]
    fn dcp_sets_zero_when_a_equals_the_decremented_value() {
        let mut bus = MockBus::new();
        bus.load(0x10, &[0x06]);
        let mut state = state_at(0x200);
        state.accumulator = 0x05;
        let result = run(&[0xC7, 0x10], &state, &mut bus);
        assert!(flag(&result, CpuFlag::Zero));
        assert_eq!(result.state().accumulator, 0x05, "DCP never changes A");
    }

    #[test]
    fn combined_rmw_abs_y_takes_seven_cycles_and_does_the_dummy_read() {
        let mut bus = MockBus::new();
        let mut state = state_at(0x200);
        state.y = 0x20;
        let result = run(&[0x1B, 0xF0, 0x12], &state, &mut bus);
        assert_eq!(result.cycles().get(), 7);
        assert_eq!(effects(&result)[0], Effect::Read { addr: 0x1210 });
    }

    #[test]
    fn lax_loads_a_and_x_and_sax_stores_their_and() {
        let mut bus = MockBus::new();
        bus.load(0x10, &[0x80]);
        let lax = run(&[0xA7, 0x10], &state_at(0x200), &mut bus);
        assert_eq!((lax.state().accumulator, lax.state().x), (0x80, 0x80));
        assert!(flag(&lax, CpuFlag::Negative));

        let mut state = state_at(0x200);
        state.accumulator = 0b1100;
        state.x = 0b1010;
        let sax = run(&[0x87, 0x20], &state, &mut bus);
        assert_eq!(
            effects(&sax),
            [Effect::Write {
                addr: 0x20,
                value: 0b1000
            }]
        );
        assert_eq!(sax.state().accumulator, 0b1100);
    }

    #[test]
    fn unofficial_sbc_eb_matches_the_official_sbc() {
        let mut state = state_at(0x200);
        state.accumulator = 0x50;
        state.set_flag(CpuFlag::Carry, true);
        let official = run(&[0xE9, 0x10], &state, &mut MockBus::new());
        let unofficial = run(&[0xEB, 0x10], &state, &mut MockBus::new());
        let (o, u) = (official.state(), unofficial.state());
        assert_eq!(o.accumulator(), u.accumulator());
        assert_eq!(o.pc(), u.pc());
        for f in [
            CpuFlag::Carry,
            CpuFlag::Zero,
            CpuFlag::Overflow,
            CpuFlag::Negative,
        ] {
            assert_eq!(o.flag(f), u.flag(f));
        }
        assert_eq!(official.cycles().get(), unofficial.cycles().get());
    }

    #[test]
    fn tsx_sets_nz_but_txs_leaves_flags_alone() {
        let mut before = state_at(0x200);
        before.sp = 0x80;
        let tsx = run(&[0xBA], &before, &mut MockBus::new());
        assert_eq!(tsx.state().x, 0x80);
        assert!(flag(&tsx, CpuFlag::Negative));

        let mut before = state_at(0x200);
        before.x = 0x00;
        before.sp = 0xFD;
        let txs = run(&[0x9A], &before, &mut MockBus::new());
        assert_eq!(txs.state().sp, 0x00);
        assert!(!flag(&txs, CpuFlag::Zero));
    }

    #[test]
    fn pha_pla_round_trip_through_the_stack() {
        let mut bus = MockBus::new();
        let mut before = state_at(0x200);
        before.sp = 0xFD;
        before.accumulator = 0x80;

        let push = run(&[0x48], &before, &mut bus);
        assert_eq!(
            effects(&push),
            [Effect::Write {
                addr: 0x01FD,
                value: 0x80
            }]
        );
        assert_eq!(push.state().sp, 0xFC);
        assert_eq!(push.cycles().get(), 3);

        bus.load(0x01FD, &[0x80]);
        let mut after = *push.state();
        after.accumulator = 0;
        after.pc = 0x201;
        let pull = run(&[0x68], &after, &mut bus);
        assert_eq!(pull.state().accumulator, 0x80);
        assert_eq!(pull.state().sp, 0xFD);
        assert!(flag(&pull, CpuFlag::Negative));
        assert_eq!(pull.cycles().get(), 4);
    }

    #[test]
    fn php_pushes_b_and_bit_5_and_plp_ignores_them() {
        let mut bus = MockBus::new();
        let mut before = state_at(0x200);
        before.sp = 0xFD;
        before.flags.set_flag(CpuFlag::Carry, true);
        let php = run(&[0x08], &before, &mut bus);
        assert_eq!(
            effects(&php),
            [Effect::Write {
                addr: 0x01FD,
                value: 0b0011_0101
            }]
        );

        bus.load(0x01FD, &[0xFF]);
        let mut after = state_at(0x201);
        after.sp = 0xFC;
        let plp = run(&[0x28], &after, &mut bus);
        assert!(flag(&plp, CpuFlag::Carry));
        assert!(flag(&plp, CpuFlag::Negative));
        assert_eq!(u8::from(plp.state().flags), 0b1100_1111);
    }

    #[test]
    fn branches_cost_two_three_or_four_cycles() {
        // (pc, offset, carry set, target, cycles)
        let cases = [
            (0x2000, 0x10, false, 0x2002, 2), // BCS not taken
            (0x2000, 0x10, true, 0x2012, 3),  // taken
            (0x20FD, 0x10, true, 0x210F, 4),  // taken across a page
        ];
        for (pc, offset, carry, target, cycles) in cases {
            let mut before = state_at(pc);
            before.flags.set_flag(CpuFlag::Carry, carry);
            let step = run(&[0xB0, offset], &before, &mut MockBus::new());
            assert_eq!(step.state().pc, target, "pc {pc:#X}");
            assert_eq!(step.cycles().get(), cycles, "pc {pc:#X}");
        }
    }

    #[test]
    fn branch_conditions_match_their_flags() {
        // (opcode, flag, value that takes the branch)
        for (opcode, f, taken_when) in [
            (0x90, CpuFlag::Carry, false),
            (0xB0, CpuFlag::Carry, true),
            (0xD0, CpuFlag::Zero, false),
            (0xF0, CpuFlag::Zero, true),
            (0x10, CpuFlag::Negative, false),
            (0x30, CpuFlag::Negative, true),
            (0x50, CpuFlag::Overflow, false),
            (0x70, CpuFlag::Overflow, true),
        ] {
            for value in [false, true] {
                let mut before = state_at(0x200);
                before.flags.set_flag(f, value);
                let step = run(&[opcode, 0x10], &before, &mut MockBus::new());
                let taken = step.state().pc == 0x212;
                assert_eq!(taken, value == taken_when, "opcode {opcode:#04X}");
            }
        }
    }

    #[test]
    fn jmp_absolute_and_indirect_set_pc() {
        let jmp = run(&[0x4C, 0x34, 0x12], &state_at(0x200), &mut MockBus::new());
        assert_eq!(jmp.state().pc, 0x1234);
        assert_eq!(jmp.cycles().get(), 3);

        let mut bus = MockBus::new();
        bus.load(0x3000, &[0x78, 0x56]);
        let jmp = run(&[0x6C, 0x00, 0x30], &state_at(0x200), &mut bus);
        assert_eq!(jmp.state().pc, 0x5678);
        assert_eq!(jmp.cycles().get(), 5);
    }

    #[test]
    fn jsr_then_rts_returns_to_the_next_instruction() {
        let mut bus = MockBus::new();
        let mut before = state_at(0x200);
        before.sp = 0xFD;

        let jsr = run(&[0x20, 0x00, 0x30], &before, &mut bus);
        assert_eq!(jsr.state().pc, 0x3000);
        assert_eq!(jsr.state().sp, 0xFB);
        assert_eq!(
            effects(&jsr),
            [
                Effect::Write {
                    addr: 0x01FD,
                    value: 0x02
                },
                Effect::Write {
                    addr: 0x01FC,
                    value: 0x02
                }
            ]
        );
        assert_eq!(jsr.cycles().get(), 6);

        bus.load(0x01FC, &[0x02, 0x02]);
        let rts = run(&[0x60], jsr.state(), &mut bus);
        assert_eq!(rts.state().pc, 0x203);
        assert_eq!(rts.state().sp, 0xFD);
        assert_eq!(rts.cycles().get(), 6);
    }

    #[test]
    fn brk_pushes_pc_and_flags_then_jumps_through_the_irq_vector() {
        let mut bus = MockBus::new();
        bus.load(0xFFFE, &[0x00, 0x80]);
        let mut before = state_at(0x200);
        before.sp = 0xFD;

        let step = run(&[0x00], &before, &mut bus);

        assert_eq!(step.state().pc, 0x8000);
        assert_eq!(step.state().sp, 0xFA);
        assert!(flag(&step, CpuFlag::InterruptDisable));
        assert_eq!(
            effects(&step),
            [
                Effect::Write {
                    addr: 0x01FD,
                    value: 0x02
                },
                Effect::Write {
                    addr: 0x01FC,
                    value: 0x02
                },
                Effect::Write {
                    addr: 0x01FB,
                    value: 0b0011_0100
                }
            ]
        );
        assert_eq!(step.cycles().get(), 7);
    }

    #[test]
    fn rti_restores_flags_then_pc_without_adding_one() {
        let mut bus = MockBus::new();
        bus.load(0x01FB, &[0b1000_0001, 0x34, 0x12]);
        let mut before = state_at(0x8000);
        before.sp = 0xFA;

        let step = run(&[0x40], &before, &mut bus);

        assert_eq!(step.state().pc, 0x1234);
        assert_eq!(step.state().sp, 0xFD);
        assert!(flag(&step, CpuFlag::Carry));
        assert!(flag(&step, CpuFlag::Negative));
        assert_eq!(step.cycles().get(), 6);
    }

    #[test]
    fn indexed_stores_always_do_the_dummy_read_and_never_add_a_cycle() {
        // (opcode, program bytes, base cycles)
        let cases: [(u8, &[u8], u8); 2] = [
            (0x91, &[0x91, 0x10], 6),       // STA (zp),Y
            (0x99, &[0x99, 0xF0, 0x12], 5), // STA abs,Y
        ];
        for (opcode, program, cycles) in cases {
            let mut bus = MockBus::new();
            bus.load(0x0010, &[0xF0, 0x12]);
            let state = CpuState {
                pc: 0x200,
                y: 0x20,
                accumulator: 0x07,
                ..Default::default()
            };

            let result = run(program, &state, &mut bus);

            assert_eq!(
                effects(&result),
                vec![
                    Effect::Read { addr: 0x1210 },
                    Effect::Write {
                        addr: 0x1310,
                        value: 0x07
                    }
                ],
                "opcode {opcode:#X}"
            );
            assert_eq!(result.cycles().get(), cycles, "opcode {opcode:#X}");
        }
    }

    #[test]
    fn unofficial_nop_absolute_x_adds_a_cycle_on_page_cross() {
        let mut bus = MockBus::new();
        for (x, cycles) in [(0x00, 4), (0x20, 5)] {
            let state = CpuState {
                pc: 0x200,
                x,
                ..Default::default()
            };
            let result = run(&[0x1C, 0xF0, 0x12], &state, &mut bus);
            assert_eq!(result.cycles().get(), cycles);
        }
    }

    #[test]
    fn the_stack_wraps_within_page_one() {
        let mut bus = MockBus::new();
        let push = CpuState {
            pc: 0x200,
            sp: 0x00,
            accumulator: 0x42,
            ..Default::default()
        };
        let pushed = run(&[0x48], &push, &mut bus); // PHA
        assert_eq!(
            effects(&pushed),
            vec![Effect::Write {
                addr: 0x0100,
                value: 0x42
            }]
        );
        assert_eq!(pushed.state().sp, 0xFF);

        bus.load(0x0100, &[0x99]);
        let pull = CpuState {
            pc: 0x200,
            sp: 0xFF,
            ..Default::default()
        };
        let pulled = run(&[0x68], &pull, &mut bus); // PLA
        assert_eq!(effects(&pulled), vec![Effect::Read { addr: 0x0100 }]);
        assert_eq!(pulled.state().accumulator, 0x99);
        assert_eq!(pulled.state().sp, 0x00);
    }

    #[test]
    fn jmp_indirect_through_a_page_end_wraps_the_high_byte_within_the_page() {
        let mut bus = MockBus::new();
        bus.load(0x12FF, &[0x34]);
        bus.load(0x1200, &[0x56]);
        bus.load(0x1300, &[0x99]);

        let result = run(&[0x6C, 0xFF, 0x12], &state_at(0x200), &mut bus);

        assert_eq!(result.state().pc, 0x5634);
    }
}
