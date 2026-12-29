use super::*;
use crate::bus::Effect;
use crate::cpu::test_support::{MockBus, state_at};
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
