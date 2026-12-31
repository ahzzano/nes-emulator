# 0005. Dot-accurate PPU behind a single tick seam

Status: accepted. Partly implemented: PPU memory, register access to it and the lent cartridge. Planned: timing, NMI, rendering and `run_frame()`/`framebuffer()`.

## Decision

- The PPU advances one dot at a time and renders dot by dot. It never assumes it is at an instruction boundary.
- Only one place in `NES` advances it, 3 dots per CPU cycle (NTSC), after `store`.
- The framebuffer holds NES palette indices, not RGB. `NES` offers `run_frame()` and `framebuffer()`; the core never calls a `Backend`.
- The cartridge stays owned by `SystemBus`, which lends it to the PPU on each call that needs CHR or mirroring. The PPU therefore does not implement `Bus`.
- The PPU latches NMI as pending; `NES` takes it and passes it to the next `cpu.step`.

## Considered Options

- **Scanline or whole-frame rendering**: dropped in favour of accuracy.
- **PPU pushes frames to an `&impl GraphicsBackend`**: dropped. It puts presentation inside emulation and makes the core generic over it.
- **PPU owns a copy of CHR**: dropped. It breaks bank switching.
- **`Rc<RefCell<Cartridge>>`**: dropped. It complicates save states.

## Limits

The CPU still steps whole instructions (ADR 0001), so the PPU sees register accesses up to one instruction late. Two later upgrades, if a game or test ROM needs them:

1. Tick between effects during `store`. This needs each `Effect` to carry its cycle offset. It times writes precisely, but read values are still peeked during `step`, before any tick.
2. Make the CPU cycle-stepped. This also fixes reads, but replaces the step/store design of ADR 0001 and rewrites the executor.
