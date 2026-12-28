const $ = q => document.querySelector(q), $$ = q => [...document.querySelectorAll(q)];

// The demo.
{
  const calm = matchMedia('(prefers-reduced-motion: reduce)').matches, card = location.hash === '#card', narrow = matchMedia('(max-width: 860px)');
  const win = browserWindow(), task = el('p', 'task'), list = el('div', 'list'), lines = el('div', 'lines', list), log = el('div', 'log', task, lines);
  const pick = el('div', 'pick'), play = el('button'), seek = Object.assign(el('input'), { type: 'range', min: 0, step: .01 }), clock = el('output');
  seek.setAttribute('aria-label', 'Position in the session'); pick.setAttribute('role', 'group'); pick.setAttribute('aria-label', 'Choose a session');
  $('#demo').append(pick, el('div', 'stage', win.root, log), el('div', 'ctl', play, seek, clock));
  let now, rows, answer, shown, t = 0, last = 0, on = !calm && !card, seen = true;

  const draw = () => {
    const f = frame(now, t, calm ? 1 : card ? 1.7 : narrow.matches ? 2.1 : 1.5), key = f.i + '' + f.replied + f.finished;
    win.draw(now, f); seek.value = t;
    if (key === shown) return; shown = key;
    rows.forEach((r, k) => { r.hidden = k > f.i; r.classList.toggle('now', k === f.i); r.classList.toggle('waiting', k === f.i && !f.replied); });
    answer.hidden = !f.finished; clock.textContent = `${(f.ms / 1000).toFixed(2)} s in the browser`;
    list.style.transform = `translateY(${Math.min(0, lines.clientHeight - list.scrollHeight)}px)`;
  };
  const choose = k => {
    now = TASKS[k]; t = 0; shown = ''; seek.max = seconds(now);
    [...pick.children].forEach((b, i) => b.setAttribute('aria-pressed', i === k));
    task.replaceChildren(el('b', '', 'Task '), now.task);
    rows = now.steps.map(s => el('div', 'step', el('div', 'say', s.say, el('i', '', s.ms.toLocaleString('en') + ' ms')), reply(s.got)));
    answer = el('div', 'answer', now.answer); list.replaceChildren(...rows, answer);
    now.steps.forEach((_, i) => { new Image().src = picture(now, i); });
    draw();
  };
  const label = () => { play.textContent = on ? 'Pause' : 'Play'; };
  TASKS.forEach((x, k) => { const b = el('button', '', x.name); b.onclick = () => { choose(k); on = !calm || on; label(); }; pick.append(b); });
  play.onclick = () => { on = !on; if (on && t >= seconds(now) - .1) t = 0; label(); };
  seek.oninput = () => { on = false; label(); t = +seek.value; draw(); };
  new IntersectionObserver(([e]) => { seen = e.isIntersecting; }).observe($('#demo'));
  addEventListener('resize', () => { shown = ''; draw(); });
  label(); choose(0); t = .8; draw(); // The first page is there from the start.
  if (calm) { t = seconds(now); draw(); }
  if (card) { document.documentElement.className = 'card'; $('.top p').textContent = 'One small open source program, with no Chrome inside.'; t = 6.47; draw(); }
  requestAnimationFrame(function tick(time) {
    if (on && seen) { t += Math.min(.1, (time - last) / 1000); if (t > seconds(now)) choose((TASKS.indexOf(now) + 1) % TASKS.length); else draw(); }
    last = time; requestAnimationFrame(tick);
  });
}

// The comparison with Chrome.
$('#cmp').append(...[
  ['17 times less memory', 14.59, 253.57, v => `${Math.round(v)} MB`, 'What each one held when the order was finished. Playwright MCP itself is 70 MB of the 254.'],
  ['Less than a third of the text to read', 2976, 9514, v => `${v.toLocaleString('en')} tokens`, 'The list of tools and every reply, which is what your agent pays to read.'],
  ['2.3 seconds instead of 10.7', 2.26, 10.69, v => `${v.toFixed(1)} s`, 'Playwright MCP waits at least half a second after each click unless you change that. With one plain Playwright script on both, Netrai took 2.3 seconds and Chrome 2.9. On a faster computer Chrome can win that one.'],
].map(([title, us, them, unit, note]) => {
  const bar = (name, v, cls) => { const i = el('i'); i.style.setProperty('--v', v / them * 100 + '%'); return el('div', `bar ${cls}`, el('span', '', name), el('b', '', unit(v)), i); };
  return el('div', '', el('h3', '', title), bar('Netrai', us, 'us'), bar('Chrome + Playwright MCP', them, ''), el('p', 'small', note));
}));

// The shop picture shows what the text beside it is about.
{
  const parts = $$('.look article');
  const follow = () => { const middle = innerHeight * .45, on = parts.findIndex(p => p.getBoundingClientRect().bottom > middle); $('#shop').dataset.on = matchMedia('(max-width: 860px)').matches ? 1 : (on < 0 ? parts.length : on + 1); };
  addEventListener('scroll', follow, { passive: true }); addEventListener('resize', follow); follow();
}

// Setup.
{
  const code = {
    mcp: ['{\n  "mcpServers": {\n    "netrai": { "command": "npx", "args": ["-y", "netrai", "mcp"] }\n  }\n}', 'Paste this into your assistant\'s MCP settings. It gets tools to open pages and PDFs, read, click, type, take several steps at once, take pictures and check quotes. On Windows, some assistants need "cmd" as the command and "/c", "npx" at the start of args.'],
    pw: ["// In one terminal: npx netrai serve\nimport { chromium } from 'playwright-core';\n\nconst browser = await chromium.connectOverCDP('http://127.0.0.1:9222');\nconst page = await browser.newPage();\nawait page.goto('https://news.ycombinator.com');", 'Change the line that starts Chrome and keep the rest of your script. Puppeteer connects the same way.'],
    sh: ['# Read a page as clean text\nnpx netrai fetch https://news.ycombinator.com\n\n# Fill in, click and sign in, all in one go\nnpx netrai do https://www.saucedemo.com "fill Username = standard_user" "fill Password = secret_sauce" "click Login"\n\n# Take a picture with every control numbered\nnpx netrai shot https://news.ycombinator.com --labels -o page.png\n\n# Check a quote\nnpx netrai prove https://news.ycombinator.com "Hacker News"', 'The npx command needs Node 18.17 or newer. You can also download one file and run it without Node.'],
  };
  const tabs = $$('.tabs button'), show = tab => {
    tabs.forEach(b => { b.setAttribute('aria-selected', b === tab); b.tabIndex = b === tab ? 0 : -1; });
    [$('#code').textContent, $('#how').textContent] = code[tab.id.slice(2)]; $('#code').setAttribute('aria-labelledby', tab.id);
  };
  tabs.forEach((b, i) => { b.onclick = () => show(b); b.onkeydown = e => { const to = { ArrowRight: 1, ArrowLeft: -1 }[e.key]; if (to) { const n = tabs.at((i + to) % tabs.length); n.focus(); show(n); } }; });
  show(tabs[0]);
}

for (const b of $$('[data-copy]')) b.onclick = async () => {
  const word = b.querySelector('span'), what = b.dataset.copy;
  try { await navigator.clipboard.writeText(what[0] === '#' ? $(what).textContent : what); word.textContent = 'Copied'; } catch { word.textContent = 'Select the text to copy it'; }
  setTimeout(() => { word.textContent = 'Copy'; }, 1600);
};
