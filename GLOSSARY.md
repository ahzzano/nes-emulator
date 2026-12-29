# Glossary

| Term | Meaning |
|------|---------|
| **CpuState** | The 6502 registers (A, X, Y, SP, PC, P) plus the cycle counter. Plain data: `Clone + PartialEq + Debug + Serialize`. |
| **Bus** | Trait the CPU reads and writes through. `peek(addr)` is side-effect-free; `read`/`write` may have side effects. Real impl routes to RAM, PPU, APU, mapper. Tests use a mock. |
| **Effect** | One data access an instruction performed on the bus, dummy accesses included: `Read(addr)` or `Write(addr, value)`. Max 4 per instruction (indexed RMW: dummy read, read, dummy write, write). Opcode and operand fetches are not effects. |
| **Interrupt** | *Planned, not in code.* `Nmi`, `Irq` or `Reset`, passed into `step` as input. Produces a 7-cycle step with the same result shape as an instruction. |
| **Step** | *Planned, not in code.* Fetch → decode → exec. Pure over the CPU: `step(&Cpu, &dyn Bus, Option<Interrupt>) -> Result<StepResult, CpuError>`. Changes nothing. |
| **StepResult** | `{ state, effects, cycles }` today; `before`, `instruction` and `Display` are planned. `cycles` is final, including page-cross and branch penalties. `Display` prints a nestest-style trace line. |
| **Executor** | A function that turns an **Instruction**, the **CpuState** and the **Bus** into a **StepResult**. One per access shape (read, write, read-modify-write, implied, branch, control), parametrized by the instruction's own operation. |
| **Operand** | What an instruction acts on: nothing, the accumulator, an immediate byte, a memory address (possibly indexed), or a branch target. |
| **Store** | *Planned, not in code.* The fourth phase. `store(&mut Cpu, &mut Bus, StepResult)` replays read effects, then write effects, then sets `CpuState` to `after`. |
| **Machine** | *Planned, not in code.* Owns Cpu, Bus, Ppu, Apu. Drives the loop, adds DMA stall cycles, routes interrupt lines, ticks PPU/APU. |
| **Tick** | *Planned, not in code.* Advance the PPU (3 dots per CPU cycle, NTSC) or APU (1 per CPU cycle). No step/store; they mutate themselves. |
| **Backend** | *Planned, not in code.* Presentation layer (Raylib, SDL): `present(&Framebuffer)`, `queue_audio(&[f32])`, `poll_input()`. The core never imports it. |
| **Save state** | *Planned, not in code.* Whole-machine snapshot (CPU, RAM, PPU, APU, mapper) taken only between instructions. Header: magic + version + ROM CRC32. Excludes framebuffer and audio buffer. |
| **RawOpcode** | The opcode byte as fetched, before decoding. `Opcode`, `AddressingMode` and `Cycles` each convert from it with `TryFrom<RawOpcode>`; `RawOpcode::to_instruction(&state, &bus)` builds the **Instruction**, which owns its resolved **Operand**. |
| **Base cycles** | Cycles of an opcode before the page-cross and branch-taken penalties; indexed stores and read-modify-writes already include the fixup cycle. Stored on `Instruction.cycles` from the `BASE_CYCLES` table. The executor adds penalties to get `StepResult.cycles`. |
| **Decode agreement** | The `Opcode`, `AddressingMode` and `Cycles` conversions accept exactly the same bytes: 231 valid opcodes (151 official, 27 unofficial NOPs, 53 stable unofficial ops: SLO RLA SRE RRA SAX LAX DCP ISB and the `$EB` SBC). The unstable `xxxxxx11` bytes (ANC, ALR, ARR, XAA, AXS, AHX, TAS, LAS) fail with `IllegalOpcode`, other invalid bytes with `UnknownOpcode`. A test enforces it. |
| **MachineBuffer** | What one instruction runs against: a copy of the `CpuState`, a `BusBuffer`, and the resolved `Operand`. Ops change the state and touch memory only through it (`cpu`/`cpu_mut`, `bus`/`bus_mut`, `operand_*`, `stack_*`, `branch_if`). |
| **BusBuffer** | Wraps the bus for one instruction: values come from `peek`, every data access is recorded as an `Effect` for `store` to replay. |
| **Op** | The per-instruction logic, `fn(&mut MachineBuffer<B>)`. Reads and writes its own operand; takes and returns no byte. |
| **Family** | How an instruction touches the bus (`Read`, `Store`, `Rmw`, `Implied`, `Control`, `Branch`). Owns the dummy reads, cycle penalties and the `StepResult`; the `Op` owns everything else. |
| **iNES** | The `.nes` ROM file format: a 16-byte header (sizes, mapper number, mirroring, battery flag), an optional 512-byte trainer, PRG-ROM, then CHR-ROM. NES 2.0 is a different, extended header and is rejected. |
| **Cartridge** | The game board as the CPU sees it. Plugged into the **Bus**, which sends it the CPU addresses `$8000-$FFFF`. A 16 KiB PRG-ROM repeats across that range. Writes are ignored. |
| **PRG-ROM** | The cartridge's program code and read-only data. The CPU reads it. Sized in 16 KiB units in the header. |
| **CHR** | The cartridge's graphics tiles. Only the PPU reads them. CHR-ROM is fixed on the board; a header size of 0 means CHR-RAM, which the game fills at runtime. Sized in 8 KiB units. |
| **PRG-RAM** | Optional work RAM on the cartridge at `$6000-$7FFF`, battery-backed when the header says so. The loader reads its size (0 means 8 KiB); nothing uses it yet. |
| **Mapper** | *Planned, not in code.* The board logic that decides which part of a large PRG-ROM or CHR is visible, switched by CPU writes to `$8000+`. Only the fixed layout of mapper 0 (NROM) exists today, inside **Cartridge**. |
