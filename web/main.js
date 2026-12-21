let init;
let Emulator;
try {
  ({ default: init, Emulator } = await import('./pkg/nes_wasm.js'));
  await init();
} catch (error) {
  const status = document.getElementById('cart-status');
  if (status) {
    status.textContent = `WASM LOAD ERROR: ${error instanceof Error ? error.message : String(error)}`;
    status.classList.add('error');
  }
  throw error;
}

const canvas = document.getElementById('screen');
const emulator = new Emulator();
const led = document.getElementById('led');
const hint = document.getElementById('cart-hint');
const status = document.getElementById('cart-status');

// Status line is separate from the hint (cart name): prefixes distinguish
// loading, load (parse/setup) rejection, and runtime frame errors, and the
// full message is kept on title since the line may wrap long messages.
function showStatus(message, isError = false) {
  if (status.textContent === message && status.classList.contains('error') === isError) return;
  status.textContent = message;
  status.title = message;
  status.classList.toggle('error', isError);
}

function clearStatus() {
  status.textContent = '';
  status.title = '';
  status.classList.remove('error');
}

const padBtns = {};
for (const el of document.querySelectorAll('[data-btn]')) padBtns[el.dataset.btn] = el;
let running = false;
let powerOn = true;
let lastRom = null;
let lastRomName = null;

// shortcut: ScriptProcessorNode is deprecated but needs no isolation headers
// or extra modules; move to AudioWorklet if browsers ever drop it.
const RING_SIZE = 8192;
const TARGET_FILL = 3072; // ~70 ms of audio; the ring refills when it drops below this
const MAX_FRAMES = 6; // catch-up cap per tick; also bounds the fill loop
let audio = null;

function startAudio() {
  if (audio) return;
  // Request the APU's 44.1 kHz rate; browsers may ignore it and run at
  // another rate, so push() resamples to ctx.sampleRate instead of trusting
  // the request (otherwise playback pitches and ring pacing drift).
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
      const write = (value) => {
        if (count === RING_SIZE) return false; // full: drop the rest of this frame
        ring[head] = value;
        head = (head + 1) % RING_SIZE;
        count += 1;
        return true;
      };
      const ratio = ctx.sampleRate / 44100;
      if (ratio === 1) {
        for (const value of samples) if (!write(value)) break;
        return;
      }
      // Linear-resample the 44.1 kHz APU samples to the context rate.
      for (let i = 0; i < Math.round(samples.length * ratio); i += 1) {
        const src = i / ratio;
        const lo = Math.floor(src);
        const hi = Math.min(lo + 1, samples.length - 1);
        if (!write(samples[lo] + (samples[hi] - samples[lo]) * (src - lo))) break;
      }
    },
    clear() {
      head = 0;
      tail = 0;
      count = 0;
    },
  };
}

// Drops queued audio and any stranded APU samples from the previous state.
function clearAudio() {
  if (!audio) return;
  audio.clear();
  try { emulator.audio_samples(); } catch { /* keep playing */ }
}

document.getElementById('rom').addEventListener('change', async (event) => {
  const file = event.target.files[0];
  if (!file) return;
  // Clear immediately (after capturing the File): browsers only fire
  // `change` when the selection differs, so without this re-picking the
  // same ROM after a successful load would be a silent no-op.
  event.target.value = '';
  showStatus(`LOADING ${file.name}…`);
  let bytes;
  try {
    bytes = new Uint8Array(await file.arrayBuffer());
    // Audio setup runs before load_rom so a setup failure leaves the
    // emulator and lastRom untouched, like a parse failure does.
    startAudio();
    await audio.ctx.resume();
    emulator.load_rom(bytes);
    if (!running) {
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
          showStatus(`FRAME ERROR: ${error instanceof Error ? error.message : String(error)}`, true);
          led.classList.remove('on');
        } finally {
          requestAnimationFrame(loop);
        }
      };
      requestAnimationFrame(loop);
      running = true;
    }
  } catch (error) {
    // Nothing was committed: load_rom only replaces the cartridge on
    // success and audio setup runs before it, so the emulator and
    // lastRom still hold the previous ROM. Keep its name in the hint and
    // report the rejection on the status line instead.
    hint.textContent = lastRomName ?? 'INSERT CARTRIDGE (.NES)';
    showStatus(`LOAD ERROR: ${error instanceof Error ? error.message : String(error)}`, true);
    return;
  }
  lastRom = bytes;
  lastRomName = file.name;
  hint.textContent = file.name;
  clearStatus();
  led.classList.toggle('on', powerOn);
});

document.getElementById('reset').addEventListener('click', () => {
  if (lastRom) {
    emulator.load_rom(lastRom); // load_rom resets the machine
    clearAudio();
  }
});

document.getElementById('power').addEventListener('click', () => {
  powerOn = !powerOn;
  led.classList.toggle('on', powerOn && lastRom !== null);
  if (!powerOn) {
    const ctx = canvas.getContext('2d');
    ctx.fillStyle = '#000';
    ctx.fillRect(0, 0, canvas.width, canvas.height);
    clearAudio();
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
  // Space activates a focused button on keyup; block it like keydown.
  if (PREVENT_DEFAULT.has(event.code)) event.preventDefault();
  const btn = PAD_KEYS[event.code];
  if (btn) padBtns[btn].classList.remove('on');
  emulator.press(event.code, false);
});

function releaseAll() {
  for (const el of Object.values(padBtns)) el.classList.remove('on');
  emulator.release_all();
}

window.addEventListener('blur', releaseAll);
document.addEventListener('visibilitychange', () => {
  if (document.hidden) releaseAll();
});