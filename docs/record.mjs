// Repeats the two tasks in demo.js and saves what Netrai draws at each step, for the page to play.
// Google Chrome, driven by Playwright, only turns the pictures into WebP and draws the link preview.
//
//   npm ci --prefix ../tests/clients && node record.mjs path/to/netrai
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { createRequire } from 'node:module';
import fs from 'node:fs';
import path from 'node:path';

const { chromium } = createRequire(new URL('../tests/clients/', import.meta.url))('playwright-core');
const here = name => new URL(name, import.meta.url), chrome = process.env.CHROME, tape = process.env.TAPES;
const fill = value => control => control.fill(value), click = control => control.click(), look = null;
const enter = async (control, page) => { await control.press('Enter'); await page.waitForURL(/search=/); };

// The address to open, then one line for each step after it: the control, and what to do with it.
const tasks = {
  order: ['https://www.saucedemo.com/',
    ['#user-name', fill('standard_user')], ['#password', fill('secret_sauce')], ['#login-button', click],
    ['[data-test=add-to-cart-sauce-labs-backpack]', click], ['.shopping_cart_link', click], ['#checkout', click],
    ['#first-name', fill('Asha')], ['#last-name', fill('Rao')], ['#postal-code', fill('560001')], ['#continue', click], ['#finish', click],
    ['h2', look]],
  fact: ['https://en.wikipedia.org/wiki/Special:Search',
    ['#searchText input', fill('web browser')], ['#searchText input', enter], ['.mw-search-result-heading a', click],
    ['p a[title="Google Chrome"]', look], ['p a[title="Google Chrome"]', look]],
};

const press = await (await chromium.launch(chrome ? { executablePath: chrome } : { channel: 'chrome' })).newPage({ viewport: { width: 1200, height: 630 } });
const webp = png => press.evaluate(async png => {
  const image = await createImageBitmap(new Blob([Uint8Array.fromBase64(png)]));
  const canvas = Object.assign(document.createElement('canvas'), { width: image.width, height: image.height });
  canvas.getContext('2d').drawImage(image, 0, 0);
  return canvas.toDataURL('image/webp', .8).split(',')[1];
}, png.toString('base64'));

fs.rmSync(here('shots'), { recursive: true, force: true }); fs.mkdirSync(here('shots'));
const boxes = {};
await Promise.all(Object.entries(tasks).map(async ([name, [url, ...steps]]) => {
  const server = spawn(path.resolve(process.argv[2]), [...(tape ? ['--replay', `${tape}/${name}.tape`] : []), 'serve', '--port', '0'], { stdio: ['ignore', 'pipe', 'inherit'] });
  process.on('exit', () => server.kill());
  const [ready] = await once(server.stdout, 'data'), netrai = await chromium.connectOverCDP(String(ready).match(/http:\S+/)[0]);
  const page = await (await netrai.newContext({ viewport: { width: 1280, height: 800 }, deviceScaleFactor: 2 })).newPage();
  const save = async i => {
    // The article's photos have licences of their own, so they are left out.
    await page.evaluate(() => { document.head.appendChild(document.createElement('style')).textContent = 'figure, .searchResultImage-thumbnail { display: none !important }'; });
    fs.writeFileSync(here(`shots/${name}-${String(i).padStart(2, '0')}.webp`), Buffer.from(await webp(await page.screenshot()), 'base64'));
  };
  await page.goto(url); await save(0);
  boxes[name] = [null];
  for (const [i, [target, act]] of steps.entries()) {
    const control = page.locator(target).first(), b = await control.boundingBox();
    if (name === 'fact' && !act) { // From "Google Chrome" to the end of "market share)".
      const end = await page.locator('p:has(a[title="Google Chrome"]) a:text-is("market share")').first().boundingBox();
      if (end.y === b.y) b.width = end.x + end.width + 6 - b.x;
    }
    boxes[name].push([b.x, b.y, b.width, b.height].map(Math.round));
    if (act) { await act(control, page); await page.waitForTimeout(500); await save(i + 1); }
  }
}));
fs.writeFileSync(here('shots/boxes.js'), `// Where each step's control was, in a window of 1280 by 800. Written by record.mjs.\nconst BOXES = ${JSON.stringify({ order: boxes.order, fact: boxes.fact })};\n`);
await press.goto(here('index.html#card').href, { waitUntil: 'networkidle' });
fs.writeFileSync(here('card.png'), await press.screenshot());
process.exit();
