<p align="center"><a href="https://madhukoppu.github.io/netrai/"><img src="docs/card.png" alt="Netrai, the browser for AI agents, about to add a backpack to the cart in a shop" width="860"></a></p>

<p align="center">
  <a href="https://github.com/MadhuKoppu/netrai/actions/workflows/ci.yml"><img src="https://github.com/MadhuKoppu/netrai/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="https://www.npmjs.com/package/netrai"><img src="https://img.shields.io/npm/v/netrai?color=f5b83d" alt="npm"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/licence-Apache--2.0-f5b83d" alt="Apache-2.0"></a>
</p>

**Netrai opens real websites, tells your agent what is on the page, and lets it click, type and sign in.** It is one small open source program, with no Chrome inside.

[Watch an agent place an order](https://madhukoppu.github.io/netrai/), or read a page now if you have Node.js 18.17 or newer:

```sh
npx netrai fetch https://news.ycombinator.com
```

## What your agent gets

<p align="center"><img src="assets/labels.png" alt="The demo shop drawn by Netrai, with each control numbered" width="760"></p>

- **A number on every control.** The agent reads clean text and answers with a number, such as `click 6`. It never digs through HTML. `netrai shot URL --labels` draws the same numbers on a picture of the page, like the one above.
- **Several steps in one go.** `netrai do URL "fill Email = ann@example.com" "click Sign in"` goes by the labels a person sees. If two controls fit a name it asks which one, and it stops at the first step that fails. The order below takes 5 calls this way instead of 12.
- **PDFs as pages.** Text in reading order, tables as tables, page numbers to cite, and the same check for words no person can see.
- **Only the part it needs.** `--find "refund days"` shows the lines with those words and the heading above them, and `--as tables` gives rows as JSON.
- **An answer after every action.** Only the lines that changed, or `nothing on the page changed`.
- **A clear word when it did not get the page.** `ok`, `login_wall`, `bot_check`, `rate_limited`, `not_found`, `http_error`, `empty` or `timeout`. An error page is never passed off as content.
- **A check before it quotes.** Netrai can tell the agent whether some words are on the page and whether a person can see them. [More about that below](#check-a-quote-before-repeating-it).
- **A warning about text aimed at the model**, such as invisible instructions.
- **Your own scripts.** Run `netrai serve` and connect the [Playwright or Puppeteer](#use-it-with-playwright-or-puppeteer) scripts you already have. Record a run once, then replay it offline with the same responses and random numbers.
- **The facts a page states for machines**: products, prices, articles, events, recipes (`--as data`).
- **No waiting for timers.** When a page is only waiting on a timer, Netrai moves the page's clock forward. The demo shop holds its price back for 1.5 seconds, and is read in 22 ms anyway.
- **No accidental yes.** An "Are you sure?" box gets Cancel unless the agent says otherwise.
- **Public addresses only.** Pages cannot reach localhost or your private network unless you pass `--allow-private`.

## The same order, next to Chrome

One backpack order on a practice shop, placed through MCP the way an AI assistant works. Middle of nine runs each on a Windows laptop, with version 0.3.0:

| | Netrai | Chrome with Playwright MCP |
| --- | --- | --- |
| Memory | 15 MB | 254 MB |
| Text the agent has to read | 2,976 tokens | 9,514 tokens |
| Time | 2.3 s | 10.7 s |

Playwright MCP waits at least half a second after each click unless told otherwise, and that is a large part of its time. With one plain Playwright script on both, the order took 2.3 s in Netrai and 2.9 s in Chrome, and on a faster computer Chrome was quicker. [How this was measured](RESULTS.md#one-order-next-to-chrome).

## Install

**With Node.js** 18.17 or newer there is nothing to install. Put `npx` in front of any `netrai` command below. The first run downloads the program for your system, about 38 MB, from this project's releases.

**Download** one file from [Releases](https://github.com/MadhuKoppu/netrai/releases/latest). On Linux or a Mac:

```sh
curl -fL -o netrai https://github.com/MadhuKoppu/netrai/releases/latest/download/netrai-linux-x64   # or linux-arm64, macos-arm64, macos-x64
chmod +x netrai && ./netrai --version
```

On Windows, take `netrai-windows-x64.exe`. It is not signed with a paid certificate, so Windows may ask before it runs the first time. You can [check that GitHub built it from this code](SECURITY.md#check-a-download).

**Or build it** with a current stable Rust and a C compiler:

```sh
cargo install --locked --git https://github.com/MadhuKoppu/netrai
```

On a bare Linux server or container, install `fontconfig` and a font, for example `apt install fontconfig fonts-dejavu-core`. Without them Netrai cannot draw: there are no pictures, and `prove` judges by the page's styles alone and says `"drawn": false`.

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
{ "mcpServers": { "netrai": { "command": "npx", "args": ["-y", "netrai", "mcp"] } } }
```

If you downloaded the program, use `"command": "netrai", "args": ["mcp"]`. On Windows, some clients only start `npx` as `"command": "cmd", "args": ["/c", "npx", "-y", "netrai", "mcp"]`.

The agent gets `open`, `snapshot`, `read`, `prove`, `screenshot`, `click`, `fill`, `press`, `do`, `wait`, `back`, `eval`, `network` and `close`. A session looks like this:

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
netrai fetch URL --as snapshot        # numbered controls; also text, links, tables, data, html
netrai fetch URL --find "some words"  # only the parts with these words; works well on long PDFs
netrai do URL "fill Name = Ann" "click Send"   # steps by label; `netrai do --help` lists them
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

## Check a quote before repeating it

Agents misread the web, and then they sound sure about it. A 38 becomes a 48. A "not" goes missing. A sentence that no person can see tells the model what to say. `netrai prove` answers one question: *is that really on the page?*

<p align="center"><img src="assets/demo.svg" alt="Four quotes checked against a shop page: altered, hidden, absent and visible" width="760"></p>

<p align="center"><sub>Real verdicts for <a href="examples/shop.html">examples/shop.html</a>, shortened to fit. The command takes a URL and prints JSON.</sub></p>

| Verdict | What it means |
| --- | --- |
| `visible` | Word for word in text a person can see |
| `hidden` | On the page, but no person can see it: white on white, covered up, shrunk, faded or moved off screen |
| `altered` | Something close is there. You get the page's own words and what differs |
| `absent` | Not on the page |

**It looks, it does not guess.** Netrai draws the page twice, once with the quoted words and once without them. If the two pictures are the same, nobody can see those words, whatever trick hid them.

**It also says when a true quote misleads.** `visible` can come with a `caution`: the price is crossed out, the sentence starts with "Returns are not", the words come from two separate boxes, or the text is cut off on screen.

[Eighty-eight pages built to fool it](tests/traps.txt) run as a test on every change. Know a trick that gets past? [Send it](https://github.com/MadhuKoppu/netrai/issues/new/choose).

Every check carries a receipt: URL, HTTP status, time and the SHA-256 of the document. Record a visit to a **tape** and the proof still works offline, after the page has changed or gone.

## Limits

Netrai has its own DOM and CSS selector engine on top of the QuickJS JavaScript engine, and uses [Blitz](https://github.com/DioxusLabs/blitz) to lay out and draw pages. Know this before relying on it:

- `prove` judges the page as Netrai draws it in a window 1280 pixels wide. It scrolls, and opens scrolling boxes and `<details>`, but does not click tabs or menus open. Lettering inside pictures is not read.
- `caution` spots common ways a quote misleads, mostly in English. No caution does not mean a quote is fair.
- The warning about hidden instructions goes by the page's styles and does not draw, so it misses some of the tricks that `prove` catches.
- A receipt records what this copy of Netrai received. It is not signed, so it helps you check your own agent and does not settle a dispute with someone else.
- Pictures are close to Chrome's, not identical. Video, canvas and WebGL are not drawn, and pictures are PNG only.
- In a PDF, `prove` goes by the place and colour of each letter and what is painted over it, and says `"drawn": false`. Scanned pages without a text layer are reported, not read. Tables are worked out from the spacing, so check a figure's column when it matters. There are no pictures of PDFs, and passwords are not supported.
- No WebSockets. An embedded frame cannot exchange messages with the page around it, which many payment forms need.
- With Playwright and Puppeteer: requests cannot be intercepted, so `page.route()` sees nothing. Frames inside a page are not reported, and time zone, locale and user agent settings have no effect.
- No disguise. Netrai names itself in its user agent and reports a bot check instead of evading it, so some large shops and media sites will turn it away.
- Session files hold your sign-ins, and tapes hold full responses. Both are readable only by you on macOS and Linux. Keep them as safe as a password.
- JavaScript-heavy sites can still break. [RESULTS.md](RESULTS.md) lists what has been tried, failures included.

If you need Chrome's exact pixels, use Chrome. Other headless browsers with a DevTools endpoint are [Lightpanda](https://github.com/lightpanda-io/browser) and [Obscura](https://github.com/h4ckf0r0day/obscura). Netrai shares no code with either.

## Contributing

A page that Netrai gets wrong makes the best issue. Attach a tape (`--record page.tape`) if the page is public, and the bug can be replayed exactly. [CONTRIBUTING.md](CONTRIBUTING.md) has the commands, [LEARNINGS.md](LEARNINGS.md) explains how the pieces work and why, and [SECURITY.md](SECURITY.md) says how to report a hole privately.

MCP Registry name: `mcp-name: io.github.MadhuKoppu/netrai`

## Licence

[Apache-2.0](LICENSE)
