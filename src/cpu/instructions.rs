use crate::{
    bus::Bus,
    cpu::{AddressingMode, CpuRegister, CpuState, Cycles, RawOpcode, StepResult},
};

#[derive(Debug, Clone, Copy)]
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

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Instruction {
    pub(super) opcode: Opcode,
    pub(super) mode: AddressingMode,
    /// Base cycles, before the page-cross and branch penalties.
    pub(super) cycles: Cycles,
}

/// Prints assembly syntax, e.g. `ADC #$nn`. Operand bytes aren't part of an
/// `Instruction`, so they show as `nn` placeholders.
impl std::fmt::Debug for Instruction {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        use AddressingMode::*;
        use CpuRegister::{X, Y};
        let op = self.opcode;
        match self.mode {
            Implicit => write!(f, "{op:?}"),
            Accumulator => write!(f, "{op:?} A"),
            Immediate => write!(f, "{op:?} #$nn"),
            ZeroPage | Relative => write!(f, "{op:?} $nn"),
            ZeroPageIndexed(X) => write!(f, "{op:?} $nn,X"),
            ZeroPageIndexed(Y) => write!(f, "{op:?} $nn,Y"),
            Absolute => write!(f, "{op:?} $nnnn"),
            AbsoluteIndexed(X) => write!(f, "{op:?} $nnnn,X"),
            AbsoluteIndexed(Y) => write!(f, "{op:?} $nnnn,Y"),
            Indirect => write!(f, "{op:?} ($nnnn)"),
            IndirectX => write!(f, "{op:?} ($nn,X)"),
            IndirectY => write!(f, "{op:?} ($nn),Y"),
        }
    }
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

/// Decoding: every opcode byte maps to one mnemonic, one addressing mode and one base
/// cycle count. The three conversions below must agree on which bytes are valid.
/// Reference: https://www.nesdev.org/wiki/CPU_unofficial_opcodes
impl TryFrom<RawOpcode> for Opcode {
    type Error = DecodeError;

    fn try_from(raw: RawOpcode) -> Result<Self, Self::Error> {
        use Opcode::*;
        let b = raw.0;
        let unknown = DecodeError::UnknownOpcode(b);
        match b & 0b11 {
            0b00 => Ok(match b {
                0x00 => BRK,
                0x08 => PHP,
                0x18 => CLC,
                0x28 => PLP,
                0x38 => SEC,
                0x40 => RTI,
                0x48 => PHA,
                0x58 => CLI,
                0x60 => RTS,
                0x68 => PLA,
                0x78 => SEI,
                0x88 => DEY,
                0x98 => TYA,
                0xA8 => TAY,
                0xB8 => CLV,
                0xC8 => INY,
                0xD8 => CLD,
                0xE8 => INX,
                0xF8 => SED,
                0x10 => BPL,
                0x30 => BMI,
                0x50 => BVC,
                0x70 => BVS,
                0x90 => BCC,
                0xB0 => BCS,
                0xD0 => BNE,
                0xF0 => BEQ,
                0x20 => JSR,
                0x24 | 0x2C => BIT,
                0x4C | 0x6C => JMP,
                0x84 | 0x94 | 0x8C => STY,
                0xA0 | 0xA4 | 0xB4 | 0xAC | 0xBC => LDY,
                0xC0 | 0xC4 | 0xCC => CPY,
                0xE0 | 0xE4 | 0xEC => CPX,
                // Unofficial NOPs
                0x04 | 0x14 | 0x0C | 0x1C => NOP,
                _ => return Err(unknown),
            }),
            // aaabbb01: aaa picks the instruction
            0b01 if b == 0x89 => Err(unknown), // STA #imm doesn't exist
            0b01 => Ok([ORA, AND, EOR, ADC, STA, LDA, CMP, SBC][usize::from(b >> 5)]),
            0b10 => match b {
                0x8A => Ok(TXA),
                0x9A => Ok(TXS),
                0xAA => Ok(TAX),
                0xBA => Ok(TSX),
                0xCA => Ok(DEX),
                0xEA => Ok(NOP),
                _ => {
                    let opcode = [ASL, ROL, LSR, ROR, STX, LDX, DEC, INC][usize::from(b >> 5)];
                    match ((b >> 2) & 0b111, opcode) {
                        (0, LDX) | (1 | 3 | 5, _) | (2, ASL | ROL | LSR | ROR) => Ok(opcode),
                        (7, STX) => Err(unknown), // SHX is unofficial
                        (7, _) => Ok(opcode),
                        _ => Err(unknown),
                    }
                }
            },
            _ => Err(DecodeError::IllegalOpcode(b)),
        }
    }
}

impl TryFrom<RawOpcode> for AddressingMode {
    type Error = DecodeError;

