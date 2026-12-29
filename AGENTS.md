# NES Emulator 
An NES Emulator written in Rust

## Structure 
- `/src` - Source Code
- `/roms` - Test roms

## Resources 

When implementing certain things, always consult the technical documentation

- CPU: https://www.nesdev.org/wiki/CPU
  - Instructions: https://www.nesdev.org/wiki/Instruction_reference
  - Interrupts: https://www.nesdev.org/wiki/CPU_interrupts
- APU: https://www.nesdev.org/wiki/APU
- PPU: https://www.nesdev.org/wiki/PPU

## Docs

- Domain terms: `GLOSSARY.md`. Entries marked *Planned* are not in the code yet.
- Decisions and invariants: `docs/adr/`. Read before touching `src/cpu/` or `src/bus.rs`. Executor design: `docs/adr/0003-machine-buffer-ops.md`.

## Checks

CI (`.github/workflows/ci.yml`) runs `cargo fmt --check`, `cargo clippy -D warnings` and `cargo test`. Run the same before finishing.
