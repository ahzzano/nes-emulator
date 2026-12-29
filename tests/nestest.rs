use nes_emulator::{
    NES,
    cpu::CpuRegister,
    loader::{INesLoader, RomLoader},
};

/// The CPU state at the start of one `nestest.log` line.
#[derive(Debug, PartialEq, Eq)]
struct LogLine {
    pc: u16,
    a: u8,
    x: u8,
    y: u8,
    p: u8,
    sp: u8,
    cyc: u64,
}

/// `C000  4C F5 C5  JMP $C5F5   A:00 X:00 Y:00 P:24 SP:FD PPU:  0, 21 CYC:7`
/// PC is the first four hex digits; the registers are `KEY:VALUE` tokens (hex, but CYC is decimal).
fn parse(line: &str) -> LogLine {
    let mut parsed = LogLine {
        pc: u16::from_str_radix(&line[..4], 16).unwrap(),
        a: 0,
        x: 0,
        y: 0,
        p: 0,
        sp: 0,
        cyc: 0,
    };
    let hex = |v: &str| u8::from_str_radix(v, 16).unwrap();
    for token in line.split_whitespace() {
        let Some((key, value)) = token.split_once(':') else {
            continue;
        };
        match key {
            "A" => parsed.a = hex(value),
            "X" => parsed.x = hex(value),
            "Y" => parsed.y = hex(value),
            "P" => parsed.p = hex(value),
            "SP" => parsed.sp = hex(value),
            "CYC" => parsed.cyc = value.parse().unwrap(),
            _ => {} // PPU and anything in the disassembly
        }
    }
    parsed
}

fn snapshot(nes: &NES) -> LogLine {
    let cpu = nes.cpu().context();
    LogLine {
        pc: cpu.pc(),
        a: cpu.accumulator(),
        x: cpu.register(CpuRegister::X),
        y: cpu.register(CpuRegister::Y),
        p: cpu.flags_for_push(false),
        sp: cpu.sp(),
        cyc: nes.cycles().get(),
    }
}

#[test]
fn nestest_rom() {
    let rom = include_bytes!("roms/nestest.nes");
    let cart = INesLoader::parse(rom)
        .expect("INes Parser Error")
        .get_cartridge()
        .expect("UnsupportedMapper");

    let mut nes = NES::load(cart);
    nes.set_automatic_mode();

    for (i, line) in include_str!("roms/nestest.log").lines().enumerate() {
        assert_eq!(snapshot(&nes), parse(line), "line {}: {line}", i + 1);
        nes.step().expect("Cpu Error");
    }
}
