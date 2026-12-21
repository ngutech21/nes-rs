# nes-rs

[![CI](https://img.shields.io/github/actions/workflow/status/ngutech21/nes-rs/ci.yml?branch=master)](https://github.com/ngutech21/nes-rs/actions/workflows/ci.yml)

A deterministic NES emulator in modern Rust: a headless, dependency-free core, a
CLI that renders frames and prints deterministic hashes, and a WebAssembly
frontend that runs the same core in the browser.

Built to a strict compatibility target — 6502 opcodes including stable
unofficial opcodes (236 of 256), iNES mappers 0/1 (NROM, MMC1), 4 (MMC3,
Phase 1), and 5 (MMC5, Phase 1), NTSC timing — with every behavior covered
by test ROMs and golden frame hashes.

## Status

| Area | State |
| --- | --- |
| CPU | 6502 instructions including stable unofficial opcodes, interrupts, cycle counts — validated against 16 Blargg v5 single-instruction test ROMs |
| PPU | Backgrounds, sprites, scrolling, priority, sprite 0 hit — validated against Blargg PPU test ROMs |
| Input | Standard controllers with strobe/shift reads |
| Audio | APU pulse, triangle, noise, DMC + frame sequencer with an audio-rate sample queue; browser playback via WASM |
| Cartridge | iNES mapper 0 (NROM), 1 (MMC1), 4 (MMC3 Phase 1: banking, mirroring, IRQ counter clocked on `$2006`/`$2007` A12 rising edges, once-per-scanline approximation for rendering fetches), 5 (MMC5 Phase 1: banking, nametables, scanline IRQ; no extended-attribute or vertical-split rendering, or MMC5 audio) |
| Frontend | Headless CLI + WASM browser shell (video + audio + keyboard input) |

## Repository layout

```
nes-rs/            workspace root — CLI binary (`cargo run --bin nes-rs -- <rom.nes> [frames]`)
nes-core/          nes_core — the headless emulator library (zero dependencies)
nes-core/roms/     test ROMs and fixtures
nes-wasm/          nes_wasm — wasm-bindgen adapter
web/               browser shell (HTML + JS, loads pkg/ from nes-wasm)
examples/          diagnostic tools (trace, dump_frame, test_rom, ...)
```

## Requirements

- Recent stable Rust (edition 2024)
- [`just`](https://github.com/casey/just) (optional, for the `just` recipes:
  `final-check`, `build-web`, `test-web`, `run-web`)
- `wasm32-unknown-unknown` target (only for the browser frontend; `just build-web` installs the pinned [`wasm-pack`](https://rustwasm.github.io/wasm-pack/) into `.tools/`)

## Run the CLI

```sh
cargo run --release --bin nes-rs -- <rom.nes> [frames]
```

Runs the requested number of frames (default 1) and prints dimensions plus a
deterministic hash of each frame. ROMs must be iNES mapper 0, 1, 4, or 5.

## Run in the browser

```sh
just run-web
```

Builds the wasm bundle into `web/pkg` and serves it at <http://localhost:8080>.
Pick a `.nes` file and play.

Controls: arrows/WASD move · `Z`/`Space` = A · `X` = B · `Enter` = start · `Shift` = select.

Note: `--no-opt` is required because the currently installed `wasm-opt` cannot
parse the emitted wasm; the bundle is unoptimized.

## Develop

```sh
cargo test --workspace     # tests: unit tests, ROM integrations, golden hashes
just final-check           # fmt + clippy + tests
just test-web              # browser smoke tests (builds the WASM bundle first)
```

Useful examples (run from the repo root):

```sh
cargo run --release --example dump_frame -- nes-core/roms/rendering.nes out.ppm 60
cargo run --release --example test_rom  -- nes-core/roms/02-implied.nes
cargo run --release --example verify    -- nes-core/roms/01-implied.nes
```

`dump_frame` writes the framebuffer as a PPM image; `test_rom`/`verify` report
Blargg-style pass/fail results. See `nes-core/roms/README.md` for ROM sources.

## Limitations

- Mapper 0 (NROM), 1 (MMC1), 4 (MMC3 Phase 1: rendering-fetch A12 timing is a once-per-scanline approximation, `$A001` PRG RAM protect, or chip/board variants not implemented; normal-MMC3 IRQ semantics only), and 5 (MMC5 Phase 1) cartridges only; other mappers are rejected at load. MMC5 extended attributes, vertical split, and MMC5 audio are not yet implemented.
- Only KIL and unstable unofficial opcodes (ARR, XAA, AHX, TAS, SHX, SHY, LAS) are rejected; all 236 stable unofficial opcodes are implemented.
- DMC DMA stalls and read conflicts are not modelled (no CPU stall on sample-byte fetches).
- PPU dot-level timing edge cases are not fully resolved (no known failing ROMs).

Roadmap and design notes: [PLAN.md](docs/PLAN.md).
