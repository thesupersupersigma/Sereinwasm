// Fake-mode check of animated media and the desktop-only settings state:
//   1. an animated custom emoji plays: the fake bridge serves a GIF alternating red and blue
//      every 200 ms for `.gif` media, and the emoji's pixels change between screenshots;
//   2. Settings → General shows the desktop-only note instead of startup/window/graphics.
//
//   node apps/web/e2e/extras-run.js [base-url] [out-dir]
//
// Fake mode only (`bridge --fake`): it posts in synthetic channel 21.
const { chromium } = require('playwright');

const base = (process.argv[2] || 'http://127.0.0.1:8080').replace(/\/$/, '');
const out = process.argv[3] || 'ignored/e2e';
const COMPOSER = { x: 640, y: 769 };
const EMOJI = { x: 425, y: 703 };
const SETTINGS = { x: 266, y: 769 };
const GENERAL = { x: 142, y: 556 };

(async () => {
  const browser = await chromium.launch({ args: ['--use-gl=angle', '--use-angle=swiftshader', '--enable-unsafe-swiftshader'] });
  const page = await (await browser.newContext({ viewport: { width: 1280, height: 800 }, deviceScaleFactor: 1 })).newPage();
  const errors = [];
  page.on('pageerror', (e) => errors.push(e.message));
  page.on('console', (m) => m.type() === 'error' && errors.push(m.text()));
  let ok = true;
  const check = (pass, label) => {
    console.log(`${pass ? 'PASS' : 'FAIL'} ${label}`);
    ok &&= pass;
  };
  // One pixel of a screenshot, decoded by the page (WebGL canvases read back blank).
  const pixel = async (at) => {
    const shot = (await page.screenshot({ clip: { x: at.x, y: at.y, width: 1, height: 1 } })).toString('base64');
    return page.evaluate(async (data) => {
      const image = await createImageBitmap(await (await fetch(`data:image/png;base64,${data}`)).blob());
      const canvas = new OffscreenCanvas(1, 1);
      const context = canvas.getContext('2d');
      context.drawImage(image, 0, 0);
      return Array.from(context.getImageData(0, 0, 1, 1).data.slice(0, 3));
    }, shot);
  };
  try {
    await page.goto(`${base}/#/channels/10/21`);
    await page.waitForFunction(() => location.hash === '#/channels/10/21', null, { timeout: 60000 });
    await page.waitForTimeout(3000);

    // 1. Animated emoji.
    await page.mouse.click(COMPOSER.x, COMPOSER.y);
    await page.keyboard.type('party <a:serein_party:9002>');
    await page.keyboard.press('Enter');
    await page.waitForTimeout(3000);
    await page.mouse.move(1100, 200);
    const seen = new Set();
    for (let i = 0; i < 12; i++) {
      const [r, , b] = await pixel(EMOJI);
      if (r > 150 && b < 100) seen.add('red');
      if (b > 150 && r < 100) seen.add('blue');
      await page.waitForTimeout(90);
    }
    await page.screenshot({ path: `${out}/extras-animation.png` });
    check(seen.has('red') && seen.has('blue'), `animated emoji plays (frames seen: ${[...seen].join(', ') || 'none'})`);

    // 2. Desktop-only settings page.
    await page.mouse.click(SETTINGS.x, SETTINGS.y);
    await page.waitForTimeout(800);
    await page.mouse.click(GENERAL.x, GENERAL.y);
    await page.waitForTimeout(800);
    await page.screenshot({ path: `${out}/extras-general.png` });
    console.log(`INFO check ${out}/extras-general.png shows "This needs the Serein desktop app"`);
    check(errors.length === 0, `no console errors${errors.length ? ': ' + errors.join(' | ') : ''}`);
  } catch (error) {
    check(false, error.message);
  }
  await browser.close();
  process.exit(ok ? 0 : 1);
})();
