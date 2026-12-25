<p align="center"><img src="assets/banner.svg" alt="Netrai. Your agent read the page. Now prove it." width="860"></p>

<p align="center">
  <a href="https://github.com/MadhuKoppu/netrai/actions/workflows/ci.yml"><img src="https://github.com/MadhuKoppu/netrai/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/licence-Apache--2.0-f5b83d" alt="Apache-2.0"></a>
</p>

**Agents misread the web, and then they sound sure about it.** A 38 becomes a 48. A "not" goes missing. A sentence that no person can see tells the model what to say.

Netrai is a browser for AI agents that answers one question no other step in the chain asks: *is that really on the page?*

<p align="center"><img src="assets/demo.svg" alt="Four quotes checked against a shop page: altered, hidden, absent and visible" width="760"></p>

<p align="center"><sub>Real verdicts for <a href="examples/shop.html">examples/shop.html</a>, shortened to fit. The command takes a URL and prints JSON.</sub></p>

| Verdict | What it means |
| --- | --- |
| `visible` | Word for word in text a person can see |
| `hidden` | On the page, but hidden from people, for example by `display:none`, zero opacity or a position off screen |
| `altered` | Something close is there. You get the page's own words and what differs |
| `absent` | Not on the page |

Every check carries a receipt: URL, HTTP status, time and the SHA-256 of the document. Record a visit to a **tape** and the proof still works offline, after the page has changed or gone.

## A whole browser around it

It opens real pages, runs their JavaScript, signs in, fills forms, clicks, follows links, takes pictures and goes inside frames. There is no Chrome behind it.

