import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { after, before, test } from 'node:test';
import { chromium } from 'playwright-core';
import { netrai, site, size } from './setup.js';

let web, server, browser, B;
before(async () => {
  web = await site();
  server = await netrai();
  B = web.url;
  browser = await chromium.connectOverCDP(server.url);
});
after(async () => {
  await browser?.close();
  await server?.close();
  web?.close();
});

const check = (name, run) =>
  test(name, async () => {
    const context = await browser.newContext({ viewport: { width: 1000, height: 700 } });
    const page = await context.newPage();
    page.setDefaultTimeout(8000);
    try {
      await run(page, context);
    } finally {
      await context.close();
    }
  });
const out = (page) => page.locator('#out').textContent();

check('goto', async (p) => {
  const r = await p.goto(B);
  assert.equal(r.status(), 200);
  assert.equal(await p.title(), 'Home');
  assert.match(await r.text(), /Welcome/);
  assert.equal((await p.goto(B + '/nope')).status(), 404);
});

check('locators', async (p) => {
  await p.goto(B);
  assert.equal(await p.getByRole('heading').textContent(), 'Welcome');
  assert.equal(await p.getByText('hidden words').isVisible(), false);
  assert.equal(await p.getByRole('button', { name: 'Off' }).isEnabled(), false);
  assert.equal(await p.locator('button').count(), 10);
});

check('style and script tags', async (p) => {
  await p.goto(B);
  await p.addStyleTag({ content: 'h1{display:none}' });
  await p.addScriptTag({ content: 'window.added = 1' });
  assert.equal(await p.locator('h1').isVisible(), false);
  assert.equal(await p.evaluate('added'), 1);
});

check('form', async (p) => {
  await p.goto(B);
  await p.getByLabel('Name').fill('Ann');
  await p.getByLabel('Size').selectOption('l');
  await p.getByLabel('Agree').check();
  await p.getByRole('button', { name: 'Send' }).click();
  assert.equal(await out(p), 'sent Ann l true');
});

check('typing', async (p) => {
  await p.goto(B);
  const w = p.locator('#who');
  await w.click();
  await p.keyboard.type('Hello');
  await p.keyboard.press('Shift+ArrowLeft');
  await p.keyboard.press('Backspace');
  await w.pressSequentially('p!');
  assert.equal(await w.inputValue(), 'Hellp!');
  await w.fill('');
  assert.equal(await w.inputValue(), '');
  await p.locator('#key').press('Shift+A');
  assert.equal(await out(p), 'A+shift');
});

check('enter submits', async (p) => {
  await p.goto(B);
  await p.locator('#who').fill('Bo');
  await p.locator('#who').press('Enter');
  assert.equal(await out(p), 'sent Bo s false');
});

check('navigation', async (p) => {
  await p.goto(B);
  await p.getByText('Second page').click();
  await p.waitForURL('**/two');
  assert.equal(await p.title(), 'Two');
  await p.goBack();
  assert.equal(await p.title(), 'Home');
  await p.goForward();
  assert.equal(await p.title(), 'Two');
  await p.reload();
  assert.equal(await p.title(), 'Two');
});

check('popup', async (p) => {
  await p.goto(B);
  const [q] = await Promise.all([p.waitForEvent('popup'), p.getByText('New window').click()]);
  await q.waitForLoadState();
  assert.equal(await q.title(), 'Two');
});

check('hover menu', async (p) => {
  await p.goto(B);
  assert.equal(await p.getByText('Hidden item').isVisible(), false);
  await p.getByText('Menu').first().hover();
  await p.getByText('Hidden item').click();
  assert.equal(await out(p), 'menu item');
});

check('waiting', async (p) => {
  await p.goto(B);
  await p.getByRole('button', { name: 'Later' }).click();
  await p.getByText('late text').waitFor();
  await p.waitForFunction(() => document.title === 'Home');
  await assert.rejects(p.locator('#none').waitFor({ timeout: 400 }), /Timeout/);
});

check('dialogs', async (p) => {
  await p.goto(B);
  p.once('dialog', (d) => {
    assert.equal(d.message(), 'Sure?');
    d.accept();
  });
  await p.getByText('Ask').click();
  assert.equal(await out(p), 'true');
  await p.getByText('Ask').click();
  assert.equal(await out(p), 'false');
});

check('network', async (p) => {
  await p.goto(B);
  const [r] = await Promise.all([p.waitForResponse('**/api'), p.getByText('Load').click()]);
  assert.deepEqual(await r.json(), { v: 'from api' });
  await p.getByText('from api').waitFor();
  await p.waitForLoadState('networkidle');
});

