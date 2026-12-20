import init, { Emulator } from './pkg/nes_wasm.js';

await init();

const canvas = document.getElementById('screen');
const emulator = new Emulator();
const led = document.getElementById('led');
const padBtns = {};
for (const el of document.querySelectorAll('[data-btn]')) padBtns[el.dataset.btn] = el;
let running = false;
let powerOn = true;
let lastRom = null;

// shortcut: ScriptProcessorNode is deprecated but needs no isolation headers
// or extra modules; move to AudioWorklet if browsers ever drop it.
const RING_SIZE = 8192;
const TARGET_FILL = 3072; // ~70 ms of audio; the ring refills when it drops below this
const MAX_FRAMES = 6; // catch-up cap per tick; also bounds the fill loop
let audio = null;

function startAudio() {
  if (audio) return;
  // Match the APU's 44.1 kHz rate so playback neither drifts nor starves the
  // ring; the browser resamples to the device rate if it differs.
  const ctx = new AudioContext({ sampleRate: 44100 });
  const processor = ctx.createScriptProcessor(2048, 0, 1);
  const ring = new Float32Array(RING_SIZE);
  let head = 0;
  let tail = 0;
  let count = 0;
  processor.onaudioprocess = (event) => {
    const out = event.outputBuffer.getChannelData(0);
    for (let i = 0; i < out.length; i += 1) {
      out[i] = count > 0 ? ring[tail] / 32768 : 0;
      if (count > 0) {
        tail = (tail + 1) % RING_SIZE;
        count -= 1;
      }
    }
  };
  processor.connect(ctx.destination);
  audio = {
    ctx,
    get count() {
      return count;
    },
    push(samples) {
      for (const value of samples) {
        if (count === RING_SIZE) break; // full: drop the rest of this frame
        ring[head] = value;
        head = (head + 1) % RING_SIZE;
        count += 1;
      }
    },
  };
}

document.getElementById('rom').addEventListener('change', async (event) => {
  const file = event.target.files[0];
  if (!file) return;
  let bytes;
  try {
    bytes = new Uint8Array(await file.arrayBuffer());
    emulator.load_rom(bytes);
  } catch (error) {
    // Keep the previous lastRom: the emulator still holds the last good ROM.
    event.target.value = '';
    document.getElementById('cart-hint').textContent =
      `ERROR: ${error instanceof Error ? error.message : String(error)}`;
    return;
  }
  lastRom = bytes;
  document.getElementById('cart-hint').textContent = file.name;
  led.classList.toggle('on', powerOn);
  startAudio();
  audio.ctx.resume();
  if (running) return;
  running = true;
  const loop = () => {
    try {
      if (powerOn) {
        // Chrome suspends contexts created without a gesture; resume heals on the first real click
        if (audio.ctx.state === 'suspended') audio.ctx.resume();
        // Run whole frames until the ring is full again, so emulation is paced by
        // the audio clock rather than the display refresh. This removes pitch
        // drift and dropouts on high-refresh or throttled displays.
        let frames = 0;
        while (audio.count < TARGET_FILL && frames < MAX_FRAMES) {
          emulator.render(canvas);
          audio.push(emulator.audio_samples());
          frames += 1;
        }
      }
    } catch (error) {
      // A failed frame must not kill the loop: drop any stranded samples and
      // surface the error instead of freezing silently.
      try { emulator.audio_samples(); } catch { /* keep the loop alive */ }
      document.getElementById('cart-hint').textContent =
        `ERROR: ${error instanceof Error ? error.message : String(error)}`;
      led.classList.remove('on');
    } finally {
      requestAnimationFrame(loop);
    }
  };
  requestAnimationFrame(loop);
});

document.getElementById('reset').addEventListener('click', () => {
  if (lastRom) emulator.load_rom(lastRom); // load_rom resets the machine
});

document.getElementById('power').addEventListener('click', () => {
  powerOn = !powerOn;
  led.classList.toggle('on', powerOn && lastRom !== null);
  if (!powerOn) {
    const ctx = canvas.getContext('2d');
    ctx.fillStyle = '#000';
    ctx.fillRect(0, 0, canvas.width, canvas.height);
  }
});

const PAD_KEYS = {
  ArrowUp: 'up', KeyW: 'up',
  ArrowDown: 'down', KeyS: 'down',
  ArrowLeft: 'left', KeyA: 'left',
  ArrowRight: 'right', KeyD: 'right',
  KeyZ: 'a', Space: 'a',
  KeyX: 'b',
  Enter: 'start',
  ShiftLeft: 'select', ShiftRight: 'select',
};

const PREVENT_DEFAULT = new Set([
  'ArrowUp', 'ArrowDown', 'ArrowLeft', 'ArrowRight', 'Enter', 'Space',
]);

window.addEventListener('keydown', (event) => {
  if (PREVENT_DEFAULT.has(event.code)) event.preventDefault();
  const btn = PAD_KEYS[event.code];
  if (btn) padBtns[btn].classList.add('on');
  emulator.press(event.code, true);
});

window.addEventListener('keyup', (event) => {
  const btn = PAD_KEYS[event.code];
  if (btn) padBtns[btn].classList.remove('on');
  emulator.press(event.code, false);
});