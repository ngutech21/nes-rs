# Code Audit — nes-rs

Date: 2026-12-20 · Baseline commit: `3fbb40c` · Scope: `nes-core`, `nes-wasm`, root CLI/`serve`, `examples/`, `web/`, `justfile`, CI. `web/pkg/` (generated) and `node_modules/` excluded.

Method: four parallel deep reads (CPU; PPU/Bus/Cartridge; APU/Input/`Nes`; WASM/web), plus independent baseline runs and spot-checks of the high-severity claims against the source. Findings are labelled **Confirmed** (read + traceable trigger) or **Uncertain** (needs a hardware/test-ROM oracle). No code was changed.

## Baseline (verified)

| Check | Result |
| --- | --- |
| `cargo test --workspace` | **87 passed, 0 failed** (71 core unit, 16 CPU-ROM, 8 PPU-ROM, 1 MMC1, 1 controller, 5 wasm, rest empty) |
| `cargo fmt --all -- --check` | passes |
| `cargo clippy --workspace --all-targets --all-features` | exits 0, but **21 warnings** (nursery/`pedantic` lints in `cartridge.rs`, tests, `nes-wasm`) — AGENTS.md's "warning-free" claim is stale on this toolchain (rustc 1.100.1) |
| `cargo run -- <rom>` (as documented in README/AGENTS) | **fails, exit 101**: two binaries (`nes-rs`, `serve`), no `default-run` — needs `--bin nes-rs` |
| `cargo run --bin nes-rs -- tmp/*.nes 120` | SMB and Tetris boot and diverge from the blank power-on hash by frame 20 — initial identical hash is not a bug |

Tests passing does not clear the findings below: several are baked into golden hashes, masked by test helpers, or exercise paths no test reaches.

---


## Medium severity



### M3. No dummy reads/writes (indexed, page-cross, RMW) — Confirmed (design limitation)
`nes-core/src/cpu.rs:157-199, 767-772, 892-898`: cycle counts are right, but the remainder is clocked without a bus access and RMW does read-then-write only. `LDA $2002,X` crossing a page should dummy-read `$2002` (clearing vblank); `STA $4016,X` should advance the shift register. RAM/ROM results are unaffected. **Fix:** dummy accesses in `address()`/RMW paths, or document I/O side effects as instruction-granular.


### M5. No open-bus behaviour — Confirmed
`bus.rs:80-93` returns `0` for `$4000-$4014`, `$4018-$5FFF` and other unmapped space; `ppu.rs:288` returns `0` for write-only PPU registers. Hardware returns the last bus value. **Fix:** track last bus value in `Bus` and return it for unmapped/write-only reads.

### M6. Held keys stick on window blur / tab switch — Confirmed, fixed 2026-12-21 (`release_all()` export; `blur`/`visibilitychange` release all keys and clear pad visuals)
`web/main.js:117-128`: only `keydown`/`keyup` on `window`; no `blur`/`visibilitychange` handler. A `keyup` delivered to another app leaves the bit set in Rust and the pad visual `.on`. **Fix:** release all known codes on `blur`/`visibilitychange` (needs a `release_all()` export, also for M10).

### M8. Audio is unipolar (DC offset) and the lowpass resets every frame — Confirmed, fixed 2026-12-21 (centred mix, `smooth` persisted in `Emulator`; `89b36e1`)
`nes-wasm/src/lib.rs:144-158`: output is always `0..32 760`; `web/main.js:34` divides by 32768 → `0.0..1.0`, never negative (~+0.5 DC offset, half the headroom wasted). Separately, `smooth` is re-seeded from the first sample of each frame, so the filter restarts 60×/s. **Fix:** centre the mix (~subtract 16 380 before scaling) and carry `smooth` across calls in `Emulator` state.

### M9. `render()` consumes a frame before validating the canvas — Confirmed, fixed 2026-12-21 (context and 256×240 canvas dimensions validated before `run_frame()`; frame dimensions checked after)
`nes-wasm/src/lib.rs:45-61`: `run_frame()` runs before `get_context`/`dyn_into`/`put_image_data`, so a later failure loses the frame and strands its APU samples. Canvas dimensions are never checked against `256x240`. **Fix:** obtain/validate context and dimensions first.

### M10. Aliased keys share one bit — Confirmed, fixed 2026-12-21 (per-code `held` array, mask recomputed from held codes)
`nes-wasm/src/lib.rs:82-91`: `buttons` is a plain bitmask, not per-code refcounts. Holding `ArrowUp`+`KeyW` then releasing `W` clears UP. Same for `Space`/`KeyZ` (A) and `ShiftLeft`/`ShiftRight` (Select). **Fix:** track held codes and recompute the mask.

