import assert from 'node:assert/strict';
import { after, before, test } from 'node:test';
import puppeteer from 'puppeteer-core';
import { netrai, site, size } from './setup.js';

let web, server, b, B;
before(async () => {
  web = await site();
  server = await netrai();
  B = web.url;
  b = await puppeteer.connect({ browserURL: server.url, defaultViewport: { width: 900, height: 600 } });
});
after(async () => {
  await b?.disconnect();
  await server?.close();
  web?.close();
});

const check = (name, run) =>
  test(name, async () => {
    const page = await b.newPage();
    page.setDefaultTimeout(8000);
    try {
      await run(page);
    } finally {
      await page.close();
    }
  });
const out = (page) => page.$eval('#out', (e) => e.textContent);

check('goto', async (p) => {
  const r = await p.goto(B);
  assert.equal(r.status(), 200);
  assert.match(await r.text(), /Welcome/);
  assert.equal(await p.title(), 'Home');
  assert.match(await p.content(), /Second page/);
});

check('form', async (p) => {
  await p.goto(B);
  await p.type('#who', 'Ann');
  await p.select('#size', 'l');
  await p.click('#ok');
  await p.click('#f button');
  assert.equal(await out(p), 'sent Ann l true');
});

check('nav', async (p) => {
  await p.goto(B);
  await Promise.all([p.waitForNavigation(), p.click('a')]);
  assert.equal(await p.title(), 'Two');
  await p.goBack();
  assert.equal(await p.title(), 'Home');
});

check('wait', async (p) => {
  await p.goto(B);
  await p.click('#late');
  await p.waitForFunction(() => document.querySelector('#out').textContent === 'late text');
  await p.waitForSelector('h1', { visible: true });
});

check('dialog', async (p) => {
  p.on('dialog', (d) => d.accept());
  await p.goto(B);
  await p.evaluate(() => {
    out.textContent = String(confirm('x'));
  });
  assert.equal(await out(p), 'true');
});

check('shot', async (p) => {
  await p.goto(B);
  assert.deepEqual(size(await p.screenshot()), [900, 600]);
  await p.screenshot({ fullPage: true });
  const h = await p.$('h1');
  await h.screenshot();
});

check('expose', async (p) => {
  await p.exposeFunction('twice', (x) => x * 2);
  await p.goto(B);
  assert.equal(await p.evaluate(() => twice(4)), 8);
});

check('locator', async (p) => {
  await p.goto(B);
  await p.locator('::-p-text(Far)').click();
  assert.equal(await out(p), 'far');
  await p.locator('#who').fill('zed');
  assert.equal(await p.$eval('#who', (e) => e.value), 'zed');
});

check('cookies', async (p) => {
  await p.goto(B + '/two');
  assert.equal(
    (await b.cookies()).some((c) => c.name === 'k'),
    true,
  );
});

check('response', async (p) => {
  await p.goto(B);
  const [r] = await Promise.all([
    p.waitForResponse((r) => r.url().endsWith('/api')),
    p.evaluate(() => {
      fetch('/api');
    }),
  ]);
  assert.deepEqual(await r.json(), { v: 'from api' });
});

check('popup', async (p) => {
  await p.goto(B);
  const [q] = await Promise.all([new Promise((f) => p.once('popup', f)), p.click('a[target]')]);
  await q.waitForSelector('h1');
  assert.equal(await q.title(), 'Two');
});

check('context', async () => {
  const c = await b.createBrowserContext();
  const q = await c.newPage();
  await q.goto(B);
  assert.equal((await c.cookies()).length, 0);
  await c.close();
});