check('console', async (p) => {
  const m = [],
    e = [];
  p.on('console', (x) => m.push(x.text()));
  p.on('pageerror', (x) => e.push(x.message));
  await p.goto(B);
  await p.getByText('Log').click();
  await p.getByText('Throw').click();
  await p.waitForTimeout(100);
  assert.match(m[0], /^hi/);
  assert.equal(e[0], 'boom');
});

check('evaluate', async (p) => {
  await p.goto(B);
  assert.deepEqual(await p.evaluate(([a, b]) => ({ s: a + b, d: new Date(0), n: null, u: undefined, i: -0 }), [1, 2]), {
    s: 3,
    d: new Date(0),
    n: null,
    u: undefined,
    i: -0,
  });
  const h = await p.evaluateHandle(() => document.querySelector('h1'));
  assert.equal(await h.asElement().textContent(), 'Welcome');
  await assert.rejects(
    p.evaluate(() => {
      throw new TypeError('bad');
    }),
    /bad/,
  );
  assert.equal(
    await p.evaluate(async () => {
      await new Promise((f) => setTimeout(f, 300));
      return 7;
    }),
    7,
  );
});

check('expose', async (p) => {
  await p.exposeFunction('twice', (x) => x * 2);
  await p.addInitScript(() => {
    window.early = 5;
  });
  await p.goto(B);
  assert.equal(await p.evaluate(() => twice(21)), 42);
  assert.equal(await p.evaluate(() => early), 5);
});

check('geometry', async (p) => {
  await p.goto(B);
  const b = await p.locator('h1').boundingBox();
  assert(b.x === 20 && b.width > 900, JSON.stringify(b));
  await p.locator('#far').click();
  assert.equal(await out(p), 'far');
  assert((await p.evaluate(() => scrollY)) > 1000);
  await p.locator('#dbl').dblclick();
  assert.equal(await out(p), 'double');
});

check('screenshot', async (p) => {
  await p.goto(B);
  const a = await p.screenshot();
  assert.deepEqual(size(a), [1000, 700]);
  const f = await p.screenshot({ fullPage: true });
  assert(size(f)[1] > 3000);
  const e = await p.locator('h1').screenshot();
  assert(size(e)[1] < 60);
});

check('files', async (p) => {
  await p.goto(B);
  const file = path.join(fs.mkdtempSync(path.join(os.tmpdir(), 'netrai-')), 'up.txt');
  fs.writeFileSync(file, '12345');
  await p.locator('#file').setInputFiles(file);
  assert.equal(await out(p), 'up.txt:5');
});

check('editable', async (p) => {
  await p.goto(B);
  await p.locator('#ed').fill('new words');
  assert.equal(await p.locator('#ed').textContent(), 'new words');
});

check('cookies', async (p, c) => {
  await p.goto(B + '/two');
  assert.equal((await c.cookies())[0].value, 'v');
  await c.addCookies([{ name: 'x', value: 'y', url: B }]);
  assert.match(await p.evaluate(() => document.cookie), /x=y/);
  const s = await c.storageState();
  assert.equal(s.cookies.length, 2);
  await c.clearCookies();
  assert.equal((await c.cookies()).length, 0);
});

check('isolation', async (p, c) => {
  assert.equal((await c.cookies()).length, 0);
});

check('headers', async (p) => {
  await p.setExtraHTTPHeaders({ 'x-test': 'yes' });
  await p.goto(B + '/head');
  assert.equal(await p.locator('p').textContent(), 'yes');
});

check('setContent', async (p) => {
  await p.setContent('<h1>Mine</h1><script>document.title="set"</script>');
  assert.equal(await p.locator('h1').textContent(), 'Mine');
  assert.equal(await p.title(), 'set');
});

check('aria', async (p) => {
  await p.goto(B);
  assert.match(await p.locator('body').ariaSnapshot(), /heading "Welcome"/);
});

check('bad url', async (p) => {
  await assert.rejects(p.goto('http://127.0.0.1:1/'), /ERR_FAILED/);
});

test('a recorded run replays without the network', async () => {
  const tape = path.join(fs.mkdtempSync(path.join(os.tmpdir(), 'netrai-')), 'run.tape');
  const visit = async (server) => {
    const browser = await chromium.connectOverCDP(server.url);
    const page = await (await browser.newContext()).newPage();
    await page.goto(gone.url);
    await page.getByText('Load', { exact: true }).click();
    await page.getByText('from api').waitFor();
    const picture = await page.screenshot();
    const random = await page.evaluate(() => [Math.random(), crypto.randomUUID()]);
    await browser.close();
    await server.close();
    return { picture, random };
  };
  const gone = await site();
  const first = await visit(await netrai('--record', tape));
  gone.close();
  const second = await visit(await netrai('--replay', tape));
  const third = await visit(await netrai('--replay', tape));
  assert(second.picture.equals(first.picture));
  assert.deepEqual(second.random, third.random);
});
