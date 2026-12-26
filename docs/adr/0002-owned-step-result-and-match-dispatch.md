# Owned StepResult, generic executors, match dispatch

Status: accepted. The per-instruction operation is superseded by ADR 0003: it now takes a `MachineBuffer` instead of `&mut CpuState`.

`exec` must return a `StepResult` that outlives the call and does not borrow the CPU, otherwise `store(&mut Cpu, …)` cannot run while the result is alive (ADR 0001). So `StepResult` owns its data (`before`, `after`, `instruction`, `effects`, final `cycles`) and has no lifetime. Effects live in a fixed array of 4, dummy accesses included, because dummy reads have side effects on `$2002`/`$4016`. Opcode and operand fetches use `peek` and are not effects.

Executors are `fn<B: Bus>(Instruction, &CpuState, &B) -> StepResult`, one per memory access shape (read, write, read-modify-write, implied, branch, control), selected by a `match` on `Opcode`. Each family takes the pure per-instruction operation as a parameter, so the effect recording, dummy accesses and cycle rules exist once per family. A shared `resolve(&CpuState, &Instruction, &B) -> Operand` turns the addressing mode into an `Operand` enum (`None`, `Accumulator`, `Immediate`, `Memory`, `Branch`); indexed `Memory` carries the address of the wasted read and whether indexing crossed a page. Cycle penalties (page cross, taken branch) are applied inside the executor, so `cycles` is final when `exec` returns; branches are ordinary executors.

## Considered Options

- **`StepResult<'a>` borrowing an `&'a [Effect]`**: dropped. Nothing owns the slice when the executor returns, and it contradicts ADR 0001's "no allocation".
- **`Executable<'a>` with `&'a self`**: dropped. It ties the result to a borrow of the CPU and blocks `store`.
- **One executor per opcode**: dropped. About 56 near-identical copies of the effect, dummy-access and cycle logic would drift apart.
- **`type Executor<B> where B: Bus` alias and a 256-entry table**: dropped. Bounds on type aliases are not enforced, and with addressing modes already decoded the table adds indirection for nothing.
- **`&dyn Bus`**: not needed. Generic `&impl Bus` works because dispatch is a `match`, not stored `fn` pointers. Fall back to `&dyn Bus` if a table is ever needed.

## Consequences

- Executors are pure and testable with a mock `Bus`.
- Addressing-mode logic exists once, in `resolve`; access-shape logic exists once per family.
- Per-instruction operations are small pure functions, testable without a bus.
- Interrupts and the nestest-style `Display` are deferred.
