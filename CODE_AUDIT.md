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

## High severity

### H1. MMC1 32 KB PRG mode panics on non-power-of-two PRG sizes — Confirmed, fixed 2026-12-20 (non-power-of-two `prg_pages` rejected at load)
`nes-core/src/cartridge.rs:98-105` accepts MMC1 `prg_pages` 2..=16, but `:169-190` computes the bank with `mask = banks - 1`:
```rust
let base = mmc1.prg_bank & 0x0E & mask;
usize::from(base) + usize::from(half)   // half = 0 or 1
```
For 3 pages, mode 0, `prg_bank = 2`, reading `$C000` gives bank 3 — past the `0xC000`-byte `prg` vector. Same class for 5, 6, 7, 9–15 pages selecting the top pair. Modes 2/3 mask the bank alone and are safe, which is why the 2/4/8-page tests miss it. **Fix:** require power-of-two `prg_pages` for MMC1, or wrap the 32 KB pair index modulo `banks / 2`.

### H2. Triangle waveform is off by one and emits level 16 — Confirmed, fixed 2026-12-20 (`step - 15` → `step - 16`, full-sequence test added)
`nes-core/src/apu.rs:261-269`: `self.step - 15` for `step >= 16` yields `1..=16`, but the hardware sequence is `15..0, 0..15` (32 steps). Step 16 must be `0`, step 31 must be `15`. Violates the documented `0..=15` invariant (`apu.rs:493`).
Deep dive (verified 2026-12-20): `step` is `(step + 1) & 31` in `tick()` (`:254`), so all 32 steps are visited. The falling half (steps 0–15) is correct; **every rising-half step (16–31) is exactly +1 too high**. Consequences: the trough duplicate at steps 15/16 disappears (buggy `0 → 1`; correct `0 → 0`), the peak duplicate at steps 31/0 is replaced by a single overshoot (`16 → 15`; correct `15 → 15`), mean level is 8.0 instead of 7.5 (+6.7% amplitude, asymmetric waveform — audible on triangle bass). The only consumer is the linear mixer `nes-wasm/src/lib.rs:144-158` (sum × 546), so no panic today, but the all-max sum becomes 61×546 = 33 306 > i16 max — the `smooth as i16` cast saturates at 32 767 (clipping) instead of the intended 32 760; any future table-indexed mixer using the `0..=15` contract would index out of bounds. The existing test (`apu.rs:758-781`) is blind by construction: it checks step 2, then `clock(32 * 2)` advances exactly 32 steps and asserts the step is back at 2 — it proves the wrap period but never samples steps 16–31. Independent of H3 (the `length`/`linear_counter` gate in `level()`), which is a separate bug. **Fix:** `self.step - 16`; add tests asserting the full 32-step sequence (at minimum steps 15, 16, 30, 31, 0).

### H3. Triangle silences to 0 when halted instead of holding its value — Confirmed, fixed 2026-12-20 (gate removed from `level()`; counters only freeze the sequencer in `tick()`)
`nes-core/src/apu.rs:261-263`: `level()` returns `0` when `length == 0 || linear_counter == 0`. Hardware halting "merely halts it" and it keeps outputting the last value; the gate already exists correctly in `tick()` (`:253`). **Fix:** remove the zero check from `level()`.

### H4. Envelope is spuriously restarted by `$4000`/`$400C` writes — Confirmed, fixed 2026-12-20 (spurious `env.start` assignments removed)
`nes-core/src/apu.rs:390` and `:426` set `env.start = true` in the `$4000`/`$400C` handlers. Only `$4003`/`$4007`/`$400F` may do that (correctly done at `:405`, `:435`). Duty/volume tweaks therefore reset decay to 15 on the next quarter-frame. The unit test at `apu.rs:678-692` encodes the wrong assumption. **Fix:** delete both assignments; trigger via `$4003` in tests.

### H5. PPU line 0 renders with the previous frame's vertical scroll — Confirmed, fixed 2026-12-20 (`render_v = v` after pre-render `copy_vertical()`, regression test added)
`render_v` is captured only at dot 257 (`ppu.rs:590-593`), but the pre-render vertical copy (`ppu.rs:611-613`) never refreshes it, and `render_scanline` renders from `render_v`. Visible lines ≥1 are fine (dot 257 follows `increment_y`); line 0 uses the last visible line's `render_v`, before the vertical copy. **Fix:** set `self.render_v = self.v` after `copy_vertical()`.