### M11. Space re-clicks a focused POWER/RESET button — Confirmed, fixed 2026-12-21 (`preventDefault()` on `keyup` for `PREVENT_DEFAULT` codes)
`web/main.js:117-128`: `preventDefault()` on `keydown` only; Space activates buttons on `keyup` (not blocked), so after clicking POWER/RESET, Space (controller A) also toggles power/resets. **Fix:** also `preventDefault()` on `keyup` for `PREVENT_DEFAULT` codes, or `blur()` the buttons.

### M12. Power-off / reset leave stale audio playing — Confirmed, fixed 2026-12-21 (ring `clear()` + `audio_samples()` drain on power-off and reset)
`web/main.js:88-100`: neither clears the JS ring (up to 8192 samples ≈ 186 ms) nor drains the APU; the `AudioContext` is not suspended on power-off. Reset re-runs `load_rom` uncaught (see M7). **Fix:** ring `clear()` + drain `audio_samples()` after reload; optionally `ctx.suspend()`.

### M13. `AudioContext` sample rate is requested, never verified — Uncertain
`web/main.js:23-25`: if a browser ignores `{ sampleRate: 44100 }` and runs at 48 kHz, playback runs ~8.8% fast and the sample-count pacing compensates by over-emulating. Chrome respects the request; other browsers may not. **Fix:** read `ctx.sampleRate` and resample, or fail loudly.

### M14. Bus pre-clocking may shift PPU dot-sensitive races — Uncertain
`bus.rs:68-78` clocks 3 PPU dots before every register side effect; the exact-dot suppressions (`ppu.rs:256-262, 298-304`) are unit-tested only via direct `advance()`/`read_reg`, never through `Bus`/`Nes::step`. Whether `Nes` sampling order compensates cannot be proven from the audited files. **Fix:** test status/NMI races through `Bus::read`/`Nes::step`, and document the sampling convention.

### M15. `$4017` effects applied synchronously; `$4003` timer reset partial — Uncertain
`apu.rs:452-465`: hardware delays reset/quarter+half effects 3–4 cycles (quarter/half by one cycle). `apu.rs:404`: `$4003` resets only `phase`; whether the timer should also reload is unconfirmed. Normal games unaffected; Blargg timing tests may catch it.


---

## Low severity

- **`nes-core/src/cartridge.rs:70-80, 84-107`** — NES 2.0 headers (flags7 bits 2–3 = `0b10`) are misread via bytes 4/5; unbounded `chr_pages` (up to 255) for MMC1. Fix: reject NES 2.0 explicitly, require power-of-two PRG/CHR page counts.
- **`nes-core/src/ppu.rs:429-430, 484`** — `Y = 255` sprites never appear on line 0 (top = 256), and line 0 is never evaluated during pre-render. Uncertain hardware semantics (wrap vs off-screen); current tests set `Y = 0xFF` as "off-screen" and don't distinguish. Verify against a hardware-accurate ROM.
- **`nes-core/src/bus.rs:117-123, 129-147`** — DMA parity derives after the write's own clock, so stepped vs direct `bus.write` may see 513 vs 514 cycles; `clock_dma` discards a leftover single cycle; a second `$4014` write overwrites an in-flight DMA. Harmless only if `Nes` always consumes DMA immediately. Uncertain.
- **`nes-core/src/nes.rs:93`** — `run_frame()` `.expect("frame was ready")` panics on internal desync. Fixed 2026-12-21 (`CpuError::FrameNotReady` + 60,000-step budget). Convert to a proper error.
- **`nes-core/src/nes.rs:100-102`** — `run_frames(count)` collects every 184,320-byte `Frame`; `count = 10_000` ≈ 1.8 GB. Fixed 2026-12-21 (`run_frames` is a lazy iterator). `main.rs` iterates correctly.
- **`src/bin/serve.rs:11-20`** — single-threaded, no read timeout (one idle connection stalls all requests); `HEAD` returns a body; directory requests 404 instead of `index.html`. Path traversal itself is safe (`resolve()` canonicalizes and component-checks). Localhost dev server only.
- **`web/main.js:3`** — top-level `await init()` is uncaught; a wasm fetch failure leaves a dead, silent page.
- **`nes-wasm/src/lib.rs:119-131`** — `to_rgba` silently truncates via `as_chunks` when `frame.rgb` length ≠ 256×240×3 (PPU always fills it today). Fixed 2026-12-21 (`debug_assert_eq!` on RGB length). Add a `debug_assert_eq!`.
- **`web/index.html:171-188`** — on-screen pad is `aria-hidden` display-only; file input has no visible focus indicator. Accessibility/cosmetic only.
- **`justfile:13,15-16`** — `wasm-pack --no-opt` ships an unoptimized wasm; `test-web` assumes `node_modules` already installed locally (CI does `npm ci` first).
- **Docs drift:** `nes-core/roms/README.md:21` references non-existent `02-implied.nes` (should be `01-implied.nes`); README/AGENTS `cargo run` commands need `--bin nes-rs` (see Baseline); PLAN.md:107 still claims 59 unit tests (now 87 total) and a `just final-check` that is no longer warning-free.
- **CI:** `.github/dependabot.yml` has no npm ecosystem for `web/test/package.json`; `ci.yml:41` installs `just`/`wasm-pack` unpinned.

