# AGENTS.md

## Repository shape
- Cargo workspace: root package `nes-rs` (binary `src/main.rs`, depends on `nes-core`) plus members `nes-core/` (`nes_core`, the headless emulator library and its ROM fixtures under `nes-core/roms/`) and `nes-wasm/` (`nes_wasm`, the wasm-bindgen/web-sys adapter served by the `web/` shell).
- `Nes` (`nes-core/src/nes.rs`) coordinates `Cpu` and `Bus`; `Bus` owns RAM, PPU, APU, cartridge, and input. Keep the core headless; browser/WebAssembly support is future work in `PLAN.md`.

## Execution model and compatibility
- Use `Nes::step()` for instruction-level execution: it runs the CPU, includes OAM DMA cycles, clocks the bus, then forwards pending NMI/IRQ. `Bus::clock` advances the PPU by three dots per CPU cycle and the APU by CPU cycles.
- `Nes::run_frame()` loops until the PPU signals a frame. `Frame` contains a 256x240 RGB framebuffer and deterministic hash; do not bypass `Nes` when changing timing or interrupt behavior.
- `Bus` handles RAM/PPU-register mirroring and `0x4014` OAM DMA (513 cycles). `Cartridge` currently accepts iNES mapper 0/NROM only; other mappers are rejected, and undocumented opcodes are outside the compatibility target.

## Commands and verification
- Run all tests with `cargo test --workspace`. The core tests are inline unit tests using generated data; no external services are required.
- Focus one test with `cargo test <test_name>`, for example `cargo test bus::tests::ram_and_ppu_registers_are_mirrored`.
- Run the headless CLI with `cargo run -- <rom.nes> [frames]`; it defaults to one frame and prints frame dimensions and hash.
- Diagnostic examples use `cargo run --example <name> -- <rom.nes>`. Use `nes-core/roms/nestest.nes` and `nes-core/roms/01-implied.nes` for the CPU checks; see `nes-core/roms/README.md` for sources and verification commands.
- Baseline `cargo test --workspace` passes, with two existing `nes-core/src/ppu.rs` warnings: `unused_assignments` and `dead_code`.
- After completing a task, run `just final-check` to verify formatting, Clippy, and tests.
- Build the browser bundle with `just web-build`; `just web-serve` also serves `web/` at http://localhost:8080.

## Conventions
- `PLAN.md` is roadmap/design intent; when it conflicts with code, trust executable code and verify before changing behavior.
- Avoid new traits or modules without a concrete use.
- Commits use conventional-commit prefixes (`fix:`, `feat:`, `docs:`, etc.) in imperative mood.
