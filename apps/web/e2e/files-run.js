// Fake-mode check of per-account preferences (account.rs) and attachment downloads
// (downloads.rs + the bridge's /download route):
//   1. channel preferences saved by an earlier visit (WELCOME collapsed) are restored, and a
//      change (expanding it) is saved back to localStorage;
//   2. a dropped file is sent, and its "Download" button saves it through /download with its name.
//
//   node apps/web/e2e/files-run.js [base-url] [out-dir]
//
// Fake mode only (`bridge --fake`): synthetic account 1, category 23, channel 21.
const { chromium } = require('playwright');
const { socketUrl } = require('./common');

const base = (process.argv[2] || 'http://127.0.0.1:8080').replace(/\/$/, '');
const out = process.argv[3] || 'ignored/e2e';
const COMPOSER = { x: 640, y: 769 };
const WELCOME = { x: 117, y: 112 };
const DOWNLOAD = { x: 769, y: 677 };
const KEY = 'swasm.channels.v1.1';
const stamp = Date.now().toString(36);

const events = [];
async function observe() {
  const url = await socketUrl(base);
  return new Promise((resolve, reject) => {
    const ws = new WebSocket(url);
    ws.onopen = () => ws.send(JSON.stringify({ v: 1, type: 'hello', data: { protocol_version: 1, build_id: 'e2e-observer' } }));
    ws.onerror = () => reject(new Error('observer could not connect'));
    ws.onmessage = (m) => {
      if (typeof m.data !== 'string') return;
      const frame = JSON.parse(m.data);
      if (frame.type === 'snapshot') resolve(ws);
      if (frame.type === 'event') events.push(JSON.stringify(frame.data.event));
    };
  });
}
async function sawMessage(needle, ms = 15000) {
  const end = Date.now() + ms;
  while (Date.now() < end) {
    if (events.some((e) => e.startsWith('{"Message"') && e.includes(needle))) return true;
    await new Promise((r) => setTimeout(r, 100));
  }
  return false;
}

(async () => {
  const observer = await observe();
  const browser = await chromium.launch({ args: ['--use-gl=angle', '--use-angle=swiftshader', '--enable-unsafe-swiftshader'] });
  const context = await browser.newContext({ viewport: { width: 1280, height: 800 }, deviceScaleFactor: 1, acceptDownloads: true });
  const page = await context.newPage();
  await page.addInitScript((key) => {
    if (!sessionStorage.getItem('seeded')) {
      localStorage.setItem(key, JSON.stringify({ collapsed_categories: ['23'] }));
      sessionStorage.setItem('seeded', '1');
    }
  }, KEY);
  const errors = [];
  page.on('pageerror', (e) => errors.push(e.message));
  page.on('console', (m) => m.type() === 'error' && errors.push(m.text()));
  let ok = true;
  const check = (pass, label) => {
    console.log(`${pass ? 'PASS' : 'FAIL'} ${label}`);
    ok &&= pass;
  };
  const saved = () => page.evaluate((key) => JSON.parse(localStorage.getItem(key) || 'null'), KEY);
  try {
    await page.goto(`${base}/#/channels/10/21`);
    await page.waitForFunction(() => location.hash === '#/channels/10/21', null, { timeout: 60000 });
    await page.waitForTimeout(3000);
    await page.screenshot({ path: `${out}/files-collapsed.png` });

    // 1. Restored collapsed category: one click expands it, and that is saved.
    await page.mouse.click(WELCOME.x, WELCOME.y);
    await page.waitForTimeout(800);
    const after = await saved();
    check(after && Array.isArray(after.collapsed_categories) && after.collapsed_categories.length === 0,
      `restored preferences, change saved (${JSON.stringify(after && after.collapsed_categories)})`);
    await page.screenshot({ path: `${out}/files-expanded.png` });

    // 2. Send a file, then save it with the card's Download button.
    const name = `save-me-${stamp}.txt`;
    await page.mouse.click(COMPOSER.x, COMPOSER.y);
    await page.evaluate((name) => {
      const data = new DataTransfer();
      data.items.add(new File(['hello download'], name, { type: 'text/plain' }));
      const canvas = document.querySelector('canvas');
      for (const type of ['dragenter', 'dragover', 'drop']) {
        canvas.dispatchEvent(new DragEvent(type, { dataTransfer: data, bubbles: true, cancelable: true, clientX: 640, clientY: 400 }));
      }
    }, name);
    await page.waitForTimeout(800);
    await page.keyboard.press('Enter');
    check(await sawMessage(name), `file sent (${name})`);
    await page.waitForTimeout(1500);
    const download = page.waitForEvent('download', { timeout: 10000 }).catch(() => null);
    await page.mouse.click(DOWNLOAD.x, DOWNLOAD.y);
    const file = await download;
    check(!!file && file.suggestedFilename() === name, `download saved as ${file && file.suggestedFilename()}`);
    if (file) {
      const path = `${out}/${name}`;
      await file.saveAs(path);
      check(require('fs').statSync(path).size > 0, 'download has content (fake mode: a placeholder)');
    }
    await page.screenshot({ path: `${out}/files-download.png` });
    check(errors.length === 0, `no console errors${errors.length ? ': ' + errors.join(' | ') : ''}`);
  } catch (error) {
    check(false, error.message);
  }
  observer.close();
  await browser.close();
  process.exit(ok ? 0 : 1);
})();
