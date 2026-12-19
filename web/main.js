import init, { Emulator } from './pkg/nes_wasm.js';

await init();

const canvas = document.getElementById('screen');
const emulator = new Emulator();
let running = false;

// shortcut: ScriptProcessorNode is deprecated but needs no isolation headers
// or extra modules; move to AudioWorklet if browsers ever drop it.
const RING_SIZE = 8192;
let audio = null;

function startAudio() {
  if (audio) return;
  const ctx = new AudioContext();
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
  emulator.load_rom(new Uint8Array(await file.arrayBuffer()));
  startAudio();
  audio.ctx.resume();
  if (running) return;
  running = true;
  const loop = () => {
    emulator.render(canvas);
    audio.push(emulator.audio_samples());
    requestAnimationFrame(loop);
  };
  requestAnimationFrame(loop);
});

const PREVENT_DEFAULT = new Set([
  'ArrowUp', 'ArrowDown', 'ArrowLeft', 'ArrowRight', 'Enter', 'Space',
]);

window.addEventListener('keydown', (event) => {
  if (PREVENT_DEFAULT.has(event.code)) event.preventDefault();
  emulator.press(event.code, true);
});

window.addEventListener('keyup', (event) => {
  emulator.press(event.code, false);
});