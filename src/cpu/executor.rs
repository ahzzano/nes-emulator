/// Instruction Reference can be found here: https://www.nesdev.org/wiki/Instruction_reference
///
use crate::{
    bus::{Bus, BusBuffer},
    cpu::{
        AddressingMode, CpuFlag, CpuRegister, CpuState, Cycles, InstructionLength, StepResult,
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

pub(crate) fn nmi<B: Bus>(state: &CpuState, bus: &B) -> StepResult {
    let mut state = *state;
    let mut buffer = BusBuffer::new(bus);
    let mut m = MachineBuffer::new(&mut state, &mut buffer, Operand::None);

    let [lo, hi] = m.cpu().pc().to_le_bytes();
    let flags = m.cpu().flags_for_push(false);
    m.stack_push(hi);
    m.stack_push(lo);
    m.stack_push(flags);

    let vector = u16::from_le_bytes([m.bus().peek(0xFFFA), m.bus().peek(0xFFFB)]);
    m.cpu_mut()
        .set_flag(CpuFlag::InterruptDisable, true)
        .set_pc(vector);

    StepResult::builder(state, Cycles(7))
        .with_effects(buffer.effects())
        .build()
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
                let a = m.cpu().accumulator() | r;
                m.cpu_mut().set_accumulator(a).set_nz(a);
                r
            })
        }),
        Opcode::RLA => (Family::Rmw, |m| {
            m.operand_rmw(|m, v| {
                let r = rol(m, v);
                let a = m.cpu().accumulator() & r;
                m.cpu_mut().set_accumulator(a).set_nz(a);
                r
            })
        }),
        Opcode::SRE => (Family::Rmw, |m| {
            m.operand_rmw(|m, v| {
                let r = lsr(m, v);
                let a = m.cpu().accumulator() ^ r;
                m.cpu_mut().set_accumulator(a).set_nz(a);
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
            m.cpu_mut().set_accumulator(v).set_nz(v);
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
mod tests;
