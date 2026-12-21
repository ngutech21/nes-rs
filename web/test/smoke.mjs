// Browser smoke test: loads the WASM shell, boots rendering.nes, checks that
// frames render deterministically and that keyboard input reaches the adapter.
// Run via `just test-web` from the repo root.
import { createServer } from 'node:http';
import { readFile, readdir } from 'node:fs/promises';
import { existsSync } from 'node:fs';
import { execFileSync } from 'node:child_process';
import { homedir } from 'node:os';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { chromium } from 'playwright-core';

const webRoot = resolve(fileURLToPath(import.meta.url), '../..');
const romPath = resolve(webRoot, '../nes-core/roms/rendering.nes');
const MIME = {
  '.html': 'text/html',
  '.js': 'text/javascript',
  '.wasm': 'application/wasm',
  '.woff2': 'font/woff2',
};

const server = createServer(async (req, res) => {
  const pathname = new URL(req.url, 'http://localhost').pathname;
  const path = join(webRoot, pathname === '/' ? 'index.html' : pathname);
  try {
    const body = await readFile(path);
    res.writeHead(200, { 'content-type': MIME[path.slice(path.lastIndexOf('.'))] ?? 'application/octet-stream' });
    res.end(body);
  } catch {
    res.writeHead(404).end();
  }
});
await new Promise((done) => server.listen(0, done));
const baseURL = `http://localhost:${server.address().port}`;

async function launchBrowser() {
  try {
    return await chromium.launch();
  } catch {
    // Installed playwright-core may not match the cached browser revision.
    const cache = join(homedir(), 'Library/Caches/ms-playwright');
    if (existsSync(cache)) {
      for (const entry of (await readdir(cache)).sort().reverse()) {
        const exe = join(cache, entry, 'chrome-headless-shell-mac-arm64/chrome-headless-shell');
        if (existsSync(exe)) return await chromium.launch({ executablePath: exe });
      }
    }
    return await chromium.launch({
      executablePath: '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
    });
  }
}

const checks = [];
function check(name, ok, detail = '') {
  checks.push({ name, ok, detail });
  console.log(`${ok ? 'ok' : 'FAIL'} ${name}${detail ? ` — ${detail}` : ''}`);
}

const browser = await launchBrowser();
const page = await browser.newPage();
const errors = [];
page.on('pageerror', (error) => errors.push(String(error)));

// goto resolves after main.js finishes, and its top-level await on init()
// guarantees the wasm bundle is ready before we touch it.
await page.goto(baseURL);

const expectedCommit = execFileSync('git', ['rev-parse', '--short', 'HEAD'], { encoding: 'utf8' }).trim();
const displayedCommit = await page.evaluate(() => document.getElementById('version')?.textContent);
check('corner shows the deployed commit SHA', displayedCommit === expectedCommit, `displayed=${displayedCommit} expected=${expectedCommit}`);

const screenAspect = await page.evaluate(() => {
  const canvas = document.getElementById('screen');
  return canvas.clientWidth / canvas.clientHeight;
});
check('screen displays at 4:3', Math.abs(screenAspect - 4 / 3) < 0.01, `ratio=${screenAspect.toFixed(4)}`);

const controlsBelowScreen = await page.evaluate(() => {
  const screen = document.getElementById('screen').getBoundingClientRect();
  return ['power', 'reset'].every((id) => document.getElementById(id).getBoundingClientRect().top >= screen.bottom);
});
check('power and reset sit below the screen', controlsBelowScreen);

const invalidRomError = await page.evaluate(async () => {
  const { Emulator } = await import('/pkg/nes_wasm.js');
  try {
    new Emulator().load_rom(new Uint8Array([1, 2, 3]));
    return null;
  } catch (error) {
    return String(error);
  }
});
check('load_rom rejects a truncated ROM', invalidRomError !== null, invalidRomError ?? 'no error thrown');

async function bootAndHash() {
  await page.setInputFiles('#rom', romPath);
  const hasPixels = await page
    .waitForFunction(
      () => {
        const data = document.getElementById('screen').getContext('2d').getImageData(0, 0, 256, 240).data;
        for (let i = 0; i < data.length; i += 4) if (data[i] || data[i + 1] || data[i + 2]) return true;
        return false;
      },
      undefined,
      { timeout: 10_000 },
    )
    .then(() => true)
    .catch(() => false);
  // The rendering scene is static after warm-up; let the rAF loop settle.
  await page.waitForTimeout(700);
  return page.evaluate(() => {
    const data = document.getElementById('screen').getContext('2d').getImageData(0, 0, 256, 240).data;
    let hash = 0x811c9dc5;
    for (const byte of data) hash = Math.imul(hash ^ byte, 0x01000193);
    return hash >>> 0;
  }).then((hash) => ({ hasPixels, hash }));
}

const first = await bootAndHash();
check('ROM boots and renders a non-blank frame', first.hasPixels);

await page.reload();
const second = await bootAndHash();
check('rendering is deterministic across reloads', first.hash === second.hash, `hash=${first.hash}`);

const sampleStream = await page.evaluate(async (bytes) => {
  const { Emulator } = await import('/pkg/nes_wasm.js');
  const emulator = new Emulator();
  emulator.load_rom(new Uint8Array(bytes));
  const canvas = document.createElement('canvas');
  canvas.width = 256;
  canvas.height = 240;
  emulator.render(canvas);
  const samples = emulator.audio_samples();
  return samples instanceof Int16Array && samples.length > 0;
}, Array.from(await readFile(romPath)));
check('render returns an audio sample stream', sampleStream);

const buttons = await page.evaluate(async () => {
  const { Emulator } = await import('/pkg/nes_wasm.js');
  const emulator = new Emulator();
  emulator.press('ArrowRight', true);
  const held = emulator.buttons();
  emulator.press('ArrowRight', false);
  return { held, released: emulator.buttons() };
});
check('adapter tracks held controller bits', buttons.held === 0b1000_0000 && buttons.released === 0, JSON.stringify(buttons));

await page.keyboard.down('ArrowRight');
await page.keyboard.up('ArrowRight');
check('shell forwards keyboard events without errors', errors.length === 0, errors.join('; '));

await browser.close();
server.closeAllConnections();
server.close();

const failed = checks.filter((entry) => !entry.ok);
console.log(failed.length ? `\n${failed.length} smoke check(s) failed` : '\nall smoke checks passed');
process.exit(failed.length ? 1 : 0);