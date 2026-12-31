use std::ops::Add;

use serde::Serialize;

use crate::{
    bus::{Bus, Effects},
    cpu::instructions::{DecodeError, Instruction},
};

pub(crate) mod executor;
pub mod instructions;
pub mod operand;
#[cfg(test)]
mod test_support;

pub enum Interrupt {
    NMI,
}

#[derive(Debug)]
pub enum CpuError {
    DecodeError(DecodeError),
}

pub struct InstructionLength(u8);
#[derive(Clone, Copy)]
pub struct RawOpcode(u8);

impl From<u8> for RawOpcode {
    fn from(byte: u8) -> Self {
        Self(byte)
    }
}

impl InstructionLength {
    pub fn get(&self) -> u8 {
        self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cycles(u8);

impl Cycles {
    pub fn get(&self) -> u8 {
        self.0
    }
}

/// CPU cycles elapsed since power-on: a running total, unlike `Cycles`, the cost of one step.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct CycleCount(u64);

impl CycleCount {
    pub fn get(&self) -> u64 {
        self.0
    }
}

impl Add<Cycles> for CycleCount {
    type Output = CycleCount;

    fn add(self, rhs: Cycles) -> Self::Output {
        Self(self.0 + u64::from(rhs.get()))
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

const RESET_VECTOR: u16 = 0xFFFC;

/// Cycles the reset sequence takes, at power-on and on every later reset.
const RESET_CYCLES: Cycles = Cycles(7);

pub struct Cpu {
    state: CpuState,
}

impl Cpu {
    /// Instantiates a new Cpu instance
    ///
    /// Default values specified in https://www.nesdev.org/wiki/CPU_power_up_state
    pub fn new(bus: &impl Bus) -> Self {
        let mut state = CpuState {
            sp: 0xFD,
            cycles: CycleCount::default() + RESET_CYCLES,
            ..CpuState::default()
        };
        state.set_pc(bus.peek16(RESET_VECTOR));
        Self { state }
    }

    /// Jumps to the address stored at the reset vector, sets I, drops SP by 3 and takes 7 cycles.
    #[must_use]
    pub fn reset(self, bus: &impl Bus) -> Self {
        let mut state = self.state;
        state
            .set_sp(state.sp.wrapping_sub(3))
            .set_pc(bus.peek16(RESET_VECTOR))
            .set_flag(CpuFlag::InterruptDisable, true);
        state.cycles = state.cycles + RESET_CYCLES;
        Self { state }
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

    pub fn decode(&self, opcode: RawOpcode, bus: &impl Bus) -> Result<Instruction, DecodeError> {
        opcode.to_instruction(&self.state, bus)
    }

    pub fn execute(&self, instr: Instruction, bus: &impl Bus) -> StepResult {
        executor::execute(instr, &self.state, bus)
    }

    pub fn step(
        &self,
        bus: &impl Bus,
        interrupt: Option<Interrupt>,
    ) -> Result<StepResult, CpuError> {
        // Dropping it silently would lose NMIs once the PPU exists.
        match interrupt {
            Some(Interrupt::NMI) => Ok(executor::nmi(&self.state, bus)),
            None => {
                let current = self.fetch(bus);
                let decoded = self
                    .decode(RawOpcode(current), bus)
                    .map_err(CpuError::DecodeError)?;
                let result = self.execute(decoded, bus);

                Ok(result)
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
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
    pub fn flag(&self, flag: CpuFlag) -> bool {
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

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct CpuState {
    accumulator: u8,
    x: u8,
    y: u8,
    sp: u8,
    pc: u16,
    flags: FlagRegister,
    /// CPU cycles elapsed since power-on.
    cycles: CycleCount,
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
    pub fn cycles(&self) -> CycleCount {
        self.cycles
    }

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
        self.flags.flag(flag)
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
    effects: Effects,
    cycles: Cycles,
}

impl ResultBuilder {
    pub fn with_effects(&mut self, effects: Effects) -> &mut Self {
        self.effects = effects;
        self
    }

    pub fn build(&mut self) -> StepResult {
        StepResult {
            state: self.state,
            effects: self.effects,
            cycles: self.cycles,
        }
    }
}

pub struct StepResult {
    state: CpuState,
    effects: Effects,
    cycles: Cycles,
}

impl StepResult {
    /// `cycles` is final, penalties included. Effects default to none.
    pub fn builder(state: CpuState, cycles: Cycles) -> ResultBuilder {
        ResultBuilder {
            state: CpuState {
                cycles: state.cycles + cycles,
                ..state
            },
            effects: Effects::new(),
            cycles,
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
    use crate::{
        bus::{Effect, SystemBus},
        cpu::test_support::{MockBus, state_at},
    };

    fn bus_with_reset_vector(target: u16) -> SystemBus {
        let mut bus = SystemBus::new();
        let [lo, hi] = target.to_le_bytes();
        bus.write(RESET_VECTOR, lo);
        bus.write(RESET_VECTOR + 1, hi);
        bus
    }

    #[test]
    fn new_loads_pc_from_the_reset_vector() {
        let cpu = Cpu::new(&bus_with_reset_vector(0x8000));
        assert_eq!(cpu.context().pc, 0x8000);
        assert_eq!(cpu.context().sp, 0xFD);
    }

    #[test]
    fn reset_loads_pc_from_the_vector_drops_sp_and_sets_interrupt_disable() {
        let mut cpu = Cpu::new(&bus_with_reset_vector(0x8000));
        let mut state = cpu.context();
        state.set_flag(CpuFlag::InterruptDisable, false);
        cpu.apply(state);

        let cpu = cpu.reset(&bus_with_reset_vector(0xC000));

        assert_eq!(cpu.context().pc, 0xC000);
        assert_eq!(cpu.context().sp, 0xFA);
        assert_eq!(cpu.context().cycles().get(), 14);
        assert!(cpu.context().flag(CpuFlag::InterruptDisable));
    }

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

    fn nmi_from(state: CpuState) -> StepResult {
        let mut bus = MockBus::new();
        bus.load(0xFFFA, &[0x34, 0x12]);
        let mut cpu = Cpu::new(&bus);
        cpu.apply(state);
        cpu.step(&bus, Some(Interrupt::NMI)).unwrap()
    }

    #[test]
    fn nmi_pushes_pc_and_flags_then_jumps_through_the_vector() {
        let mut state = state_at(0xABCD);
        state
            .set_sp(0xFD)
            .set_flag(CpuFlag::InterruptDisable, false)
            .set_flag(CpuFlag::Carry, true);

        let result = nmi_from(state);

        let pushed: Vec<Effect> = result.effects().iter().copied().collect();
        assert_eq!(
            pushed,
            [
                Effect::Write {
                    addr: 0x01FD,
                    value: 0xAB
                },
                Effect::Write {
                    addr: 0x01FC,
                    value: 0xCD
                },
                // Bit 5 and Carry set; B and the old I flag clear.
                Effect::Write {
                    addr: 0x01FB,
                    value: 0b0010_0001
                },
            ]
        );
        assert_eq!(result.state().pc(), 0x1234);
        assert_eq!(result.state().sp(), 0xFA);
        assert!(result.state().flag(CpuFlag::InterruptDisable));
        assert!(result.state().flag(CpuFlag::Carry));
        assert_eq!(result.cycles().get(), 7);
        assert_eq!(result.state().cycles().get(), 7);
    }

    #[test]
    fn nmi_is_taken_with_interrupts_disabled_and_wraps_the_stack() {
        let mut state = state_at(0x8000);
        state.set_sp(0x00).set_flag(CpuFlag::InterruptDisable, true);

        let result = nmi_from(state);

        let addrs: Vec<u16> = result
            .effects()
            .iter()
            .map(|effect| match *effect {
                Effect::Read { addr } | Effect::Write { addr, .. } => addr,
            })
            .collect();
        assert_eq!(addrs, [0x0100, 0x01FF, 0x01FE]);
        assert_eq!(result.state().pc(), 0x1234);
        assert_eq!(result.state().sp(), 0xFD);
    }
}
