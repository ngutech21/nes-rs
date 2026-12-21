# AGENTS.md

Agent-only notes — project overview, status, commands, and limitations are in
`README.md` (ROM fixtures: `nes-core/roms/README.md`); do not duplicate them here.

## Execution model

- Use `Nes::step()` / `Nes::run_frame()`; never bypass `Nes` for timing or
  interrupt changes. `step()` polls NMI, runs one CPU instruction (the bus
  clocks per access; `finish_cpu_step` clocks the remainder), clocks OAM DMA
  (512 + 1-or-2 idle cycles, parity-dependent), re-polls NMI, then forwards
  APU/MMC5 IRQ. `Bus::clock` advances the PPU 3 dots per CPU cycle and the
  APU per CPU cycle. `Frame` is 256×240 RGB with a deterministic hash.

## Verification specifics

- The gate is `cargo test --workspace`: unit tests plus ROM integration
  tests in `nes-core/tests/` (`cpu_rom`: 16 v5 ROMs; `ppu_rom`: 7 ROMs).
  Focus one test with `cargo test <name>`, e.g.
  `cargo test bus::tests::ram_and_ppu_registers_are_mirrored`.

## Layout / adapters

- `nes-core` stays headless; adapters live outside it. `just run-web`
  builds the WASM bundle, then runs the `serve` binary (`src/bin/serve.rs`),
  not the `nes-rs` CLI.

## Conventions

- Trust executable code over `docs/PLAN.md` when they conflict.
- Avoid new traits or modules without a concrete use.
- Commits: conventional-commit prefixes (`fix:`, `feat:`, `docs:`, etc.),
  imperative mood.
