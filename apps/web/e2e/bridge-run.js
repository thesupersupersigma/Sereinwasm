// End-to-end run of the web app against a running bridge: open one channel by deep link, send,
// edit and delete one message through the UI, and upload one small text file. A second WebSocket
// client watches the bridge's event stream and confirms each step, so nothing depends on reading
// the canvas.
//
//   node apps/web/e2e/bridge-run.js [base-url] [channel-id] [out-dir]
//
// base-url defaults to http://127.0.0.1:8080, channel-id to SWASM_TEST_CHANNEL_ID, out-dir to
// ignored/e2e. Works the same against `bridge --fake` and a live bridge (SWASM_INSECURE_DEV=1);
// in live mode the channel must be the private test channel (prompts/_rules.md). This script never
// sees the Discord token: only the bridge reads it.
const { chromium } = require('playwright');
const { socketUrl } = require('./common');
const fs = require('fs');

const base = (process.argv[2] || 'http://127.0.0.1:8080').replace(/\/$/, '');
const channel = process.argv[3] || process.env.SWASM_TEST_CHANNEL_ID;
const out = process.argv[4] || 'ignored/e2e';
if (!/^\d+$/.test(channel || '')) {
  console.error('need a numeric channel id (argument or SWASM_TEST_CHANNEL_ID)');
  process.exit(2);
}
fs.mkdirSync(out, { recursive: true });

const stamp = Date.now().toString(36);
const sent = `swasm e2e ${stamp}`;
const edited = `swasm e2e ${stamp} (edited)`;
// Layout of a 1280×800 viewport: the composer sits at the bottom of the chat column.
const COMPOSER = { x: 640, y: 769 };
const ATTACH = { x: 340, y: 769 };
const ATTACH_FILES = { x: 404, y: 690 };

// ---- observer: a plain protocol client on the same bridge -------------------------------
const events = [];
const waiters = [];
async function observe() {
  const url = await socketUrl(base);
  return new Promise((resolve, reject) => {
    const ws = new WebSocket(url);
    ws.onopen = () => ws.send(JSON.stringify({ v: 1, type: 'hello', data: { protocol_version: 1, build_id: 'e2e-observer' } }));
    ws.onerror = () => reject(new Error('observer could not connect'));
    ws.onmessage = (m) => {
      const frame = JSON.parse(m.data);
      if (frame.type === 'snapshot') resolve(ws);
      if (frame.type !== 'event') return;
      const event = frame.data.event;
      const kind = typeof event === 'string' ? event : Object.keys(event)[0];
      const text = JSON.stringify(event);
      events.push({ kind, text, event });
      for (const w of waiters.slice()) {
        if (w.test(kind, text, event)) {
          waiters.splice(waiters.indexOf(w), 1);
          w.resolve({ kind, event });
        }
      }
    };
  });
}
function waitFor(label, test, ms = 20000) {
  const hit = events.find((e) => test(e.kind, e.text, e.event));
  if (hit) return Promise.resolve({ kind: hit.kind, event: hit.event });
  return new Promise((resolve, reject) => {
    const w = { test, resolve };
    waiters.push(w);
    setTimeout(() => {
      if (waiters.includes(w)) reject(new Error(`timed out waiting for ${label}`));
    }, ms);
  });
}