- **One file, quick to start.** The demo shop reads in 28 ms using 13 MB of memory. Starting headless Chrome to read the same page took 0.5 s. [How this was measured](RESULTS.md#speed-and-memory-next-to-chrome).
- **Works with Playwright and Puppeteer.** Run `netrai serve` and connect the scripts you already have. Record a run once, then replay it offline with the same responses and random numbers.
- **Teaches itself to your assistant.** `netrai skill` prints a guide that any AI assistant can load.
- **Says when it did not get the page.** `ok`, `login_wall`, `bot_check`, `rate_limited`, `not_found`, `http_error`, `empty` or `timeout`. An error page is never passed off as content.
- **Tells the agent what its click did.** Only the lines that changed, or `nothing on the page changed`.
- **Skips the waiting.** When a page is only waiting on a timer, Netrai moves the page's clock forward. The demo shop holds its price back for 1.5 seconds, and is read in 28 ms anyway.
- **Asks before agreeing.** An "Are you sure?" box gets Cancel unless the agent says otherwise.
- **Warns about text aimed at the model**, such as invisible instructions.
- **Reads the facts a page states for machines**: products, prices, articles, events, recipes (`--as data`).
- **Keeps to public addresses.** Pages cannot reach localhost or your private network unless you pass `--allow-private`.

<p align="center"><img src="assets/labels.png" alt="The demo shop drawn by Netrai, with each control numbered" width="760"></p>

<p align="center"><sub><code>netrai shot URL --labels</code> draws the page and numbers each control with the number the agent uses to click it.</sub></p>

## Install

Download a binary from [Releases](https://github.com/MadhuKoppu/netrai/releases), or build it with a current stable Rust and a C compiler:

```sh
cargo install --git https://github.com/MadhuKoppu/netrai
```

On a bare Linux server or container, pictures and Playwright also need `fontconfig` and a font, for example `apt install fontconfig fonts-dejavu-core`. Reading and proving do not.

## Give it to your AI assistant

**As a skill.** If your assistant loads skills from a folder, copy [`skills/netrai`](skills/netrai) into it, or write the file from the program:

```sh
mkdir -p SKILLS_FOLDER/netrai && netrai skill > SKILLS_FOLDER/netrai/SKILL.md
```

**As a memory.** For any assistant with a memory, custom instructions or a rules file such as `AGENTS.md`, paste in the short note:

```sh
netrai skill --memory            # print it
netrai skill --memory >> AGENTS.md
```

Either way the assistant learns to read with Netrai, to prove a fact before stating it, to admit when a page did not load, and to ask before it buys, sends or deletes anything. The assistant has to be able to run commands or use MCP tools on the computer where Netrai is installed.

**As tools.** Netrai speaks the Model Context Protocol on stdin and stdout. Most clients take a configuration like this:

```json
{ "mcpServers": { "netrai": { "command": "netrai", "args": ["mcp"] } } }
```

The agent gets `open`, `snapshot`, `read`, `prove`, `screenshot`, `click`, `fill`, `press`, `wait`, `back`, `eval`, `network` and `close`. A session looks like this:

```text
> open https://example.com/todos
# Todos (2)
[1 textbox "New todo"]
[2 select "Owner" = "Bob"; options: Ann | Bob]
[3 button "Add"]

> fill 1 "bread"
- [1 textbox "New todo"]
+ [1 textbox "New todo" = "bread"]

> click 3
- # Todos (2)
+ # Todos (3)
+ - bread for Bob
```

## Use it with Playwright or Puppeteer

```sh
netrai serve                     # listens on http://127.0.0.1:9222
```

```js
import { chromium } from 'playwright-core';

const browser = await chromium.connectOverCDP('http://127.0.0.1:9222');
const page = await browser.newPage();
await page.goto('https://news.ycombinator.com');
await page.getByRole('link', { name: 'new', exact: true }).click();
await page.screenshot({ path: 'new.png' });
```

With Puppeteer: `puppeteer.connect({ browserURL: 'http://127.0.0.1:9222' })`.

`netrai --record run.tape serve` saves everything a script loads, and `netrai --replay run.tape serve` runs it again with no network. The [test suites for both clients](tests/clients) show what works: locators, forms, typing, hover, dialogs, pop-ups, uploads, cookies, separate contexts, waiting for responses, `exposeFunction` and screenshots.

`serve` listens on this computer only and refuses requests from web pages, but any program running as any user on the computer can connect to it.

## Use it from a script

```sh
netrai fetch URL                      # Markdown
netrai fetch URL --as snapshot        # numbered controls; also text, links, data, html
netrai fetch URL --json --network     # outcome, receipt, warnings and the page's own requests
netrai fetch URL --eval 'document.title'
netrai fetch URL --frames             # embedded pages too
netrai --session me.json fetch URL    # signed in from last time
netrai prove URL "first quote" "second quote"
netrai shot URL -o page.png           # a picture; also --full, --select CSS, --labels
netrai batch --parallel 8 < urls.txt  # one JSON line per URL
netrai job URL                        # a ready-made reader for one kind of page: job postings
```

`--robots` obeys robots.txt and `--pace 2` leaves two seconds between loads from one host. Exit codes separate "read normally" (0) from failed (1), loaded but not readable (3), out of time (4) and quote not visible (5). `netrai --help` lists the rest.

## Limits

Netrai has its own DOM and CSS selector engine on top of the QuickJS JavaScript engine, and uses [Blitz](https://github.com/DioxusLabs/blitz) to lay out and draw pages. Know this before relying on it:

- `visible` means no rule Netrai understands hides the text. Text in the same colour as its background, or covered by another element, still counts as visible.
- A receipt records what this copy of Netrai received. It is not signed, so it helps you check your own agent and does not settle a dispute with someone else.
- Pictures are close to Chrome's, not identical. Video, canvas and WebGL are not drawn, and pictures are PNG only.
- No PDFs or WebSockets. An embedded frame cannot exchange messages with the page around it, which many payment forms need.
- With Playwright and Puppeteer: requests cannot be intercepted, so `page.route()` sees nothing. Frames inside a page are not reported, and time zone, locale and user agent settings have no effect.
- No disguise. Netrai names itself in its user agent and reports a bot check instead of evading it, so some large shops and media sites will turn it away.
- Session files hold your sign-ins, and tapes hold full responses. Both are readable only by you on macOS and Linux. Keep them as safe as a password.
- JavaScript-heavy sites can still break. [RESULTS.md](RESULTS.md) lists what has been tried, failures included.

If you need Chrome's exact pixels, use Chrome. Other headless browsers with a DevTools endpoint are [Lightpanda](https://github.com/lightpanda-io/browser) and [Obscura](https://github.com/h4ckf0r0day/obscura). Netrai shares no code with either.

## Contributing

`cargo test` runs everything, offline. `npm install && npm test` in `tests/clients` drives a debug build with the real Playwright and Puppeteer. A page that reads badly makes a good issue: attach a tape (`--record page.tape`) if the page is public, and the bug can be replayed exactly. [LEARNINGS.md](LEARNINGS.md) explains how the pieces work and why.

## Licence

[Apache-2.0](LICENSE)
