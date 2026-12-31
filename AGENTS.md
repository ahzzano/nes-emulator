# NES Emulator 
An NES Emulator written in Rust

## Structure 

- `/src` - Source Code
- `/tests` - Where the test files live. All tests here must be integration tests using a valid test ROM
    - `/roms` - The various test roms and other related files (i.e. log files) live here

## Rules 

1. Avoid writing files that reach up to 1000+ lines. This is a sign that things in the module should be split up
2. Prefer self-documenting code over writing comments unless it's to explain a design decision or track something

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

Before finishing, run the commands in `.github/workflows/ci.yml` with the same flags.

A pre-commit hook in `.githooks/` checks formatting. Enable it once per clone: `git config core.hooksPath .githooks`.
