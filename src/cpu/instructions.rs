use crate::{
    bus::Bus,
    cpu::{
        AddressingMode, CpuRegister, CpuState, Cycles, InstructionLength, RawOpcode,
        operand::Operand,
    },
};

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
    /// The operand bytes as encoded after the opcode (little-endian, 0 if none).
    pub(super) arg: u16,
    /// The addressing mode resolved against the CPU state and bus at decode time.
    pub(super) operand: Operand,
}

/// Prints assembly syntax with the real operand bytes, e.g. `LDA $0101,X`. A branch prints
/// its resolved target.
impl std::fmt::Debug for Instruction {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        use AddressingMode::*;
        use CpuRegister::{X, Y};
        let (op, a) = (self.opcode, self.arg);
        match self.mode {
            Implicit => write!(f, "{op:?}"),
            Accumulator => write!(f, "{op:?} A"),
            Immediate => write!(f, "{op:?} #${a:02X}"),
            ZeroPage => write!(f, "{op:?} ${a:02X}"),
            Relative => write!(f, "{op:?} ${:04X}", self.operand.addr()),
            ZeroPageIndexed(X) => write!(f, "{op:?} ${a:02X},X"),
            ZeroPageIndexed(Y) => write!(f, "{op:?} ${a:02X},Y"),
            Absolute => write!(f, "{op:?} ${a:04X}"),
            AbsoluteIndexed(X) => write!(f, "{op:?} ${a:04X},X"),
            AbsoluteIndexed(Y) => write!(f, "{op:?} ${a:04X},Y"),
            Indirect => write!(f, "{op:?} (${a:04X})"),
            IndirectX => write!(f, "{op:?} (${a:02X},X)"),
            IndirectY => write!(f, "{op:?} (${a:02X}),Y"),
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
    DCP,
    DEC,
    DEX,
    DEY,
    EOR,
    INC,
    INX,
    INY,
    ISB,
    JMP,
    JSR,
    LAX,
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
    RLA,
    ROL,
    ROR,
    RRA,
    RTI,
    RTS,
    SAX,
    SBC,
    SEC,
    SED,
    SEI,
    SLO,
    SRE,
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

/// The unofficial NOPs: they read an operand (if any) and do nothing with it.
const fn is_unofficial_nop(b: u8) -> bool {
    matches!(
        b,
        0x1A | 0x3A | 0x5A | 0x7A | 0xDA | 0xFA // implied
        | 0x80 | 0x82 | 0x89 | 0xC2 | 0xE2 // immediate
        | 0x04 | 0x44 | 0x64 // zero page
        | 0x14 | 0x34 | 0x54 | 0x74 | 0xD4 | 0xF4 // zero page,X
        | 0x0C // absolute
        | 0x1C | 0x3C | 0x5C | 0x7C | 0xDC | 0xFC // absolute,X
    )
}

/// The stable `xxxxxx11` opcodes: SLO RLA SRE RRA SAX LAX DCP ISB (picked by the top three
/// bits) plus the `$EB` duplicate of SBC. The unstable ones (ANC, ALR, ARR, XAA, AXS, AHX,
/// TAS, LAS) are not supported.
const fn is_stable_illegal(b: u8) -> bool {
    let (group, mode) = (b >> 5, (b >> 2) & 0b111);
    b & 0b11 == 0b11
        && match (group, mode) {
            (7, 2) => true,
            (_, 2) | (4, 4 | 6 | 7) | (5, 6) => false,
            _ => true,
        }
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
        if is_unofficial_nop(b) {
            return Ok(NOP);
        }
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
                _ => return Err(unknown),
            }),
            // aaabbb01: aaa picks the instruction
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
            0b11 if b == 0xEB => Ok(SBC),
            0b11 if is_stable_illegal(b) => {
                Ok([SLO, RLA, SRE, RRA, SAX, LAX, DCP, ISB][usize::from(b >> 5)])
            }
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
        if is_unofficial_nop(b) {
            return Ok(match b {
                0x1A | 0x3A | 0x5A | 0x7A | 0xDA | 0xFA => Implicit,
                0x80 | 0x82 | 0x89 | 0xC2 | 0xE2 => Immediate,
                0x04 | 0x44 | 0x64 => ZeroPage,
                0x14 | 0x34 | 0x54 | 0x74 | 0xD4 | 0xF4 => ZeroPageIndexed(X),
                0x0C => Absolute,
                _ => AbsoluteIndexed(X),
            });
        }
        match b & 0b11 {
            0b00 => match b {
                0x00 | 0x08 | 0x18 | 0x28 | 0x38 | 0x40 | 0x48 | 0x58 | 0x60 | 0x68 | 0x78
                | 0x88 | 0x98 | 0xA8 | 0xB8 | 0xC8 | 0xD8 | 0xE8 | 0xF8 => Ok(Implicit),
                0x10 | 0x30 | 0x50 | 0x70 | 0x90 | 0xB0 | 0xD0 | 0xF0 => Ok(Relative),
                0x20 | 0x2C | 0x4C | 0x8C | 0xAC | 0xCC | 0xEC => Ok(Absolute),
                0x6C => Ok(Indirect),
                0x24 | 0x84 | 0xA4 | 0xC4 | 0xE4 => Ok(ZeroPage),
                0xA0 | 0xC0 | 0xE0 => Ok(Immediate),
                0x94 | 0xB4 => Ok(ZeroPageIndexed(X)),
                0xBC => Ok(AbsoluteIndexed(X)),
                _ => Err(unknown),
            },
            // aaabbb01: bbb picks the addressing mode
            0b01 => match (b >> 2) & 0b111 {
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
            0b11 if b == 0xEB => Ok(Immediate),
            0b11 if is_stable_illegal(b) => {
                let uses_y = matches!(b >> 5, 4 | 5); // SAX, LAX
                match (b >> 2) & 0b111 {
                    0 => Ok(IndirectX),
                    1 => Ok(ZeroPage),
                    3 => Ok(Absolute),
                    4 => Ok(IndirectY),
                    5 if uses_y => Ok(ZeroPageIndexed(Y)),
                    5 => Ok(ZeroPageIndexed(X)),
                    6 => Ok(AbsoluteIndexed(Y)),
                    _ if uses_y => Ok(AbsoluteIndexed(Y)),
                    _ => Ok(AbsoluteIndexed(X)),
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
    7, 6, 0, 8, 3, 3, 5, 5, 3, 2, 2, 0, 4, 4, 6, 6,
    2, 5, 0, 8, 4, 4, 6, 6, 2, 4, 2, 7, 4, 4, 7, 7,
    6, 6, 0, 8, 3, 3, 5, 5, 4, 2, 2, 0, 4, 4, 6, 6,
    2, 5, 0, 8, 4, 4, 6, 6, 2, 4, 2, 7, 4, 4, 7, 7,
    6, 6, 0, 8, 3, 3, 5, 5, 3, 2, 2, 0, 3, 4, 6, 6,
    2, 5, 0, 8, 4, 4, 6, 6, 2, 4, 2, 7, 4, 4, 7, 7,
    6, 6, 0, 8, 3, 3, 5, 5, 4, 2, 2, 0, 5, 4, 6, 6,
    2, 5, 0, 8, 4, 4, 6, 6, 2, 4, 2, 7, 4, 4, 7, 7,
    2, 6, 2, 6, 3, 3, 3, 3, 2, 2, 2, 0, 4, 4, 4, 4,
    2, 6, 0, 0, 4, 4, 4, 4, 2, 5, 2, 0, 0, 5, 0, 0,
    2, 6, 2, 6, 3, 3, 3, 3, 2, 2, 2, 0, 4, 4, 4, 4,
    2, 5, 0, 5, 4, 4, 4, 4, 2, 4, 2, 0, 4, 4, 4, 4,
    2, 6, 2, 8, 3, 3, 5, 5, 2, 2, 2, 0, 4, 4, 6, 6,
    2, 5, 0, 8, 4, 4, 6, 6, 2, 4, 2, 7, 4, 4, 7, 7,
    2, 6, 2, 8, 3, 3, 5, 5, 2, 2, 2, 2, 4, 4, 6, 6,
    2, 5, 0, 8, 4, 4, 6, 6, 2, 4, 2, 7, 4, 4, 7, 7,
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

impl RawOpcode {
    /// Decodes the opcode and resolves its operand. Pure: only `peek`s the bus.
    pub fn to_instruction<B: Bus>(
        self,
        state: &CpuState,
        bus: &B,
    ) -> Result<Instruction, DecodeError> {
        let mode = self.try_into()?;
        let at = state.pc.wrapping_add(1);
        let arg = match InstructionLength::from(mode).get() {
            2 => u16::from(bus.peek(at)),
            3 => bus.peek16(at),
            _ => 0,
        };
        Ok(Instruction {
            opcode: self.try_into()?,
            mode,
            cycles: self.try_into()?,
            arg,
            operand: Operand::resolve(state, mode, bus),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bus::SystemBus;

    fn decode(byte: u8) -> Result<Instruction, DecodeError> {
        RawOpcode(byte).to_instruction(&CpuState::default(), &SystemBus::new())
    }

    #[test]
    fn decodes_every_supported_opcode_and_the_distinct_ones_are_unique() {
        let valid: Vec<u8> = (0..=255u8).filter(|&b| decode(b).is_ok()).collect();
        // 151 official + 27 unofficial NOPs + 53 stable unofficial ops
        assert_eq!(valid.len(), 231);

        // The unofficial NOPs and $EB (= SBC #imm) are duplicates by design.
        let distinct: Vec<Instruction> = valid
            .iter()
            .filter(|&&b| !is_unofficial_nop(b) && b != 0xEB)
            .map(|&b| decode(b).unwrap())
            .collect();
        for (i, a) in distinct.iter().enumerate() {
            assert!(!distinct[i + 1..].contains(a), "duplicate {a:?}");
        }
    }

    #[test]
    fn debug_prints_the_real_operand_bytes() {
        let mut bus = SystemBus::new();
        let state = CpuState {
            pc: 0x200,
            ..Default::default()
        };
        // (program, expected)
        let cases: [(&[u8], &str); 5] = [
            (&[0xBD, 0x01, 0x01], "LDA $0101,X"),
            (&[0xA9, 0x42], "LDA #$42"),
            (&[0xA1, 0x10], "LDA ($10,X)"),
            (&[0x6C, 0x34, 0x12], "JMP ($1234)"),
            (&[0xD0, 0x10], "BNE $0212"),
        ];
        for (program, expected) in cases {
            for (i, byte) in program.iter().enumerate() {
                bus.write(0x200 + i as u16, *byte);
            }
            let instr = RawOpcode(program[0]).to_instruction(&state, &bus).unwrap();
            assert_eq!(format!("{instr:?}"), expected);
        }
    }

    #[test]
    fn decodes_mode_with_opcode() {
        let lda = decode(0xB5).unwrap();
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
    fn unofficial_opcodes_decode_to_the_reference_mnemonic_mode_and_cycles() {
        use CpuRegister::{X, Y};
        let decode = |byte: u8| {
            let raw = RawOpcode(byte);
            (
                Opcode::try_from(raw).unwrap(),
                AddressingMode::try_from(raw).unwrap(),
                Cycles::try_from(raw).unwrap().get(),
            )
        };
        assert_eq!(decode(0x03), (Opcode::SLO, AddressingMode::IndirectX, 8));
        assert_eq!(
            decode(0x3F),
            (Opcode::RLA, AddressingMode::AbsoluteIndexed(X), 7)
        );
        assert_eq!(decode(0x53), (Opcode::SRE, AddressingMode::IndirectY, 8));
        assert_eq!(decode(0x67), (Opcode::RRA, AddressingMode::ZeroPage, 5));
        assert_eq!(
            decode(0x97),
            (Opcode::SAX, AddressingMode::ZeroPageIndexed(Y), 4)
        );
        assert_eq!(decode(0xB3), (Opcode::LAX, AddressingMode::IndirectY, 5));
        assert_eq!(
            decode(0xBF),
            (Opcode::LAX, AddressingMode::AbsoluteIndexed(Y), 4)
        );
        assert_eq!(
            decode(0xDB),
            (Opcode::DCP, AddressingMode::AbsoluteIndexed(Y), 7)
        );
        assert_eq!(
            decode(0xF7),
            (Opcode::ISB, AddressingMode::ZeroPageIndexed(X), 6)
        );
        assert_eq!(decode(0xEB), (Opcode::SBC, AddressingMode::Immediate, 2));
        assert_eq!(decode(0x44), (Opcode::NOP, AddressingMode::ZeroPage, 3));
        assert_eq!(decode(0xFA), (Opcode::NOP, AddressingMode::Implicit, 2));
        assert_eq!(decode(0x82), (Opcode::NOP, AddressingMode::Immediate, 2));
        // Unstable ones stay rejected.
        for byte in [0x0B, 0x4B, 0x8B, 0x93, 0x9B, 0x9F, 0xAB, 0xBB, 0xCB] {
            assert!(Opcode::try_from(RawOpcode(byte)).is_err(), "{byte:#04X}");
        }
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
            Opcode::try_from(RawOpcode(0x0B)), // ANC is unstable, unsupported
            Err(DecodeError::IllegalOpcode(0x0B))
        ));
    }
}
