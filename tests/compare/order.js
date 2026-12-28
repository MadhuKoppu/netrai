// Places one order on a practice store, start to finish, and compares what it costs:
//
//   mcp     Netrai's own MCP server, and Playwright MCP driving the Chrome on this computer
//           (steps is Netrai again, with several steps in each call)
//   script  one Playwright script, connected to Netrai and to the same Chrome
//
//   npm ci && node order.js path/to/netrai [runs]
//
// The steps are fixed, so no AI model's thinking time is counted. Runs alternate, and each one starts afresh.
import { execFileSync, spawn } from 'node:child_process';
import { once } from 'node:events';
import { createRequire } from 'node:module';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import readline from 'node:readline';
import { encode } from 'gpt-tokenizer';

const require = createRequire(import.meta.url);
const { chromium } = createRequire(require.resolve('@playwright/mcp/package.json'))('playwright-core');
const [given, runs = 9] = process.argv.slice(2), netrai = path.resolve(given);
// CHROME names another browser to compare with, and CHROME_ARGS any flags for Playwright MCP.
const chrome = process.env.CHROME, extra = (process.env.CHROME_ARGS || '').split(' ').filter(Boolean);
const store = 'https://www.saucedemo.com/', done = 'Thank you for your order!';
const scratch = fs.mkdtempSync(path.join(os.tmpdir(), 'order-')); // Playwright MCP writes its page files here

/// Memory of a program and everything it started, and of the program alone, in MB: private working set on Windows (what Task
/// Manager shows), proportional share on Linux, resident size on macOS (which counts shared pages twice).
function memory(root) {
  let rows;
  if (process.platform === 'win32') {
    const query = 'Get-CimInstance Win32_PerfRawData_PerfProc_Process | ForEach-Object { "$($_.IDProcess) $($_.CreatingProcessID) $([int64]($_.WorkingSetPrivate / 1024))" }';
    rows = execFileSync('powershell', ['-NoProfile', '-EncodedCommand', Buffer.from(query, 'utf16le').toString('base64')], { encoding: 'utf8', stdio: ['ignore', 'pipe', 'ignore'] }).split(/\r?\n/);
  } else if (process.platform === 'linux') {
    rows = fs.readdirSync('/proc').filter(p => /^\d+$/.test(p)).map(p => {
      try {
        const stat = fs.readFileSync(`/proc/${p}/stat`, 'utf8');
        return `${p} ${stat.slice(stat.lastIndexOf(')') + 2).split(' ')[1]} ${/^Pss:\s+(\d+)/m.exec(fs.readFileSync(`/proc/${p}/smaps_rollup`, 'utf8'))[1]}`;
      } catch { return ''; }
    });
  } else rows = execFileSync('ps', ['-axo', 'pid=,ppid=,rss='], { encoding: 'utf8' }).split('\n');
  const all = rows.map(r => r.trim().split(/\s+/).map(Number)).filter(r => r.length === 3), tree = new Set([root]);
  for (let size = 0; size !== tree.size;) { size = tree.size; for (const [pid, parent] of all) if (tree.has(parent) && pid) tree.add(pid); }
  const sum = keep => all.reduce((n, [pid, , kb]) => n + (keep(pid) ? kb : 0), 0) / 1024;
  return { mb: sum(pid => tree.has(pid)), server_mb: sum(pid => pid === root) };
}

