# Rust Quality Report — remaining items

Date: 2026-12-20 · Baseline commit: `2b08148` · Scope: `nes-core`, `nes-wasm`, root CLI/`serve`, `examples/`, `web/`, `justfile`, CI. Generated `web/pkg/` and `node_modules/` excluded.

This report lists only what is **still open**. Items from the original analysis that are already done are recorded under [Done since first analysis](#done-since-first-analysis) so they are not re-litigated.

## Baseline (verified at this commit)

| Check | Result |
| --- | --- |
| `cargo test --workspace` | **110 passed, 0 failed** (92 core unit, 8 PPU-ROM, 2 MMC1, 1 CPU-ROM, 1 controller, 6 wasm) |
| `just final-check` | passes: `cargo fmt --check`, `cargo clippy --workspace --all-targets --all-features -- -D warnings`, tests |
| Native release perf | ~870 fps on `rendering.nes` / `16-special.nes` (600 frames in ~0.68 s) — ~14× realtime, so native performance is not urgent |

## Done since first analysis

- **State dedup** (`d72fc77`): sprite selection is an `[u8; 8]` index list + count; sprite-0 hit is a single `sprite0_hit: Option<u16>`; `Pulse::length_halt` and `Apu::irq_pending` removed; `Ppu::reset` resets in place instead of reallocating the framebuffer.
- **Clippy gate** (`80ca8e1`): all 16 warnings fixed; `justfile` and CI now run clippy with `-D warnings`.
- **DMC channel** (`2b08148`): `$4010`–`$4013`/`$4015` handling, sample-end IRQ, bus-serviced sample fetches; audio queue widened to five channels. DMC DMA stall and read-conflict modelling remain deferred (see [P2](#p2--stability-and-compatibility)).
- **NES 2.0 headers** (`dd289f6`): PRG/CHR sizes from byte 9 nibbles, mapper high bits from byte 8; only console types, timings, and exponent-multiplier sizes the core cannot emulate are rejected.

## What's good — don't regress

- `unsafe_code = "forbid"`; wrapping arithmetic throughout the CPU; proper `Result` error types (`CartridgeError`, `CpuError`).
- Headless core with browser APIs kept in `nes-wasm`/`web/`; `Nes::step()` remains the single execution path (instruction → DMA → PPU/APU clocking → interrupt delivery).
- PPU NMI/vblank race handling, MMC1 shift-register semantics, and APU frame sequencer are unit-tested at dot level; all 151 official opcodes implemented exactly once, no undocumented opcodes.

---

## P1 — performance and web correctness

### 1. Background rendering fetches VRAM 4× per pixel — superseded 2026-12-21 by progressive per-dot rendering (`6b7956b`): `fetch_bg_tile` fetches once per tile into shift registers, `render_pixel` expands per pixel

`nes-core/src/ppu.rs:409` (`background_pixel`) is called once per pixel in `render_scanline`, and every call re-reads the tile byte, attribute byte, and both pattern planes — 4 VRAM fetches per pixel, though the 8 pixels of a tile share the same four values. `render_v` and `fine_x` are fixed for the whole line, so tiles can be fetched once per tile row (~33 fetches) and expanded per pixel. Expected ~8× fewer fetches in the dominant render cost. Sprite rendering already fetches pattern data once per sprite.

*Risk:* the most-tested rendering path. Preserve the `mask & 0x08 == 0` / left-8 clipping early returns and re-run the golden-hash and PPU-ROM tests before and after.

### 2. Cartridge bank math recomputed on every access

`nes-core/src/cartridge.rs:221` (`prg_read`) recomputes `banks`/`mask` per read, `mmc1_chr_index` divides per CHR access, and `Ppu::read_memory` calls `cart.mirroring()` (a `match`) per nametable fetch — all load-time invariants. Cache `prg_mask`, `chr_banks_4k`/`chr_banks_8k`, and a resolved `mirroring` (MMC1 only changes it on Control latches). The NROM `% prg.len()` / `% chr.len()` can become `& mask` — power-of-two sizes are validated at load. Compounds with fix 1.

### 3. Every frame pays a clone and a full FNV hash

`nes-core/src/ppu.rs:212` (`take_frame`) clones the 184,320-byte framebuffer and hashes all of it; `Emulator::render()` discards the hash, and `nes-wasm/src/lib.rs:119` (`to_rgba`) then allocates a fresh 245 KB `Vec` per frame. Give the wasm adapter a reuse-buffer/no-hash path and cache the RGBA scratch buffer in `Emulator`. The CLI and golden-hash tests keep the current `run_frame()`/`take_frame()` behaviour.

### 4. `Emulator::render()` runs the frame before validating the canvas — fixed 2026-12-21 (context and 256×240 dimensions validated before `run_frame()`, frame dimensions checked after)

`nes-wasm/src/lib.rs:45` calls `nes.run_frame()` (line 48) before `canvas.get_context("2d")` (line 51). A context failure loses a frame and strands its APU samples. Obtain and validate the context first; this is the same class of bug as the already-fixed rAF-loop freeze.

### 5. Mixer is unipolar and its lowpass restarts every frame — fixed 2026-12-21 (centred mix, `smooth` persisted in `Emulator`; `89b36e1`)

`nes-wasm/src/lib.rs:145` (`mix`) seeds `let mut smooth = 0.0f32` per call and clamps to `0.0..32_767.0`, so JS playback (`web/main.js` divides by 32768) sits at 0.0..1.0 with a ~+0.5 DC offset and half the headroom unused, and the one-pole filter restarts 60×/s. Centre the mix (subtract half scale) and persist one `smooth: f32` in `Emulator`.

### 6. Aliased keys share one bit; held keys stick on blur — fixed 2026-12-21 (per-code `held` array + `release_all()`; `blur`/`visibilitychange` handlers; `keyup` `preventDefault`)

`nes-wasm/src/lib.rs:82` (`press`) stores a single `buttons: u8` bitmask, so holding `ArrowUp` + `KeyW` and releasing `W` clears UP (same for `Space`/`KeyZ`, `ShiftLeft`/`ShiftRight`). Track a held-code set and recompute the mask. Relatedly, `web/main.js:168,175` only handles `keydown`/`keyup` — no `blur`/`visibilitychange` release — and `keyup` does not `preventDefault` for `Space`, so after clicking POWER/RESET, Space (controller A) also toggles power. A `release_all()` export plus blur handling fixes both halves.

---

## P2 — stability and compatibility

### 7. `run_frame()` panics on desync; `run_frames()` can allocate gigabytes — fixed 2026-12-21 (`CpuError::FrameNotReady` + 60,000-step budget; `run_frames` is a lazy iterator)

`nes-core/src/nes.rs:89-93`: `take_frame().expect("frame was ready")` panics on an internal desync (provably safe today, but a `Result` costs nothing). `run_frames()` (`nes.rs:100-102`) collects every 184 KB `Frame`; `count = 10_000` is ~1.8 GB and it has exactly one test caller — drop it or make it an iterator. The `while !frame_ready` loop is bounded only by the undocumented invariant that the PPU always signals a frame within 262 scanlines; document it or add a step budget.

### 8. `finish_cpu_step()` silently masks cycle desync — fixed 2026-12-21 (`debug_assert!(cpu_access_cycles <= cycles)`; aborted instructions use `abort_cpu_step()` instead of a bogus zero-cycle finish)

`nes-core/src/bus.rs:61`: `cycles.saturating_sub(self.cpu_access_cycles)` hides a case where bus accesses outnumber instruction cycles. Add `debug_assert!(self.cpu_access_cycles <= cycles)` so the invariant is caught by tests instead of masked in production.

### 9. Input bounds are implicit — fixed 2026-12-21 (`read_player` returns `0x40` for `player > 1`; `set_buttons` documents the no-op)

`nes-core/src/input.rs:72` (`read_player`) indexes unchecked — safe only because it is `pub(crate)` and `Bus` passes 0/1. `set_buttons` (`input.rs:51`) silently drops `player > 1`. Make the no-op explicit (return `bool` or document) and, if `read_player` ever becomes public, bound-check it.

### 10. No open-bus behaviour

`bus.rs` returns `0` for unmapped space (`$4000`–`$4014`, `$4018`–`$5FFF`, write-only PPU registers). Hardware returns the last bus value. Track the last bus value in `Bus` and return it for unmapped/write-only reads. Compatibility only; no current game in the test set depends on it.

### 11. No dummy reads/writes; sprite evaluation is not progressive

CPU cycle counts are right, but indexed/page-cross and RMW paths clock the remainder without a bus access (`cpu.rs` `address()`/`read_operand`), so e.g. `LDA $2002,X` crossing a page should dummy-read `$2002` (clearing vblank) and `STA $4016,X` should advance the shift register. Similarly, `ppu.rs` renders and evaluates the whole scanline at dot 0 instead of dots 65–320, so mid-scanline OAM DMA / `PPUSCROLL` writes take effect differently than hardware. Both are known design limitations (audit M3/M4), not bugs in the current test set.

### 12. Remaining hardware-accuracy gaps (uncertain, need test ROMs)

- DMC DMA stall cycles and read-conflict behaviour — explicitly deferred in `2b08148`.
- `$4017` effects applied synchronously; hardware delays reset/quarter+half clocks 3–4 cycles.
- Bus pre-clocking of 3 PPU dots before register side effects (`bus.rs:153` `clock`) is tested only via direct `advance()`/`read_reg`, never through `Nes::step` (audit M14).
- `Y = 255` sprites never appear on line 0; line 0 is never evaluated during pre-render (audit low).
- `AudioContext` sample rate is requested (44.1 kHz) but never verified in `web/main.js`; if a browser ignores it, playback drifts (audit M13, uncertain).

---

## P3 — maintainability, docs, CI

### 13. CPU dispatch is one ~800-line `match`

`nes-core/src/cpu.rs` dispatches all 151 opcodes in a single match; ALU/RMW arms repeat identical 3-line patterns 16–30×. A decode-table executor (mode + op + base cycles) or at minimum an `rmw()` helper would cut ~300 lines. Highest-risk refactor in the repo — only worth it with the 16 instruction ROMs green, and not needed for speed (release builds a jump table).

### 14. Docs drift

- `README.md:27,44` and `AGENTS.md:15` show `cargo run -- <rom.nes>`; with two binaries this fails until `--bin nes-rs` is added (verified).
- `PLAN.md:107` still claims 59 unit tests (actual: 110 total); `CODE_AUDIT.md` baseline says 87 (also stale, and its clippy count predates the `-D warnings` gate).
- `nes-core/roms/README.md:21` references `02-implied.nes` (should be `01-implied.nes`).

### 15. CI hygiene

- `.github/workflows/ci.yml:41` installs `just` and `wasm-pack` unpinned (`cargo install`).
- `.github/dependabot.yml` covers `cargo` and `github-actions` only — no `npm` ecosystem for `web/test/package.json`.
- The `wasm` job runs `just test-web`, which still needs `--no-opt` because the installed `wasm-opt` 116 rejects current rustc output (`invalid code after misc prefix: 17` — verified). Rust itself builds at opt-level 3, so this is a Binaryen-version problem: upgrade `wasm-opt` (or pin the toolchain) rather than changing build flags.

### 16. Test oracle is partly self-referential

Golden frame hashes in `tests/ppu_rom.rs` and `ppu.rs` unit tests are generated by this implementation, so a rendering regression baked into the golden values stays green. Coverage gaps carried over from the audit: CHR-RAM banking (now covered for MMC1), sprite-0 hit at x=255, odd-frame skip through `Nes`, OAM DMA during rendering, grayscale palette, `BRK`/`RTI`/`JSR` wraparound, decimal-mode pinning. `nes-core/roms/nestest.nes` remains diagnostic-only (undocumented opcodes).

### 17. Small cleanups (low priority)

- `Ppu::read_reg` takes `&mut Cartridge` for symmetry with `write_reg`, though its buffer refill only reads CHR — a `&Cartridge` signature would reduce borrow friction.
- `CartridgeError(pub String)` allocates on every error; a small enum with `&'static str` plus a mapper number would not, but errors are load-time only.
- `Frame.width`/`height` store constants (256×240) per frame.
- `Bus::clock` loops `cpu_cycles` for the PPU and again for the APU; merging into one per-cycle loop saves one call layer only.
- `src/bin/serve.rs` is single-threaded with no read timeout (one idle connection stalls all requests); local dev server only.
- `web/main.js:3` top-level `await init()` is uncaught — a wasm fetch failure leaves a dead, silent page.
- Examples each re-implement arg parsing, ROM loading, and the `$6000` signature-polling loop; a shared helper would deduplicate ~150 lines, but examples cannot easily share code without a new module.

---

## Suggested order

1. Web correctness first (cheap, user-visible): items 4, 5, 6.
2. Then P1 performance: 1, 2, 3 (tile cache first; it is the only change with a large native frame-time effect).
3. Then stability: 7, 8, 9.
4. Compatibility only when a target game needs it: 10, 11, 12.
5. Cleanup last: 13–17.

*Skipped by design: no fixes applied in this pass (report only), no browser smoke test run, and the Uncertain items in §12 need Blargg/hardware test ROMs rather than code reading to settle.*
