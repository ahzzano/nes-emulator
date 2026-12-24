use crate::{
    bus::Bus,
    cpu::{AddressingMode, CpuRegister, CpuState, StepResult},
};
/// Instruction Reference can be found here: https://www.nesdev.org/wiki/Instruction_reference

#[derive(Debug)]
pub struct Operand {
    pub addr: Option<u16>,
    pub page_crossed: bool,
    pub dummy: Option<u16>,
}

fn crossed(a: u16, b: u16) -> bool {
    a & 0xFF00 != b & 0xFF00
}

impl Operand {
    pub fn at(addr: u16) -> Self {
        Self {
            addr: Some(addr),
            page_crossed: false,
            dummy: None,
        }
    }

    /// `dummy` is the address the CPU reads before it fixes up the high byte.
    pub fn indexed(base: u16, index: u8) -> Self {
        let addr = base.wrapping_add(u16::from(index));
        Self {
            addr: Some(addr),
            page_crossed: crossed(base, addr),
            dummy: Some((base & 0xFF00) | (addr & 0x00FF)),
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
            AddressingMode::Implicit | AddressingMode::Accumulator => Self {
                addr: None,
                page_crossed: false,
                dummy: None,
            },
            AddressingMode::Immediate => Self::at(arg),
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
                Self {
                    addr: Some(target),
                    page_crossed: crossed(next, target),
                    dummy: None,
                }
            }
        }
    }
}

