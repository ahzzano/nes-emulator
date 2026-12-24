# NES Emulator 

## Resources 
When implementing certain things, always consult the technical documentation 
- CPU: https://www.nesdev.org/wiki/CPU
- APU: https://www.nesdev.org/wiki/APU
- PPU: https://www.nesdev.org/wiki/PPU

## Docs
- Domain terms: `GLOSSARY.md`
- Decisions and invariants: `docs/adr/`. Read before touching `src/cpu/` or `src/bus.rs`.

## Checks
CI (`.github/workflows/ci.yml`) runs `cargo fmt --check`, `cargo clippy -D warnings` and `cargo test`. Run the same before finishing.
