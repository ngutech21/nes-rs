import init, { Emulator } from './pkg/nes_wasm.js';

await init();

const canvas = document.getElementById('screen');
const emulator = new Emulator();
let running = false;

document.getElementById('rom').addEventListener('change', async (event) => {
  const file = event.target.files[0];
  if (!file) return;
  emulator.load_rom(new Uint8Array(await file.arrayBuffer()));
  if (running) return;
  running = true;
  const loop = () => {
    emulator.render(canvas);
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