### H6. Sprite-overflow flag fires one scanline early — Confirmed, fixed 2026-12-20 (evaluate current line at dot 0 so `overflow_dot` belongs to the rendered line; regression test added)
`ppu.rs:565-575`: evaluation at dot 0 of line N stores `overflow_dot` for line N+1, but the check `self.overflow_dot == Some(self.dot)` runs during line N. The flag then fires at dot 130 of line N (not N+1), and the dot-0 evaluation for N+1 clears `overflow_dot` before N+1's dot 130. Coarse Blargg polling still passes (flag persists), so `ppu_rom` is green; the unit test masks it by calling `render_line` directly. **Fix:** store `(scanline, dot)`, or evaluate progressively (see M4).

### H7. MMC1 CHR-RAM banking is ignored on read and write — Confirmed, fixed 2026-12-20 (shared `mmc1_chr_index` for read and write)
`nes-core/src/cartridge.rs:236-237` and `:258-263`: the `chr_ram` branches index the 8 KB buffer linearly (`addr & 0x1FFF`), never applying the 4 KB/8 KB bank selection that the CHR-ROM branches do. Changing `chr0`/`chr1` has no effect; writes land in the wrong physical bank. **Fix:** apply the same bank selection in both `chr_ram` branches, using current `chr0`/`chr1` and Control CHR-mode bit.

### H8. One failed `render()` kills the web rAF loop forever — Confirmed, fixed 2026-12-20 (loop body in `try/catch`, `requestAnimationFrame` in `finally`, samples drained and error shown in hint on failure)
`web/main.js:69-84`: `requestAnimationFrame(loop)` is only reached after the `while` loop. If `emulator.render()` throws (unsupported opcode via `run_frame()`, canvas failure), the exception escapes and no frame is ever scheduled — silent freeze, no error surfaced. **Fix:** `try/catch` with `requestAnimationFrame` in `finally`, surface the error in the hint/LED, drain `audio_samples()` on partial failure.

### H9. DMC channel completely absent — Confirmed, fixed 2026-12-20 (audio-correct tier: playback, status, sample-end IRQ; DMA stall/read-conflict modelling deferred, see `bus.rs` shortcut)
`nes-core/src/apu.rs`: `$4010-$4013` now configure rate/loop/IRQ, direct counter load, sample address/length; `$4015` bit 4 starts/stops playback and read bits 4/7 report playing/IRQ; `irq_asserted` ORs the DMC IRQ. Sample bytes are fetched by `Bus::clock` via `dmc_take_fetch`/`dmc_feed`.

---

## Medium severity

### M1. No interrupt-poll delay after `CLI`/`PLP`/`RTI` — Confirmed, fixed 2026-12-20 (`irq_poll_delay` set only when those instructions clear `I`, consumed by the next instruction; CLI/PLP/RTI tests added)
`nes-core/src/cpu.rs:291-296` takes a pending IRQ immediately when `I` is cleared by `CLI`/`PLP`/`RTI` (`:1079-1082`, `:1038-1041`, `:1015-1019`). Hardware polls with the old `I`, so the next instruction runs first. Final registers often match (handler returns to next PC), which is why tests pass; side-effect order (e.g. a `$2002` read) differs. **Fix:** one-instruction `irq_poll_delay` flag. (`SEI` delay uncertain — treat as plausible.)

### M2. Controller strobe-high reads are wrong — Confirmed, fixed 2026-12-20 (reload on every strobe-high write; strobe-high reads return live bit 0)
`nes-core/src/input.rs:57-74`: latch reloads only on the rising edge, and reads while strobe is high return hardcoded `0x40`, ignoring live buttons. Hardware continuously reloads while strobe is 1 and bit 0 reflects current state. **Fix:** reload on every strobe-high write; return `0x40 | (buttons[player].0 & 1)` while high.

### M3. No dummy reads/writes (indexed, page-cross, RMW) — Confirmed (design limitation)
`nes-core/src/cpu.rs:157-199, 767-772, 892-898`: cycle counts are right, but the remainder is clocked without a bus access and RMW does read-then-write only. `LDA $2002,X` crossing a page should dummy-read `$2002` (clearing vblank); `STA $4016,X` should advance the shift register. RAM/ROM results are unaffected. **Fix:** dummy accesses in `address()`/RMW paths, or document I/O side effects as instruction-granular.

