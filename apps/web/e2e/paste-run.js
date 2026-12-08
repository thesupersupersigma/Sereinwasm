// Fake-mode check of the composer's clipboard and drag-and-drop paths (paste.rs) and of device
// preferences kept in localStorage (prefs.rs):
//   1. pasted text lands in the composer and is sent;
//   2. pasted text longer than one message is attached as message.txt;
//   3. a pasted file (browser `paste` event with files) is attached;
//   4. a dropped file is attached;
//   5. a saved preference (language) is applied on load and kept.
// Each send is confirmed by a protocol observer seeing the bridge's Message event.
//
//   node apps/web/e2e/paste-run.js [base-url] [out-dir]
//
// Fake mode only (`bridge --fake`): it posts in synthetic channel 21.
const { chromium } = require('playwright');
const { socketUrl } = require('./common');

const base = (process.argv[2] || 'http://127.0.0.1:8080').replace(/\/$/, '');
const out = process.argv[3] || 'ignored/e2e';
const COMPOSER = { x: 640, y: 769 };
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
  const context = await browser.newContext({ viewport: { width: 1280, height: 800 }, deviceScaleFactor: 1 });
  await context.grantPermissions(['clipboard-read', 'clipboard-write'], { origin: base });
  const page = await context.newPage();
  // A preference saved by an earlier visit, plus a field from some other build.
  await page.addInitScript(() => {
    if (!sessionStorage.getItem('seeded')) {
      localStorage.setItem('swasm.prefs.v1', JSON.stringify({ language: 'de', from_another_build: 1 }));
      sessionStorage.setItem('seeded', '1');
    }
  });
  const errors = [];
  page.on('pageerror', (e) => errors.push(e.message));
  page.on('console', (m) => m.type() === 'error' && errors.push(m.text()));
  let ok = true;
  const check = (pass, label) => {
    console.log(`${pass ? 'PASS' : 'FAIL'} ${label}`);
    ok &&= pass;
  };
  const composer = async () => {
    await page.mouse.click(COMPOSER.x, COMPOSER.y);
    await page.waitForTimeout(200);
  };
  try {
    await page.goto(`${base}/#/channels/10/21`);
    await page.waitForFunction(() => location.hash === '#/channels/10/21', null, { timeout: 60000 });
    await page.waitForTimeout(3000);

    // 1. Text paste.
    const short = `swasm-paste-${stamp}`;
    await composer();
    await page.keyboard.type('typed ');
    await page.evaluate((t) => navigator.clipboard.writeText(t), short);
    await page.keyboard.press('Control+V');
    await page.waitForTimeout(500);
    await page.keyboard.press('Enter');
    check(await sawMessage(`typed ${short}`), 'pasted text sent with the typed text');

    // 2. Text longer than one message becomes message.txt.
    const long = `swasm-long-${stamp} ` + 'x'.repeat(2100);
    await composer();
    await page.evaluate((t) => navigator.clipboard.writeText(t), long);
    await page.keyboard.press('Control+V');
    await page.waitForTimeout(500);
    await page.keyboard.press('Enter');
    check(await sawMessage('message.txt'), 'long pasted text attached as message.txt');

    // 3. A pasted file: the shortcut asks, the browser's paste event carries the file.
    await composer();
    await page.evaluate(() => navigator.clipboard.writeText(''));
    await page.keyboard.press('Control+V');
    await page.evaluate((name) => {
      const data = new DataTransfer();
      data.items.add(new File(['pasted file body'], name, { type: 'text/plain' }));
      const event = new ClipboardEvent('paste', { clipboardData: data, bubbles: true, cancelable: true });
      (document.activeElement || document).dispatchEvent(event);
    }, `pasted-${stamp}.txt`);
    await page.waitForTimeout(500);
    await composer();
    await page.keyboard.press('Enter');
    check(await sawMessage(`pasted-${stamp}.txt`), 'pasted file attached and sent');

    // 4. A dropped file.
    const drop = await page.evaluateHandle((name) => {
      const data = new DataTransfer();
      data.items.add(new File(['dropped file body'], name, { type: 'text/plain' }));
      return data;
    }, `dropped-${stamp}.txt`);
    await page.dispatchEvent('canvas', 'dragover', { dataTransfer: drop });
    await page.dispatchEvent('canvas', 'drop', { dataTransfer: drop });
    await page.waitForTimeout(500);
    await composer();
    await page.keyboard.press('Enter');
    check(await sawMessage(`dropped-${stamp}.txt`), 'dropped file attached and sent');

    // 5. The saved language is applied (screenshot) and the stored value survives the load.
    await page.screenshot({ path: `${out}/paste-prefs-de.png` });
    const saved = await page.evaluate(() => JSON.parse(localStorage.getItem('swasm.prefs.v1')));
    check(saved && saved.language === 'de', `saved preference kept (${JSON.stringify(saved)})`);

    // 6. Changing a setting saves it, and a reload restores it: Settings → Appearance → Dark.
    await page.mouse.click(266, 769);
    await page.waitForTimeout(800);
    await page.mouse.click(480, 192);
    await page.waitForTimeout(800);
    const after = await page.evaluate(() => JSON.parse(localStorage.getItem('swasm.prefs.v1')));
    check(after && after.theme === 'dark' && after.language === 'de', `changed theme saved (theme=${after && after.theme})`);
    await page.reload();
    await page.waitForTimeout(6000);
    // Read the message area's background from a screenshot: a WebGL canvas reads back blank.
    const shot = (await page.screenshot({ clip: { x: 600, y: 380, width: 8, height: 8 } })).toString('base64');
    const dark = await page.evaluate(async (png) => {
      const image = new Image();
      image.src = `data:image/png;base64,${png}`;
      await image.decode();
      const probe = document.createElement('canvas');
      probe.width = 8; probe.height = 8;
      const g = probe.getContext('2d');
      g.drawImage(image, 0, 0);
      const [r, gg, b] = g.getImageData(4, 4, 1, 1).data;
      return r + gg + b < 200;
    }, shot);
    await page.screenshot({ path: `${out}/paste-prefs-dark.png` });
    check(dark, 'dark theme restored after reload');
  } catch (error) {
    ok = false;
    console.log(`FAIL ${error.message}`);
  }
  check(!errors.length, errors.length ? `console errors: ${errors.slice(0, 3).join(' | ')}` : 'no console errors');
  observer.close();
  await browser.close();
  process.exitCode = ok ? 0 : 1;
})();