#[derive(Debug)]
pub enum DecodeError {
    UnknownOpcode(u8),
    IllegalOpcode(u8),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Instruction {
    pub(super) opcode: Opcode,
    pub(super) mode: AddressingMode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Opcode {
    ADC,
    AND,
    ASL,
    BCC,
    BCS,
    BEQ,
    BIT,
    BMI,
    BNE,
    BPL,
    BRK,
    BVC,
    BVS,
    CLC,
    CLD,
    CLI,
    CLV,
    CMP,
    CPX,
    CPY,
    DEC,
    DEX,
    DEY,
    EOR,
    INC,
    INX,
    INY,
    JMP,
    JSR,
    LDA,
    LDX,
    LDY,
    LSR,
    NOP,
    ORA,
    PHA,
    PHP,
    PLA,
    PLP,
    ROL,
    ROR,
    RTI,
    RTS,
    SBC,
    SEC,
    SED,
    SEI,
    STA,
    STX,
    STY,
    TAX,
    TAY,
    TSX,
    TXA,
    TXS,
    TYA,
}

/// Decoding Proper
///
/// An opcode byte decodes to exactly one mnemonic + addressing mode.
/// Reference: https://www.nesdev.org/wiki/CPU_unofficial_opcodes
impl TryFrom<u8> for Instruction {
    type Error = DecodeError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        use AddressingMode::*;
        use CpuRegister::{X, Y};
        use Opcode::*;

        let unknown = DecodeError::UnknownOpcode(value);
        let (opcode, mode) = match value & 0b11 {
            0b00 => match value {
                0x00 => (BRK, Implicit),
                0x08 => (PHP, Implicit),
                0x18 => (CLC, Implicit),
                0x28 => (PLP, Implicit),
                0x38 => (SEC, Implicit),
                0x40 => (RTI, Implicit),
                0x48 => (PHA, Implicit),
                0x58 => (CLI, Implicit),
                0x60 => (RTS, Implicit),
                0x68 => (PLA, Implicit),
                0x78 => (SEI, Implicit),
                0x88 => (DEY, Implicit),
                0x98 => (TYA, Implicit),
                0xA8 => (TAY, Implicit),
                0xB8 => (CLV, Implicit),
                0xC8 => (INY, Implicit),
                0xD8 => (CLD, Implicit),
                0xE8 => (INX, Implicit),
                0xF8 => (SED, Implicit),
                0x10 => (BPL, Relative),
                0x30 => (BMI, Relative),
                0x50 => (BVC, Relative),
                0x70 => (BVS, Relative),
                0x90 => (BCC, Relative),
                0xB0 => (BCS, Relative),
                0xD0 => (BNE, Relative),
                0xF0 => (BEQ, Relative),
                0x20 => (JSR, Absolute),
                0x24 => (BIT, ZeroPage),
                0x2C => (BIT, Absolute),
                0x4C => (JMP, Absolute),
                0x6C => (JMP, Indirect),
                0x84 => (STY, ZeroPage),
                0x94 => (STY, ZeroPageIndexed(X)),
                0x8C => (STY, Absolute),
                0xA0 => (LDY, Immediate),
                0xA4 => (LDY, ZeroPage),
                0xB4 => (LDY, ZeroPageIndexed(X)),
                0xAC => (LDY, Absolute),
                0xBC => (LDY, AbsoluteIndexed(X)),
                0xC0 => (CPY, Immediate),
                0xC4 => (CPY, ZeroPage),
                0xCC => (CPY, Absolute),
                0xE0 => (CPX, Immediate),
                0xE4 => (CPX, ZeroPage),
                0xEC => (CPX, Absolute),
                // Unofficial NOPs
                0x04 => (NOP, ZeroPage),
                0x14 => (NOP, ZeroPageIndexed(X)),
                0x0C => (NOP, Absolute),
                0x1C => (NOP, AbsoluteIndexed(X)),
                _ => return Err(unknown),
            },
            // aaabbb01: aaa picks the instruction, bbb the addressing mode
            0b01 => {
                let opcode = [ORA, AND, EOR, ADC, STA, LDA, CMP, SBC][usize::from(value >> 5)];
                let mode = match (opcode, (value >> 2) & 0b111) {
                    (STA, 2) => return Err(unknown), // STA #imm doesn't exist
                    (_, 0) => IndirectX,
                    (_, 1) => ZeroPage,
                    (_, 2) => Immediate,
                    (_, 3) => Absolute,
                    (_, 4) => IndirectY,
                    (_, 5) => ZeroPageIndexed(X),
                    (_, 6) => AbsoluteIndexed(Y),
                    _ => AbsoluteIndexed(X),
                };
                (opcode, mode)
            }
            0b10 => match value {
                0x8A => (TXA, Implicit),
                0x9A => (TXS, Implicit),
                0xAA => (TAX, Implicit),
                0xBA => (TSX, Implicit),
                0xCA => (DEX, Implicit),
                0xEA => (NOP, Implicit),
                _ => {
                    let opcode = [ASL, ROL, LSR, ROR, STX, LDX, DEC, INC][usize::from(value >> 5)];
                    let mode = match (opcode, (value >> 2) & 0b111) {
                        (LDX, 0) => Immediate,
                        (_, 1) => ZeroPage,
                        (ASL | ROL | LSR | ROR, 2) => Accumulator,
                        (_, 3) => Absolute,
                        (STX | LDX, 5) => ZeroPageIndexed(Y),
                        (_, 5) => ZeroPageIndexed(X),
                        (LDX, 7) => AbsoluteIndexed(Y),
                        (STX, 7) => return Err(unknown), // SHX is unofficial
                        (_, 7) => AbsoluteIndexed(X),
                        _ => return Err(unknown),
                    };
                    (opcode, mode)
                }
            },
            _ => return Err(DecodeError::IllegalOpcode(value)),
        };
        Ok(Instruction { opcode, mode })
    }
}

pub type Executor<B> = fn(instruction: Instruction, state: &CpuState, bus: &B) -> StepResult;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_every_official_opcode_to_a_unique_instruction() {
        let decoded: Vec<Instruction> = (0..=255u8)
            .filter_map(|byte| Instruction::try_from(byte).ok())
            .collect();

        for (i, a) in decoded.iter().enumerate() {
            assert!(!decoded[i + 1..].contains(a), "duplicate {a:?}");
        }
        // 151 official + 4 unofficial NOPs
        assert_eq!(decoded.len(), 155);
    }

    #[test]
    fn decodes_mode_with_opcode() {
        let lda = Instruction::try_from(0xB5).unwrap();
        assert_eq!(lda.opcode, Opcode::LDA);
        assert_eq!(lda.mode, AddressingMode::ZeroPageIndexed(CpuRegister::X));
    }
}