    fn try_from(raw: RawOpcode) -> Result<Self, Self::Error> {
        use AddressingMode::*;
        use CpuRegister::{X, Y};
        let b = raw.0;
        let unknown = DecodeError::UnknownOpcode(b);
        match b & 0b11 {
            0b00 => match b {
                0x00 | 0x08 | 0x18 | 0x28 | 0x38 | 0x40 | 0x48 | 0x58 | 0x60 | 0x68 | 0x78
                | 0x88 | 0x98 | 0xA8 | 0xB8 | 0xC8 | 0xD8 | 0xE8 | 0xF8 => Ok(Implicit),
                0x10 | 0x30 | 0x50 | 0x70 | 0x90 | 0xB0 | 0xD0 | 0xF0 => Ok(Relative),
                0x20 | 0x2C | 0x4C | 0x8C | 0xAC | 0xCC | 0xEC | 0x0C => Ok(Absolute),
                0x6C => Ok(Indirect),
                0x24 | 0x84 | 0xA4 | 0xC4 | 0xE4 | 0x04 => Ok(ZeroPage),
                0xA0 | 0xC0 | 0xE0 => Ok(Immediate),
                0x94 | 0xB4 | 0x14 => Ok(ZeroPageIndexed(X)),
                0xBC | 0x1C => Ok(AbsoluteIndexed(X)),
                _ => Err(unknown),
            },
            // aaabbb01: bbb picks the addressing mode
            0b01 => match (b >> 2) & 0b111 {
                2 if b == 0x89 => Err(unknown), // STA #imm doesn't exist
                0 => Ok(IndirectX),
                1 => Ok(ZeroPage),
                2 => Ok(Immediate),
                3 => Ok(Absolute),
                4 => Ok(IndirectY),
                5 => Ok(ZeroPageIndexed(X)),
                6 => Ok(AbsoluteIndexed(Y)),
                _ => Ok(AbsoluteIndexed(X)),
            },
            0b10 => {
                let uses_y = matches!(b >> 5, 4 | 5); // STX, LDX
                match (b, (b >> 2) & 0b111) {
                    (0x8A | 0x9A | 0xAA | 0xBA | 0xCA | 0xEA, _) => Ok(Implicit),
                    (0xA2, 0) => Ok(Immediate),
                    (_, 1) => Ok(ZeroPage),
                    (_, 2) if b >> 5 < 4 => Ok(Accumulator),
                    (_, 3) => Ok(Absolute),
                    (_, 5) if uses_y => Ok(ZeroPageIndexed(Y)),
                    (_, 5) => Ok(ZeroPageIndexed(X)),
                    (0x9E, 7) => Err(unknown), // SHX is unofficial
                    (_, 7) if uses_y => Ok(AbsoluteIndexed(Y)),
                    (_, 7) => Ok(AbsoluteIndexed(X)),
                    _ => Err(unknown),
                }
            }
            _ => Err(DecodeError::IllegalOpcode(b)),
        }
    }
}

/// Base cycles per opcode byte (0 = not a valid opcode), laid out as the nesdev opcode
/// matrix: row = high nibble, column = low nibble. Excludes the page-cross and
/// branch-taken penalties; indexed stores and read-modify-writes already include the
/// fixup cycle.
#[rustfmt::skip]
const BASE_CYCLES: [u8; 256] = [
    7, 6, 0, 0, 3, 3, 5, 0, 3, 2, 2, 0, 4, 4, 6, 0,
    2, 5, 0, 0, 4, 4, 6, 0, 2, 4, 0, 0, 4, 4, 7, 0,
    6, 6, 0, 0, 3, 3, 5, 0, 4, 2, 2, 0, 4, 4, 6, 0,
    2, 5, 0, 0, 0, 4, 6, 0, 2, 4, 0, 0, 0, 4, 7, 0,
    6, 6, 0, 0, 0, 3, 5, 0, 3, 2, 2, 0, 3, 4, 6, 0,
    2, 5, 0, 0, 0, 4, 6, 0, 2, 4, 0, 0, 0, 4, 7, 0,
    6, 6, 0, 0, 0, 3, 5, 0, 4, 2, 2, 0, 5, 4, 6, 0,
    2, 5, 0, 0, 0, 4, 6, 0, 2, 4, 0, 0, 0, 4, 7, 0,
    0, 6, 0, 0, 3, 3, 3, 0, 2, 0, 2, 0, 4, 4, 4, 0,
    2, 6, 0, 0, 4, 4, 4, 0, 2, 5, 2, 0, 0, 5, 0, 0,
    2, 6, 2, 0, 3, 3, 3, 0, 2, 2, 2, 0, 4, 4, 4, 0,
    2, 5, 0, 0, 4, 4, 4, 0, 2, 4, 2, 0, 4, 4, 4, 0,
    2, 6, 0, 0, 3, 3, 5, 0, 2, 2, 2, 0, 4, 4, 6, 0,
    2, 5, 0, 0, 0, 4, 6, 0, 2, 4, 0, 0, 0, 4, 7, 0,
    2, 6, 0, 0, 3, 3, 5, 0, 2, 2, 2, 0, 4, 4, 6, 0,
    2, 5, 0, 0, 0, 4, 6, 0, 2, 4, 0, 0, 0, 4, 7, 0,
];