---

## Test-coverage gaps (why the above shipped green)

- Golden frame hashes in `tests/ppu_rom.rs:109-116` / `ppu.rs:884-900` are generated by this implementation — self-referential, not a hardware oracle. H5/H6 are baked into the expected values.
- `ppu.rs:724-731` `render_line` helper manually evaluates/swaps sprites, masking H6/M4.
- No tests for: CHR-RAM banking (H7), line-0 vertical scroll (H5), sprite-0 hit at x=255, odd-frame skip, OAM DMA during rendering, grayscale palette, non-power-of-two PRG sizes (H1), triangle steps 16/31 (H2), controller strobe-high (M2), IRQ-poll delay (M1), `BRK`/`RTI`/`JSR` wraparound, decimal-mode pinning (correctly binary for RP2A03 — untested, `cpu.rs:201-216`).
- `tests/cpu_rom.rs:27,39` polls `$6000` every 1000 instructions and unwraps `step()`; `nestest.nes`/`01-implied.nes` are deliberately excluded (undocumented opcodes), so timing/dummy-read issues are invisible.
- `web/test/smoke.mjs:132-134` keyboard check only asserts no `pageerror` after a down/up — it never inspects the `Emulator` or pad classes. `smoke.mjs:20-30` test server joins `pathname` without containment (`GET /../../Cargo.toml` escapes `web/`, localhost-only); `:58-138` has no `try/finally` (orphaned Chromium on failure); determinism asserted after a fixed `waitForTimeout(700)` (flaky, uncertain).

## Checked and correct (no finding)

- **CPU:** all 151 official opcodes exactly once, no unofficial opcodes; cycle tables, zero-page/page-cross wraparound, `JMP` indirect page-boundary bug, `ADC`/`SBC` overflow, stack order, `JSR`/`RTS`/`BRK`/`RTI` semantics, NMI-over-IRQ priority; wrapping arithmetic throughout, no non-test panics.
- **PPU:** palette mirroring (`$3F10/$14/$18/$1C`, `$3F20+` wrap), `$3000-$3EFF` mirroring, loopy `increment_x/y`, `copy_horizontal/vertical`, PPUDATA read-buffer refill.
- **Cartridge:** MMC1 shift-register latch on 5th write / bit-7 reset; PRG/CHR bank selection for power-of-two sizes.
- **APU:** `LENGTH_TABLE` and `NOISE_PERIODS` match NESDev; duty table, pulse gating, sweep, noise LFSR taps, linear counter, frame-sequencer values and ext-sync IRQ behaviour.
- **Input/`Nes`:** controller shift order, >8 reads return 1, per-player shift positions; `Nes::step` NMI-before/after-step and DMA-after-instruction ordering (tests `nes.rs:144-175` pass).
- **WASM/web:** `audio_samples()`/`render()` copy into JS-owned arrays (no dangling pointers); JS ring-buffer full-drop branch unreachable at current rates; `mix()` range claim correct; canvas size matches the frame; `serve.rs` path traversal is safe.

## Suggested fix order

1. Crash/wrong-data first: H1, H7, H2, H3, H4, H5, H6.
2. Then web freeze: H8, M7, M6, M11, M10.
3. Then timing: M1, M2, M14 (with Bus-level tests), M4.
4. Then DMC (H9) and open-bus (M5) when a target game needs them.
5. Docs/CI: `--bin nes-rs`, `02-implied.nes`, clippy warnings, PLAN test count.

*Skipped by design: no fixes applied (audit-only request), no browser smoke test run, and the Uncertain items need Blargg/hardware test ROMs rather than code reading to settle.*
