# NES Emulator Plan

## Objective

Build a deterministic NES emulator in modern Rust, first as a headless core and later with a browser/WebAssembly frontend.

## Initial Scope

The first milestone targets:

- NTSC NES hardware
- iNES ROM loading
- Mapper 0 (NROM)
- Standard controllers
- Official 6502 instructions and interrupts
- Headless framebuffer output and automated tests

Later work may add audio, additional mappers, undocumented opcodes, save states, and frontend adapters.

## Architecture

| Module | Responsibility | Interface |
| --- | --- | --- |
| `Nes` | Owns the machine, coordinates time, and routes memory accesses | Reset, load ROM, step, and run-frame operations |
| `Cpu` | Implements 6502 registers, flags, instructions, interrupts, and cycle counts | Execute an instruction and report elapsed cycles |
| `Ppu` | Implements PPU registers, memory, OAM, rendering, timing, NMI, and framebuffer output | Register access, clock advancement, and framebuffer access |
| `Apu` | Implements audio channels and frame sequencing | Register access, clock advancement, and audio output |
| `Cartridge` | Parses iNES files and provides PRG/CHR memory, mirroring, and mapper behavior | Cartridge reads, writes, and mirroring information |
| `Input` | Stores controller state and handles serial controller reads | Controller state updates and controller reads |

Keep browser and native adapters outside the core. Avoid introducing traits or additional modules until they have a concrete use.

## Execution Model

- Use explicit cycle counters and wrapping arithmetic.
- For NTSC timing, the CPU runs at approximately 1.79 MHz, the PPU advances three dots per CPU cycle, and a frame contains 341 dots by 262 scanlines.
- Start with instruction-level CPU execution and advance the other modules by the reported cycle count.
- Treat this as an initial compatibility milestone, not a fully cycle-accurate implementation. Refine the stepping model if test ROMs require finer timing.
- Let the top-level `Nes` module coordinate mutable access to avoid cyclic borrows between modules.

## Implementation Phases

Status as of 2026-12-19:

| Phase | Status |
| --- | --- |
| 1. Core Skeleton and ROM Loading | Done |
| 2. CPU | Implementation done; instruction-ROM validation pending |
| 3. PPU | Mostly implemented; rendering ROM coverage and remaining timing work pending |
| 4. Input and Audio | Input done; APU pending |
| 5. Compatibility and Persistence | Not started |
| 6. Browser/WebAssembly Frontend | Not started |

### 1. Core Skeleton and ROM Loading

- Define the initial compatibility target.
- Add the top-level machine module and module interfaces.
- Implement iNES parsing and basic cartridge memory mapping.
- Implement the initial CPU memory map, including RAM and PPU register mirroring.
- Add a headless test harness.

### 2. CPU

- Implement official 6502 addressing modes and instructions.
- Implement flags, stack behavior, interrupts, and cycle counts.
- Validate behavior with 6502 instruction-test ROMs and focused unit tests.
- Defer undocumented opcodes unless a target game requires them.

### 3. PPU

- Implement PPU registers, pattern tables, name tables, attribute tables, and palettes.
- Implement background rendering and framebuffer generation.
- Implement vblank and NMI behavior.
- Add sprites, scrolling, priority, and timing edge cases.
- Use deterministic frame hashes to detect rendering regressions.

#### Current next steps

1. **Finish CPU validation:** add and run official-opcode-only instruction ROM coverage. The bundled `nestest.nes` and `01-implied.nes` runs currently stop on deferred undocumented opcodes `0x04` and `0x1A`; do not implement undocumented opcodes unless the compatibility target changes.
2. **Finish PPU verification:** add rendering test-ROM coverage for backgrounds, sprites, scrolling, priority, sprite 0 hit, and overflow. Golden-frame and deterministic-hash unit tests already exist.
3. **Refine timing after tests:** address remaining dot-level scrolling, sprite evaluation, and CPU/PPU interrupt/DMA interactions. The current NMI delivery shortcut is not cycle-level accurate.
4. **Add headless integration coverage:** boot a ROM and produce a deterministic frame through `Nes::run_frame()`.
5. **Then implement the APU:** complete audio channels and frame sequencing while keeping audio output outside the core.

Mapper, save-state, undocumented-opcode, and frontend work remain later unless a target requires them.

### 4. Input and Audio

- Implement standard controller state and serial reads.
- Implement the APU channels and frame sequencing.
- Keep audio output outside the core so native and browser adapters can choose their own output path.

### 5. Compatibility and Persistence

- Add mappers only when needed by target games.
- Add save states if they are needed for debugging or regression testing.
- Profile performance before optimizing.

### 6. Browser/WebAssembly Frontend — Later

- Keep the core free of browser APIs.
- Add a WebAssembly adapter for ROM bytes, framebuffer data, controller input, and audio.
- Let the web shell handle file selection, canvas presentation, and frame scheduling.
- Run the same core tests where possible and add browser smoke tests for loading, rendering, and input.

Browser interoperability reference: [wasm-bindgen `web-sys` guide](https://wasm-bindgen.github.io/wasm-bindgen/web-sys/).

## Verification

Current status: `just final-check` passes with 43 unit tests and 4 PPU ROM tests.

- [x] Unit tests for CPU flags, addressing, memory mirroring, and iNES parsing.
- [ ] Official-opcode-only CPU instruction-test ROM coverage; the bundled CPU ROM runs currently require deferred undocumented opcodes.
- [x] PPU vblank/NMI test ROMs and deterministic frame hashes.
- [ ] PPU rendering test ROMs for backgrounds, sprites, scrolling, priority, sprite 0 hit, and overflow.
- [ ] Headless integration tests that boot a ROM and produce frames without a frontend.
- [ ] Browser smoke tests after the WebAssembly adapter is added.

## Definition of Done

The initial milestone is complete when the emulator can load a homebrew or test ROM, execute the supported CPU instructions, and produce deterministic frames through a headless interface.

The browser milestone is complete when a WebAssembly build can load a user-selected ROM, render frames, and accept controller input in a browser.

## Main Risks

- PPU/CPU timing and NMI behavior may require a more precise execution model.
- Mapper behavior and undocumented CPU behavior can reduce game compatibility.
- Browser frame scheduling, audio latency, and ROM delivery require separate adapter work.


## git coding guideline

- use conventional commits usning prefixes fix: feat: docs: etc. in imperative mood