impl TryFrom<RawOpcode> for Cycles {
    type Error = DecodeError;

    fn try_from(raw: RawOpcode) -> Result<Self, Self::Error> {
        match BASE_CYCLES[raw.0 as usize] {
            0 if raw.0 & 0b11 == 0b11 => Err(DecodeError::IllegalOpcode(raw.0)),
            0 => Err(DecodeError::UnknownOpcode(raw.0)),
            cycles => Ok(Cycles(cycles)),
        }
    }
}

impl TryFrom<RawOpcode> for Instruction {
    type Error = DecodeError;

    fn try_from(raw: RawOpcode) -> Result<Self, Self::Error> {
        Ok(Instruction {
            opcode: raw.try_into()?,
            mode: raw.try_into()?,
            cycles: raw.try_into()?,
        })
    }
}

pub type Executor<B> = fn(instruction: Instruction, state: &CpuState, bus: &B) -> StepResult;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_every_official_opcode_to_a_unique_instruction() {
        let decoded: Vec<Instruction> = (0..=255u8)
            .filter_map(|byte| Instruction::try_from(RawOpcode(byte)).ok())
            .collect();

        for (i, a) in decoded.iter().enumerate() {
            assert!(!decoded[i + 1..].contains(a), "duplicate {a:?}");
        }
        // 151 official + 4 unofficial NOPs
        assert_eq!(decoded.len(), 155);
    }

    #[test]
    fn decodes_mode_with_opcode() {
        let lda = Instruction::try_from(RawOpcode(0xB5)).unwrap();
        assert_eq!(lda.opcode, Opcode::LDA);
        assert_eq!(lda.mode, AddressingMode::ZeroPageIndexed(CpuRegister::X));
    }

    #[test]
    fn opcode_mode_and_cycles_agree_on_which_bytes_are_valid() {
        for byte in 0..=255u8 {
            let raw = RawOpcode(byte);
            let results = (
                Opcode::try_from(raw).is_ok(),
                AddressingMode::try_from(raw).is_ok(),
                Cycles::try_from(raw).is_ok(),
            );
            assert!(
                results == (true, true, true) || results == (false, false, false),
                "{byte:#04X}: {results:?}"
            );
        }
    }

    #[test]
    fn base_cycles_match_the_reference() {
        let cycles = |byte: u8| Cycles::try_from(RawOpcode(byte)).unwrap().get();
        assert_eq!(cycles(0x00), 7); // BRK
        assert_eq!(cycles(0x20), 6); // JSR
        assert_eq!(cycles(0x4C), 3); // JMP abs
        assert_eq!(cycles(0x6C), 5); // JMP (ind)
        assert_eq!(cycles(0x48), 3); // PHA
        assert_eq!(cycles(0x68), 4); // PLA
        assert_eq!(cycles(0xEA), 2); // NOP
        assert_eq!(cycles(0xA9), 2); // LDA #
        assert_eq!(cycles(0xBD), 4); // LDA abs,X
        assert_eq!(cycles(0xB1), 5); // LDA (zp),Y
        assert_eq!(cycles(0xA1), 6); // LDA (zp,X)
        assert_eq!(cycles(0x85), 3); // STA zp
        assert_eq!(cycles(0x9D), 5); // STA abs,X
        assert_eq!(cycles(0x91), 6); // STA (zp),Y
        assert_eq!(cycles(0x0A), 2); // ASL A
        assert_eq!(cycles(0x06), 5); // ASL zp
        assert_eq!(cycles(0x0E), 6); // ASL abs
        assert_eq!(cycles(0x1E), 7); // ASL abs,X
        assert_eq!(cycles(0xD0), 2); // BNE
    }

    #[test]
    fn modes_match_the_reference() {
        use CpuRegister::{X, Y};
        let mode = |byte: u8| AddressingMode::try_from(RawOpcode(byte)).unwrap();
        assert_eq!(mode(0xB6), AddressingMode::ZeroPageIndexed(Y)); // LDX zp,Y
        assert_eq!(mode(0x96), AddressingMode::ZeroPageIndexed(Y)); // STX zp,Y
        assert_eq!(mode(0xBE), AddressingMode::AbsoluteIndexed(Y)); // LDX abs,Y
        assert_eq!(mode(0xD6), AddressingMode::ZeroPageIndexed(X)); // DEC zp,X
        assert_eq!(mode(0x4A), AddressingMode::Accumulator);
        assert!(AddressingMode::try_from(RawOpcode(0x9E)).is_err()); // SHX
        assert!(matches!(
            Opcode::try_from(RawOpcode(0x03)),
            Err(DecodeError::IllegalOpcode(0x03))
        ));
    }
}
