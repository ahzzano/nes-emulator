# Cartridge is routed by the bus, not copied into memory

The loader returns a `Cartridge` that implements `Bus`, and `SystemBus` sends `$8000-$FFFF` to it. ROM bytes are not copied into `Memory`. Writes to that range go to the cartridge, because on most mappers they are bank-switch register writes, and a one-time copy cannot model a CPU window that changes. With no cartridge plugged in, that range falls back to `Memory`, so CPU tests can still write their own reset vector.

`Cpu::new` reads the reset vector, so the cartridge must be in the bus before the CPU is built (`NES::load`).

## Considered Options

- **Copy PRG-ROM into `Memory` at `$8000`**: dropped. It works for NROM only and breaks the first bank-switched mapper.
- **`Box<dyn Mapper>` now**: deferred. There are only two boards (NROM, MMC1), and an enum is easier to include in save states (ADR 0001) than a trait object.