### M4. Sprite evaluation/rendering all happens at dot 0 — Confirmed, fixed 2026-12-20 (progressive per-dot rendering: background fetch pipeline, sprite evaluation at dot 65 for the next line, pattern fetches at dot 257, sprite-0 hit per pixel)
`ppu.rs`: background pixels are output per dot from shift registers fetched every 8 dots (328/336 for the next line's first tiles); sprites are evaluated at dot 65 and their patterns fetched at dot 257, so mid-scanline `$2005`/`$2006` and OAM writes take effect at fetch time. Sprite overflow is held in a next-line slot and transferred at dot 257 so it fires on its own line. (Underpins H6.)

### M5. No open-bus behaviour — Confirmed
`bus.rs:80-93` returns `0` for `$4000-$4014`, `$4018-$5FFF` and other unmapped space; `ppu.rs:288` returns `0` for write-only PPU registers. Hardware returns the last bus value. **Fix:** track last bus value in `Bus` and return it for unmapped/write-only reads.

### M6. Held keys stick on window blur / tab switch — Confirmed
`web/main.js:117-128`: only `keydown`/`keyup` on `window`; no `blur`/`visibilitychange` handler. A `keyup` delivered to another app leaves the bit set in Rust and the pad visual `.on`. **Fix:** release all known codes on `blur`/`visibilitychange` (needs a `release_all()` export, also for M10).

### M7. Invalid ROM poisons `lastRom` and the UI — Confirmed, fixed 2026-12-20 (load into a local first; `lastRom`/hint set only on success, input cleared and error shown on failure)
`web/main.js:58-66`: `lastRom` and the cart hint are set *before* `emulator.load_rom(lastRom)`, which throws uncaught for a bad header/mapper. RESET then retries the same bytes forever; `event.target.value` is never cleared, so re-picking the same file fires no `change`. **Fix:** load first, set state only on success, clear the input, show an error.

### M8. Audio is unipolar (DC offset) and the lowpass resets every frame — Confirmed
`nes-wasm/src/lib.rs:144-158`: output is always `0..32 760`; `web/main.js:34` divides by 32768 → `0.0..1.0`, never negative (~+0.5 DC offset, half the headroom wasted). Separately, `smooth` is re-seeded from the first sample of each frame, so the filter restarts 60×/s. **Fix:** centre the mix (~subtract 16 380 before scaling) and carry `smooth` across calls in `Emulator` state.

### M9. `render()` consumes a frame before validating the canvas — Confirmed
`nes-wasm/src/lib.rs:45-61`: `run_frame()` runs before `get_context`/`dyn_into`/`put_image_data`, so a later failure loses the frame and strands its APU samples. Canvas dimensions are never checked against `256x240`. **Fix:** obtain/validate context and dimensions first.

### M10. Aliased keys share one bit — Confirmed
`nes-wasm/src/lib.rs:82-91`: `buttons` is a plain bitmask, not per-code refcounts. Holding `ArrowUp`+`KeyW` then releasing `W` clears UP. Same for `Space`/`KeyZ` (A) and `ShiftLeft`/`ShiftRight` (Select). **Fix:** track held codes and recompute the mask.

### M11. Space re-clicks a focused POWER/RESET button — Confirmed
`web/main.js:117-128`: `preventDefault()` on `keydown` only; Space activates buttons on `keyup` (not blocked), so after clicking POWER/RESET, Space (controller A) also toggles power/resets. **Fix:** also `preventDefault()` on `keyup` for `PREVENT_DEFAULT` codes, or `blur()` the buttons.

### M12. Power-off / reset leave stale audio playing — Confirmed
`web/main.js:88-100`: neither clears the JS ring (up to 8192 samples ≈ 186 ms) nor drains the APU; the `AudioContext` is not suspended on power-off. Reset re-runs `load_rom` uncaught (see M7). **Fix:** ring `clear()` + drain `audio_samples()` after reload; optionally `ctx.suspend()`.

### M13. `AudioContext` sample rate is requested, never verified — Uncertain
`web/main.js:23-25`: if a browser ignores `{ sampleRate: 44100 }` and runs at 48 kHz, playback runs ~8.8% fast and the sample-count pacing compensates by over-emulating. Chrome respects the request; other browsers may not. **Fix:** read `ctx.sampleRate` and resample, or fail loudly.

### M14. Bus pre-clocking may shift PPU dot-sensitive races — Uncertain
`bus.rs:68-78` clocks 3 PPU dots before every register side effect; the exact-dot suppressions (`ppu.rs:256-262, 298-304`) are unit-tested only via direct `advance()`/`read_reg`, never through `Bus`/`Nes::step`. Whether `Nes` sampling order compensates cannot be proven from the audited files. **Fix:** test status/NMI races through `Bus::read`/`Nes::step`, and document the sampling convention.

### M15. `$4017` effects applied synchronously; `$4003` timer reset partial — Uncertain
`apu.rs:452-465`: hardware delays reset/quarter+half effects 3–4 cycles (quarter/half by one cycle). `apu.rs:404`: `$4003` resets only `phase`; whether the timer should also reload is unconfirmed. Normal games unaffected; Blargg timing tests may catch it.

### M16. Examples panic on bad args/ROMs — Confirmed, fixed 2026-12-20 (all examples + CLI use `args_os`, guard missing args, and propagate read/load errors instead of `args[1]`/`expect`; `interrupts` bounds-checks the vector slice)
`examples/debug_rom.rs:7`, `interrupts.rs:7`, `unknown.rs:165`, `trace.rs:8` use `args[1]` unchecked; most use `.expect("read ROM")`/`.expect("load ROM")`. `interrupts.rs:9-11` indexes `&rom[16..]` / `prg[prg.len() - 6]` without length checks. Note: workspace denies `unwrap_used` but not `expect_used`, so this is a runtime-panic issue, not a lint failure. **Fix:** match `verify.rs`/`test_rom.rs` arg handling and propagate errors. Also `env::args()` panics on non-UTF-8 paths in `src/main.rs:9` and all examples — use `args_os`.

---

## Low severity

- **`nes-core/src/cpu.rs:239-245`** — `interrupt()` pushes live `status` without clearing `BREAK`. Fixed 2026-12-20 (`BREAK` masked off unless `break_flag`). Unreachable today (no instruction sets `BREAK` in live status), latent if public `cpu.status` is mutated externally. Fix: `(self.status & !BREAK | UNUSED)`.
- **`nes-core/src/cartridge.rs:279-286`** — `prg_ram_read/write` underflow (`addr - 0x6000`) for addresses below `$6000`. Fixed 2026-12-20 (`wrapping_sub`). Safe via `Bus`, panics in debug via the public API. Use `wrapping_sub`.
- **`nes-core/src/cartridge.rs:70-80, 84-107`** — NES 2.0 headers (flags7 bits 2–3 = `0b10`) are misread via bytes 4/5; unbounded `chr_pages` (up to 255) for MMC1. Fix: reject NES 2.0 explicitly, require power-of-two PRG/CHR page counts.
- **`nes-core/src/ppu.rs:429-430, 484`** — `Y = 255` sprites never appear on line 0 (top = 256), and line 0 is never evaluated during pre-render. Uncertain hardware semantics (wrap vs off-screen); current tests set `Y = 0xFF` as "off-screen" and don't distinguish. Verify against a hardware-accurate ROM.
- **`nes-core/src/bus.rs:117-123, 129-147`** — DMA parity derives after the write's own clock, so stepped vs direct `bus.write` may see 513 vs 514 cycles; `clock_dma` discards a leftover single cycle; a second `$4014` write overwrites an in-flight DMA. Harmless only if `Nes` always consumes DMA immediately. Uncertain.
- **`nes-core/src/nes.rs:93`** — `run_frame()` `.expect("frame was ready")` panics on internal desync. Convert to a proper error.
- **`nes-core/src/nes.rs:100-102`** — `run_frames(count)` collects every 184,320-byte `Frame`; `count = 10_000` ≈ 1.8 GB. `main.rs` iterates correctly.
- **`src/bin/serve.rs:11-20`** — single-threaded, no read timeout (one idle connection stalls all requests); `HEAD` returns a body; directory requests 404 instead of `index.html`. Path traversal itself is safe (`resolve()` canonicalizes and component-checks). Localhost dev server only.
- **`web/main.js:3`** — top-level `await init()` is uncaught; a wasm fetch failure leaves a dead, silent page.
- **`nes-wasm/src/lib.rs:119-131`** — `to_rgba` silently truncates via `as_chunks` when `frame.rgb` length ≠ 256×240×3 (PPU always fills it today). Add a `debug_assert_eq!`.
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
