# 0003. Ops run against a MachineBuffer

Status: accepted. Supersedes the per-instruction operation shape in ADR 0002.

## Context

ADR 0002 made each instruction a pure function `(&mut CpuState, Option<u8>) -> Option<u8>`, with the family reading the operand before the call and writing the returned byte after it. That cannot express instructions that touch memory in their own way: stack pushes and pulls (PHA, JSR, BRK), jumps and branches that set PC, and read-modify-write.

## Decision

- An `Op` is `fn(&mut MachineBuffer<B>)`. It takes no operand byte and returns none.
- `MachineBuffer` borrows a copy of the `CpuState` (made in `Family::run`), a `BusBuffer` and the resolved `Operand`. Ops read and write registers, flags, the operand and the stack through it, so each `match` arm in `execute` shows the instruction's logic. Every bus access is recorded as an `Effect` (ADR 0002).
- A `Family` owns what is the same for every instruction of that shape: the dummy reads, the cycle penalties (page cross, taken branch) and building the `StepResult`. `run` resolves the operand, advances PC by the instruction length, then calls the family. The `Op` therefore sees PC already advanced.
- `operand_rmw` does the 6502's write-back of the old value before the new one. In accumulator mode it goes through A and leaves the bus alone.
- `Branch` ops call `branch_if`, which sets PC to the target and marks the branch taken; the family adds the cycles.
- Each arm's logic stays inline in its closure. A shared helper is added only when real duplication shows up, not in advance.

## Considered Options

- **Keep `Option<u8>` in and out**: dropped. The family would need a case for every new shape (stack, jump, interrupt).
- **One executor per opcode**: still dropped, for the reasons in ADR 0002.
- **Small shared helpers per instruction group (`load`, `transfer`, `logic`)**: tried and removed. They hid the logic the `match` is meant to show.

## Consequences

- Adding an instruction is one `match` arm plus a family choice.
- Ops are testable through `execute` with a mock `Bus`, as before.
- `MachineBuffer` is `MachineBuffer<'a, 'b, B>`: the buffer borrows the bus for `'b` and is itself borrowed for the shorter `'a`.
- Interrupts and the nestest-style `Display` are still deferred. BRK reads its vector with `peek`, so that read is not an `Effect`.
