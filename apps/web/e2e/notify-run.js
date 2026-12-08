// Fake-mode check of browser notifications: with permission granted, sending the fake bridge's
// trigger text makes the other synthetic user write in a direct conversation, and the page must
// raise one Web Notification for it. Run it twice against one bridge to check that a reload does
// not alert again for the earlier run's message (replayed history never alerts).
//
//   node apps/web/e2e/notify-run.js [base-url] [out-dir]
//
// Fake mode only (`bridge --fake`): the trigger text means nothing to Discord.
const { chromium } = require('playwright');

const base = (process.argv[2] || 'http://127.0.0.1:8080').replace(/\/$/, '');
const out = process.argv[3] || 'ignored/e2e';
const TRIGGER = 'swasm:notify-test';
const COMPOSER = { x: 640, y: 769 };

(async () => {
  const browser = await chromium.launch({ args: ['--use-gl=angle', '--use-angle=swiftshader', '--enable-unsafe-swiftshader'] });
  const context = await browser.newContext({ viewport: { width: 1280, height: 800 }, deviceScaleFactor: 1 });
  await context.grantPermissions(['notifications'], { origin: base });
  const page = await context.newPage();
  // Record every notification the page creates, keeping the real constructor's behaviour.
  // Headless Chromium reports `Notification.permission` as "denied" even after
  // grantPermissions, so the wrapper reports the granted permission a real browser would.
  await page.addInitScript(() => {
    const Real = window.Notification;
    window.__shown = [];
    window.Notification = class extends Real {
      static get permission() { return 'granted'; }
      static requestPermission() { return Promise.resolve('granted'); }
      constructor(title, options) {
        super(title, options);
        window.__shown.push({ title, body: options && options.body, tag: options && options.tag });
      }
    };
  });
  const errors = [];
  page.on('pageerror', (e) => errors.push(e.message));
  page.on('console', (m) => m.type() === 'error' && errors.push(m.text()));
  let ok = true;
  try {
    await page.goto(`${base}/#/channels/10/21`);
    await page.waitForFunction(() => location.hash === '#/channels/10/21', null, { timeout: 60000 });
    await page.waitForTimeout(3000);
    await page.mouse.click(COMPOSER.x, COMPOSER.y);
    await page.keyboard.type(TRIGGER, { delay: 15 });
    await page.keyboard.press('Enter');
    await page.waitForFunction(() => window.__shown.length > 0, null, { timeout: 15000 });
    // Settle, so a duplicate (for example a replayed older message) would show up too.
    await page.waitForTimeout(1500);
    const shown = await page.evaluate(() => window.__shown);
    if (shown.length === 1 && String(shown[0].tag).startsWith('swasm-')) {
      console.log(`PASS one notification: ${JSON.stringify(shown[0])}`);
    } else {
      ok = false;
      console.log(`FAIL expected exactly one tagged notification, got ${JSON.stringify(shown)}`);
    }
  } catch (error) {
    ok = false;
    console.log(`FAIL ${error.message}`);
  }
  await page.screenshot({ path: `${out}/notify.png` });
  console.log(errors.length ? `FAIL console errors: ${errors.slice(0, 3).join(' | ')}` : 'PASS no console errors');
  await browser.close();
  process.exitCode = ok && !errors.length ? 0 : 1;
})();
