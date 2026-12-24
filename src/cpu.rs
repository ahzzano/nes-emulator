use std::ops::Add;

use crate::{
    bus::{Bus, Effects},
    cpu::instructions::{DecodeError, Instruction},
};

pub mod executor;
pub mod instructions;

pub struct InstructionLength(u8);

impl InstructionLength {
    pub fn get(&self) -> u8 {
        self.0
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Cycles(u8);

impl Cycles {
    pub fn get(&self) -> u8 {
        self.0
    }
}

impl Add for Cycles {
    type Output = Cycles;

    fn add(self, rhs: Self) -> Self::Output {
        Self(self.0.add(rhs.0))
    }
}

impl Add<u8> for Cycles {
    type Output = Cycles;

    fn add(self, rhs: u8) -> Self::Output {
        Self(self.0.add(rhs))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CpuRegister {
    X,
    Y,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddressingMode {
    ZeroPageIndexed(CpuRegister),
    AbsoluteIndexed(CpuRegister),
    IndirectX,
    IndirectY,
    Implicit,
    Accumulator,
    ZeroPage,
    Immediate,
    Absolute,
    Relative,
    Indirect,
}

impl From<AddressingMode> for InstructionLength {
    fn from(value: AddressingMode) -> Self {
        match value {
            AddressingMode::AbsoluteIndexed(_)
            | AddressingMode::Absolute
            | AddressingMode::Indirect => InstructionLength(3),
            AddressingMode::ZeroPageIndexed(_)
            | AddressingMode::Immediate
            | AddressingMode::IndirectX
            | AddressingMode::Relative
            | AddressingMode::ZeroPage
            | AddressingMode::IndirectY => InstructionLength(2),
            AddressingMode::Implicit | AddressingMode::Accumulator => InstructionLength(1),
        }
    }
}

/// Base cycles of a read instruction in this mode. The error is the mode that has none.
impl TryFrom<AddressingMode> for Cycles {
    type Error = AddressingMode;

    fn try_from(mode: AddressingMode) -> Result<Self, Self::Error> {
        match mode {
            AddressingMode::Immediate => Ok(Cycles(2)),
            AddressingMode::ZeroPage => Ok(Cycles(3)),
            AddressingMode::ZeroPageIndexed(_)
            | AddressingMode::Absolute
            | AddressingMode::AbsoluteIndexed(_) => Ok(Cycles(4)),
            AddressingMode::IndirectY => Ok(Cycles(5)),
            AddressingMode::IndirectX => Ok(Cycles(6)),
            _ => Err(mode),
        }
    }
}

/// Flags are arranged in a u8 as follows
/// ```text
///     7  bit  0
///     ---- ----
///     NV1B DIZC
///     |||| ||||
///     |||| |||+- Carry
///     |||| |+--- Interrupt Disable
///     |||| +---- Decimal
///     |||+------ (No CPU effect; see: the B flag)
///     ||+------- (No CPU effect; always pushed as 1)
///     |+-------- Overflow
///     +--------- Negative
/// ```
#[derive(Clone, Copy)]
pub enum CpuFlag {
    Carry = 1 << 0,
    Zero = 1 << 1,
    InterruptDisable = 1 << 2,
    Decimal = 1 << 3,
    B = 1 << 4,
    Overflow = 1 << 6,
    Negative = 1 << 7,
}

/// Bit 5 of the status byte: unused, always pushed as 1.
const BIT_5: u8 = 1 << 5;

/// Convert CpuFlag into its u8 mask (not its bit position).
impl From<CpuFlag> for u8 {
    fn from(value: CpuFlag) -> Self {
        value as u8
    }
}

pub struct Cpu {
    state: CpuState,
}

impl Cpu {
    /// Instantiates a new Cpu instance
    ///
    /// Default values specified in https://www.nesdev.org/wiki/CPU_power_up_state
    pub fn new() -> Self {
        Self {
            state: CpuState {
                sp: 0xFD,
                pc: 0xFFFC,
                ..CpuState::default()
            },
        }
    }

    #[must_use]
    pub fn reset(self) -> Self {
        Self {
            state: CpuState {
                sp: self.state.sp.wrapping_sub(3),
                pc: 0xFFFC,
                ..self.state
            },
        }
    }

    #[must_use]
    pub fn context(&self) -> CpuState {
        self.state
    }

    pub fn apply(&mut self, new_state: CpuState) {
        self.state = new_state;
    }

    pub fn fetch(&self, bus: &impl Bus) -> u8 {
        bus.peek(self.state.pc)
    }

    pub fn decode(&self, opcode: u8) -> Result<Instruction, DecodeError> {
        opcode.try_into()
    }

    pub fn execute(&self, instr: Instruction, bus: &impl Bus) -> StepResult {
        executor::execute(instr, &self.state, bus)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct FlagRegister(u8);

impl From<u8> for FlagRegister {
    fn from(value: u8) -> Self {
        FlagRegister(value)
    }
}

impl FlagRegister {
    pub fn set(&mut self, value: u8) {
        self.0 = value;
    }

    pub fn set_flag(&mut self, flag: CpuFlag, value: bool) {
        let mask = u8::from(flag);
        if value {
            self.0 |= mask;
        } else {
            self.0 &= !mask;
        }
    }

    #[must_use]
    pub fn get_flag(&self, flag: CpuFlag) -> bool {
        self.0 & u8::from(flag) != 0
    }
}

impl From<FlagRegister> for u8 {
    fn from(value: FlagRegister) -> Self {
        value.0
    }
}

impl Default for FlagRegister {
    fn default() -> Self {
        Self(0b0000_0100)
    }
}

#[derive(Clone, Copy, Default)]
pub struct CpuState {
    accumulator: u8,
    x: u8,
    y: u8,
    sp: u8,
    pc: u16,
    flags: FlagRegister,
}

impl CpuState {
    #[must_use]
    pub fn accumulator(&self) -> u8 {
        self.accumulator
    }

    #[must_use]
    pub fn register(&self, register: CpuRegister) -> u8 {
        match register {
            CpuRegister::X => self.x,
            CpuRegister::Y => self.y,
        }
    }

    #[must_use]
    pub fn sp(&self) -> u8 {
        self.sp
    }

    #[must_use]
    pub fn pc(&self) -> u16 {
        self.pc
    }

    pub fn set_accumulator(&mut self, value: u8) -> &mut Self {
        self.accumulator = value;
        self
    }

    pub fn set_register(&mut self, register: CpuRegister, value: u8) -> &mut Self {
        match register {
            CpuRegister::X => self.x = value,
            CpuRegister::Y => self.y = value,
        }
        self
    }

    pub fn set_sp(&mut self, value: u8) -> &mut Self {
        self.sp = value;
        self
    }

    pub fn set_pc(&mut self, value: u16) -> &mut Self {
        self.pc = value;
        self
    }

    pub fn add_pc(&mut self, offset: u16) -> &mut Self {
        self.pc = self.pc.wrapping_add(offset);
        self
    }

    pub fn set_nz(&mut self, value: u8) -> &mut Self {
        self.flags.set_flag(CpuFlag::Zero, value == 0);
        self.flags.set_flag(CpuFlag::Negative, value & 0x80 != 0);
        self
    }

    #[must_use]
    pub fn flag(&self, flag: CpuFlag) -> bool {
        self.flags.get_flag(flag)
    }

    pub fn set_flag(&mut self, flag: CpuFlag, value: bool) -> &mut Self {
        self.flags.set_flag(flag, value);
        self
    }

    /// Status byte as pushed to the stack: bit 5 always set, B set only for PHP/BRK.
    #[must_use]
    pub fn flags_for_push(&self, brk: bool) -> u8 {
        let mut byte = u8::from(self.flags) | BIT_5;
        if brk {
            byte |= u8::from(CpuFlag::B);
        }
        byte
    }

    /// Restores flags pulled from the stack (PLP/RTI). B and bit 5 are not stored.
    pub fn restore_flags(&mut self, value: u8) -> &mut Self {
        self.flags.set(value & !(u8::from(CpuFlag::B) | BIT_5));
        self
    }
}

pub struct ResultBuilder {
    state: CpuState,
    effects: Option<Effects>,
    cycles: Option<Cycles>,
}

impl ResultBuilder {
    pub fn with_effects(&mut self, effects: Effects) -> &mut Self {
        self.effects = Some(effects);
        self
    }

    pub fn with_cycles(&mut self, cycles: Cycles) -> &mut Self {
        self.cycles = Some(cycles);
        self
    }

    pub fn build(&mut self) -> StepResult {
        StepResult {
            state: self.state,
            effects: self.effects.unwrap_or(Effects::new()),
            cycles: self.cycles.unwrap_or(Cycles(4)),
        }
    }
}

pub struct StepResult {
    state: CpuState,
    effects: Effects,
    cycles: Cycles,
}

impl StepResult {
    pub fn new(state: CpuState) -> ResultBuilder {
        ResultBuilder {
            state: state,
            effects: None,
            cycles: None,
        }
    }

    pub fn effects(&self) -> Effects {
        self.effects
    }

    pub fn cycles(&self) -> Cycles {
        self.cycles
    }

    pub fn state(&self) -> &CpuState {
        &self.state
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn getters_return_what_setters_store() {
        let mut state = CpuState::default();
        state
            .set_accumulator(1)
            .set_register(CpuRegister::X, 2)
            .set_register(CpuRegister::Y, 3)
            .set_sp(4)
            .set_pc(5);
        assert_eq!(state.accumulator(), 1);
        assert_eq!(state.register(CpuRegister::X), 2);
        assert_eq!(state.register(CpuRegister::Y), 3);
        assert_eq!(state.sp(), 4);
        assert_eq!(state.pc(), 5);
    }

    #[test]
    fn set_flag_and_flag_round_trip() {
        let mut state = CpuState::default();
        state.set_flag(CpuFlag::Carry, true);
        assert!(state.flag(CpuFlag::Carry));
        state.set_flag(CpuFlag::Carry, false);
        assert!(!state.flag(CpuFlag::Carry));
    }

    #[test]
    fn push_always_sets_bit_5_and_b_only_for_brk() {
        let state = CpuState::default(); // only I set
        assert_eq!(state.flags_for_push(false), 0b0010_0100);
        assert_eq!(state.flags_for_push(true), 0b0011_0100);
    }

    #[test]
    fn restore_ignores_b_and_bit_5() {
        let mut state = CpuState::default();
        state.restore_flags(0xFF);
        assert_eq!(u8::from(state.flags), 0b1100_1111);
        assert_eq!(state.flags_for_push(false), 0xEF);
    }
}
