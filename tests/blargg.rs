use nes_emulator::{
    NES,
    bus::Bus,
    loader::{INesLoader, RomLoader},
};

const STATUS: u16 = 0x6000;
const SIGNATURE: [u8; 3] = [0xDE, 0xB0, 0x61];
const MESSAGE: u16 = 0x6004;
const RUNNING: u8 = 0x80;
const PASSED: u8 = 0x00;
/// Roughly two minutes of NTSC CPU time, so a ROM that never finishes fails instead of hanging.
const CYCLE_LIMIT: u64 = 200_000_000;

/// The status byte only means something once the ROM has written the signature after it.
fn status(nes: &NES) -> Option<u8> {
    let signed = (STATUS + 1..)
        .zip(SIGNATURE)
        .all(|(addr, byte)| nes.bus().peek(addr) == byte);
    signed.then(|| nes.bus().peek(STATUS))
}

fn message(nes: &NES) -> String {
    let bytes: Vec<u8> = (MESSAGE..0x8000)
        .map(|addr| nes.bus().peek(addr))
        .take_while(|&byte| byte != 0)
        .collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Where a hung ROM is looping: the PC and the instruction bytes there.
fn location(nes: &NES) -> String {
    let pc = nes.cpu().context().pc();
    let bytes = [0, 1, 2].map(|i| nes.bus().peek(pc.wrapping_add(i)));
    format!("PC ${pc:04X}: {bytes:02X?}")
}

#[test]
fn blargg_cpu_rom() {
    let rom = include_bytes!("roms/blargg/cpu.nes");
    let cart = INesLoader::parse(rom)
        .expect("INes Parser Error")
        .get_cartridge()
        .expect("UnsupportedMapper");

    let mut nes = NES::load(cart);

    let result = loop {
        if let Some(code) = status(&nes).filter(|&code| code < RUNNING) {
            break code;
        }
        assert!(
            nes.cycles().get() < CYCLE_LIMIT,
            "timed out at {}; message: {:?}",
            location(&nes),
            message(&nes)
        );
        nes.step().expect("Cpu Error");
    };

    assert_eq!(result, PASSED, "{}", message(&nes));
}
