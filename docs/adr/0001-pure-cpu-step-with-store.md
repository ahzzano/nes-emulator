# 0001. Pure CPU step with a separate store phase

Status: accepted. Implemented: `Cpu::fetch`/`decode`/`execute`/`step`, `CpuError`, `NES::store` and `NES::step`, and an `Interrupt` enum (NMI only; `step` panics if given one). Planned: interrupt handling, `StepResult.before`/`instruction`, `Display`, DMA stalls, save states and `Backend`.

## Context

We want to debug CPU state per instruction and to save/load the whole machine. A conventional fetch-decode-exec loop mutates the CPU and bus in place, so a failed instruction can leave partial changes, and there is no value to inspect or compare.

## Decision

- Add a fourth phase, **store**: fetch → decode → exec → store.
- `step(&Cpu, &impl Bus, Option<Interrupt>) -> Result<StepResult, CpuError>` is pure over the CPU. Reads go through side-effect-free `Bus::peek`. It returns `StepResult { before, after, instruction, effects, cycles }`.
- `store` (today `NES::store(&mut self, &StepResult)`) replays the effects in the order the instruction performed them, so side effects like clearing vblank on `$2002` happen and a dummy write stays after its read, then sets the CPU state to `after`.
- Illegal opcodes return `Err(CpuError::DecodeError(..))` and nothing changes. Unmapped reads return open-bus values, not errors.
- One step is one whole instruction (or the 7-cycle interrupt sequence). DMA stalls (`$4014`) are added by the `NES` struct, which sees the write effect.
- The PPU and APU use `tick(cycles)` and mutate themselves. They do not use step/store. The CPU never reads their state directly; they communicate through the bus and interrupt lines.
- Save states cover the whole machine (CPU, RAM, PPU, APU, mapper) via `serde` + `postcard`, taken only between instructions. Header: magic, format version (u16), ROM CRC32. Mismatch is refused with no migration. Framebuffer and audio buffers are not saved.
- Rendering backends (Raylib, SDL) sit behind a `Backend` trait and only present pixels, queue audio and poll input.

## Consequences

- CPU tests run against a mock `Bus`, and `StepResult` can be diffed against nestest.log.
- A failed step provably changes nothing.
- The `Bus` implementation must keep `peek` free of side effects and make `read` return the same value `peek` did.
- Cost: up to 4 effects per instruction (including dummy reads/writes, which have real side effects on `$2002`/`$4016`), held in a fixed-size array (no allocation).
- Opcode and operand fetches go through `peek` and are not recorded as effects.
- Exec returns final `cycles`; `step` does not patch them afterwards.

## Limits

- Instruction-level granularity: the PPU/APU see register writes up to one instruction late. Games relying on mid-instruction timing (mid-scanline scroll changes, sprite-0 polling) will need cycle-exact interleaving, which means splitting `step` into per-cycle bus effects. Deferred until a game needs it.
- Save format is not stable across versions; players must re-save after an upgrade.
