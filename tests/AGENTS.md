# Integration Tests 
## Current Test Roms 

| ROM | Mapper | Test | How it reports |
|-----|--------|------|----------------|
| `roms/nestest.nes` | 0 | `nestest.rs` | CPU state before each instruction matches `roms/nestest.log`, starting at `$C000` |
| `roms/blargg/cpu.nes` | 1 | `blargg.rs` | Status at `$6000` (`$80` running, `$00` pass), valid once `$6001-$6003` is `DE B0 61`; text at `$6004` |

`blargg.rs` is currently expected to fail (it waits on the PPU vblank flag at `$2002`); do not ignore it.