/// An MCP server on stdin and stdout, and a record of everything an agent would read from it.
class Server {
  #next = 1; #waiting = new Map();
  read = []; calls = 0;
  constructor(command, args) {
    this.process = spawn(command, args, { stdio: ['pipe', 'pipe', 'ignore'], cwd: scratch });
    readline.createInterface(this.process.stdout).on('line', line => { const m = JSON.parse(line); this.#waiting.get(m.id)?.(m); });
  }
  send(method, params) {
    const id = this.#next++;
    this.process.stdin.write(JSON.stringify({ jsonrpc: '2.0', id, method, params }) + '\n');
    return new Promise(resolve => this.#waiting.set(id, resolve));
  }
  async start() {
    await this.send('initialize', { protocolVersion: '2025-06-18', capabilities: {}, clientInfo: { name: 'order', version: '1' } });
    this.process.stdin.write('{"jsonrpc":"2.0","method":"notifications/initialized"}\n');
    this.tools = (await this.send('tools/list', {})).result.tools;
  }
  async use(name, args) {
    const { result, error } = await this.send('tools/call', { name, arguments: args });
    const text = result?.content.map(c => c.text ?? '').join('\n');
    if (error || result.isError) throw new Error(`${name}: ${error?.message ?? text}`);
    this.calls++; this.read.push(text);
    return text;
  }
  stop() { return new Promise(resolve => { this.process.on('exit', resolve); this.process.stdin.end(); }); }
}

/// The number Netrai gave a control, from the newest reply that shows it.
const numbers = s => label => { for (const text of s.read.toReversed()) { const m = new RegExp(`^(?!-).*?\\[(\\d+) \\w+ "${label}`, 'm').exec(text); if (m) return +m[1]; } throw new Error(`no ${label}`); };

async function withNetrai(s) {
  const ref = numbers(s);
  await s.use('open', { url: store });
  await s.use('fill', { ref: ref('Username'), value: 'standard_user' });
  await s.use('fill', { ref: ref('Password'), value: 'secret_sauce' });
  await s.use('click', { ref: ref('Login') });
  await s.use('click', { ref: ref('Add to cart') });
  await s.use('click', { ref: ref('Cart, 1') });
  await s.use('click', { ref: ref('Checkout') });
  await s.use('fill', { ref: ref('First Name'), value: 'Asha' });
  await s.use('fill', { ref: ref('Last Name'), value: 'Rao' });
  await s.use('fill', { ref: ref('Zip'), value: '560001' });
  await s.use('click', { ref: ref('Continue') });
  return s.use('click', { ref: ref('Finish') });
}

/// The same order, but each new page is read once and then handled in one call.
async function withSteps(s) {
  const ref = numbers(s), take = (...steps) => s.use('do', { steps });
  await s.use('open', { url: store });
  await take('fill Username = standard_user', 'fill Password = secret_sauce', 'click Login');
  await take(`click ${ref('Add to cart')}`, `click ${ref('Cart, empty')}`, 'click Checkout');
  await take('fill First Name = Asha', 'fill Last Name = Rao', 'fill Zip = 560001', 'click Continue');
  return take('click Finish');
}

/// Playwright MCP names a new page and leaves its content in a file, so an agent asks for it with
/// browser_snapshot. Forms are filled in one call, which is the shortest way.
async function withPlaywright(s) {
  let page = '';
  const look = async () => { page = await s.use('browser_snapshot', {}); };
  const ref = (role, name) => { const m = new RegExp(`${role} "${name}[^\\n]*?\\[ref=(\\w+)\\]`).exec(page); if (!m) throw new Error(`no ${name}`); return m[1]; };
  const click = async name => { page = await s.use('browser_click', { element: name, target: ref('button', name) }); };
  const fill = fields => s.use('browser_fill_form', { fields: Object.entries(fields).map(([name, value]) => ({ name, value, element: name, target: ref('textbox', name), type: 'textbox' })) });
  await s.use('browser_navigate', { url: store }); await look();
  await fill({ Username: 'standard_user', Password: 'secret_sauce' });
  await click('Login'); await look();
  await click('Add to cart');
  await click('Cart, 1'); await look();
  await click('Checkout'); await look();
  await fill({ 'First Name': 'Asha', 'Last Name': 'Rao', Zip: '560001' });
  await click('Continue'); await look();
  await click('Finish'); await look();
  return page;
}

async function mcp(which) {
  const s = which !== 'chrome' ? new Server(netrai, ['mcp']) : new Server(process.execPath, [path.join(path.dirname(require.resolve('@playwright/mcp/package.json')), 'cli.js'),
    '--headless', '--isolated', ...(chrome ? ['--executable-path', chrome] : ['--browser', 'chrome']), ...extra]);
  const from = performance.now();
  await s.start();
  const last = await { netrai: withNetrai, steps: withSteps, chrome: withPlaywright }[which](s);
  const seconds = (performance.now() - from) / 1000;
  if (!last.includes(done)) throw new Error('the order was not confirmed');
  const used = memory(s.process.pid);
  await s.stop();
  return { seconds, ...used, calls: s.calls, tools: s.tools.length, tool_tokens: encode(JSON.stringify(s.tools)).length, reply_tokens: encode(s.read.join('\n')).length };
}

async function script(which) {
  const from = performance.now();
  let browser, server;
  if (which === 'netrai') {
    server = spawn(netrai, ['serve', '--port', '0'], { stdio: ['ignore', 'pipe', 'inherit'] });
    const [ready] = await once(server.stdout, 'data');
    browser = await chromium.connectOverCDP(String(ready).match(/http:\S+/)[0]);
  } else browser = await chromium.launch(chrome ? { executablePath: chrome } : { channel: 'chrome' });
  const version = browser.version(), page = await browser.newPage();
  await page.goto(store);
  await page.getByPlaceholder('Username').fill('standard_user');
  await page.getByPlaceholder('Password').fill('secret_sauce');
  await page.locator('#login-button').click();
  await page.locator('[data-test=add-to-cart-sauce-labs-backpack]').click();
  await page.locator('.shopping_cart_link').click();
  await page.locator('#checkout').click();
  await page.locator('#first-name').fill('Asha');
  await page.locator('#last-name').fill('Rao');
  await page.locator('#postal-code').fill('560001');
  await page.locator('#continue').click();
  await page.locator('#finish').click();
  if (await page.locator('h2').innerText() !== done) throw new Error('the order was not confirmed');
  const seconds = (performance.now() - from) / 1000;
  await browser.close(); server?.kill();
  return { seconds, version };
}

const middle = values => values.toSorted((a, b) => a - b)[Math.floor(values.length / 2)];
const result = { date: new Date().toISOString().slice(0, 10), runs: +runs, computer: `${os.cpus()[0].model.trim()}, ${Math.round(os.totalmem() / 2 ** 30)} GB, ${os.version()}`, node: process.version, netrai: execFileSync(netrai, ['--version'], { encoding: 'utf8' }).trim(), playwright_mcp: require('@playwright/mcp/package.json').version };
for (const [name, order] of Object.entries({ mcp, script })) {
  const all = order === mcp ? { netrai: [], steps: [], chrome: [] } : { netrai: [], chrome: [] }, turns = Object.keys(all);
  for (let i = 0; i < runs; i++) for (const which of i % 2 ? turns.toReversed() : turns) all[which].push(await order(which));
  result[name] = Object.fromEntries(Object.entries(all).map(([which, rows]) => [which, {
    ...Object.fromEntries(Object.entries(rows[0]).map(([k, v]) => [k, typeof v === 'number' ? +middle(rows.map(r => r[k])).toFixed(2) : v])),
    all_seconds: rows.map(r => +r.seconds.toFixed(2)) }]));
}
fs.rmSync(scratch, { recursive: true, force: true, maxRetries: 5 });
console.log(JSON.stringify(result, null, 2));
process.exit();