(async () => {
  const results = [];
  const step = (name, ok, detail = '') => {
    results.push(`${ok ? 'PASS' : 'FAIL'} ${name}${detail ? ` (${detail})` : ''}`);
    console.log(results[results.length - 1]);
  };
  const observer = await observe();
  step('observer connected', true);

  const browser = await chromium.launch({ args: ['--use-gl=angle', '--use-angle=swiftshader', '--enable-unsafe-swiftshader'] });
  const page = await browser.newPage({ viewport: { width: 1280, height: 800 }, deviceScaleFactor: 1 });
  const errors = [];
  page.on('console', (m) => m.type() === 'error' && errors.push(m.text()));
  page.on('pageerror', (e) => errors.push(e.message));
  let messageId;
  try {
    await page.goto(`${base}/#/channels/@me/${channel}`);
    // The deep link selects the channel once the snapshot is in, and the page rewrites the
    // hash to the channel's real place.
    const initial = `#/channels/@me/${channel}`;
    await page.waitForFunction((h) => location.hash !== h, initial, { timeout: 60000 }).catch(() => {});
    await page.waitForTimeout(4000);
    const hash = await page.evaluate(() => location.hash);
    step('channel opened by link', hash.endsWith(`/${channel}`), hash);
    await page.screenshot({ path: `${out}/1-channel.png` });

    await page.mouse.click(COMPOSER.x, COMPOSER.y);
    await page.keyboard.type(sent, { delay: 15 });
    await page.keyboard.press('Enter');
    // The REST reply (SendResult) or the gateway echo (Message), whichever comes first.
    const created = await waitFor('the sent message', (kind, text) => (kind === 'Message' || kind === 'SendResult') && text.includes(sent));
    messageId = created.kind === 'Message' ? created.event.Message.id : created.event.SendResult.result.Ok.id;
    step('send', true, `message ${messageId}`);
    await page.waitForTimeout(1500);
    await page.screenshot({ path: `${out}/2-sent.png` });

    // Edit: ArrowUp in the empty composer edits the last own message (Serein's keybind).
    await page.mouse.click(COMPOSER.x, COMPOSER.y);
    await page.keyboard.press('ArrowUp');
    await page.waitForTimeout(800);
    // The edit replaces the composer's text; focus it and select everything.
    await page.mouse.click(COMPOSER.x, COMPOSER.y);
    await page.keyboard.press('Control+A');
    await page.keyboard.type(edited, { delay: 15 });
    await page.keyboard.press('Enter');
    await waitFor('the edit', (kind, text) => text.includes(edited) && text.includes(`"${messageId}"`));
    step('edit', true);
    await page.waitForTimeout(1500);
    await page.screenshot({ path: `${out}/3-edited.png` });

    // Delete: with Shift held, hovering a message shows a red quick-delete button at the right
    // of its toolbar. Hover the newest message (just above the composer) and find that button.
    await page.keyboard.down('Shift');
    await page.mouse.move(COMPOSER.x, COMPOSER.y - 60);
    await page.waitForTimeout(800);
    await page.screenshot({ path: `${out}/4-hover.png` });
    // Only click when our message is certainly the newest one in the channel; otherwise the
    // hovered row could be someone else's, so delete ours by id over the protocol instead.
    const newer = events.some((e) => e.kind === 'Message' && e.event.Message.channel === channel && BigInt(e.event.Message.id) > BigInt(messageId));
    const trash = newer ? null : await findRed(page, { x: 640, y: 560, w: 420, h: 180 });
    if (trash) {
      await page.mouse.click(trash.x, trash.y);
    } else {
      console.log(newer ? 'another message arrived; deleting by id instead of clicking' : 'no quick-delete button found; deleting by id');
      protocolDelete(observer, channel, messageId);
    }
    await page.keyboard.up('Shift');
    await waitFor('the delete', (kind, text) => kind === 'Delete' && text.includes(`"${messageId}"`));
    step(trash ? 'delete' : 'delete (by id, not through the UI)', !!trash);
    messageId = undefined;
    await page.waitForTimeout(1500);
    await page.screenshot({ path: `${out}/5-deleted.png` });

    // Upload: one small text file through the composer's "+" → "Attach files" picker, sent
    // with a caption, then removed again by id (the UI delete path is proven above).
    const filename = `swasm-e2e-${stamp}.txt`;
    const chooser = page.waitForEvent('filechooser', { timeout: 15000 });
    await page.mouse.click(ATTACH.x, ATTACH.y);
    await page.waitForTimeout(800);
    await page.mouse.click(ATTACH_FILES.x, ATTACH_FILES.y);
    await (await chooser).setFiles({ name: filename, mimeType: 'text/plain', buffer: Buffer.from('Sereinwasm upload check\n') });
    await page.waitForTimeout(1500);
    await page.screenshot({ path: `${out}/6-staged.png` });
    await page.mouse.click(COMPOSER.x, COMPOSER.y);
    await page.keyboard.type(`${sent} (file)`, { delay: 15 });
    await page.keyboard.press('Enter');
    const upload = await waitFor('the uploaded file', (kind, text) => kind === 'Message' && text.includes(filename), 60000);
    messageId = upload.event.Message.id;
    step('upload', true, `message ${messageId}`);
    await page.waitForTimeout(1500);
    await page.screenshot({ path: `${out}/7-uploaded.png` });
    protocolDelete(observer, channel, messageId);
    await waitFor('the upload clean-up', (kind, text) => kind === 'Delete' && text.includes(`"${messageId}"`));
    messageId = undefined;
    step('upload removed', true);
  } catch (error) {
    step('run', false, error.message);
    await page.screenshot({ path: `${out}/failed.png` }).catch(() => {});
  } finally {
    if (messageId) {
      // Leave nothing behind in the channel after a failed run.
      protocolDelete(observer, channel, messageId);
      const gone = await waitFor('the clean-up delete', (kind, text) => kind === 'Delete' && text.includes(`"${messageId}"`), 10000).then(() => true, () => false);
      console.log(gone ? `cleaned up message ${messageId}` : `NOTE: message ${messageId} may still exist in channel ${channel}`);
    }
    step('no console errors', errors.length === 0, errors.slice(0, 3).join(' | '));
    observer.close();
    await browser.close();
    process.exitCode = results.some((r) => r.startsWith('FAIL')) ? 1 : 0;
  }
})();

function protocolDelete(ws, channel, message) {
  ws.send(JSON.stringify({ v: 1, type: 'action', data: { request_id: 1, command: { Delete: { channel, message } } } }));
}

// Centre of the reddest blob inside a region of the page, found by decoding a screenshot in
// the page itself (no image libraries needed). The only red in a message toolbar is delete.
async function findRed(page, r) {
  const png = (await page.screenshot({ clip: { x: r.x, y: r.y, width: r.w, height: r.h } })).toString('base64');
  const hit = await page.evaluate(async (data) => {
    const img = new Image();
    img.src = `data:image/png;base64,${data}`;
    await img.decode();
    const c = new OffscreenCanvas(img.width, img.height);
    const g = c.getContext('2d');
    g.drawImage(img, 0, 0);
    const px = g.getImageData(0, 0, img.width, img.height).data;
    let n = 0, sx = 0, sy = 0;
    for (let y = 0; y < img.height; y++) {
      for (let x = 0; x < img.width; x++) {
        const i = (y * img.width + x) * 4;
        if (px[i] > 180 && px[i + 1] < 110 && px[i + 2] < 110) { n++; sx += x; sy += y; }
      }
    }
    return n >= 12 ? { x: sx / n, y: sy / n } : null;
  }, png);
  return hit && { x: r.x + hit.x, y: r.y + hit.y };
}
