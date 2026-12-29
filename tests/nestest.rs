use nes_emulator::{
    NES,
    loader::{INesLoader, RomLoader},
};

#[test]
fn nestest_rom() {
    let rom = include_bytes!("roms/nestest.nes");
    let cart = INesLoader::parse(rom)
        .expect("INes Parser Error")
        .get_cartridge()
        .expect("UnsupportedMapper");

    let mut nes = NES::load(cart);
    nes.set_automatic_mode();

    for _ in 0..8991 {
        nes.step().expect("Cpu Error");
    }
}
