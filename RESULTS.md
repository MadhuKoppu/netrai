# What has been tried

Checked on 25 December 2026 on Linux x64: the quote checks, hostile pages and speed with version 0.2.0, the rest with 0.1.0. This is a small sample, not a benchmark. Analytics and advertising hosts were blocked by the test machine's network, which may flatter the timings.

## Can the quote check be fooled?

Yes, and version 0.1.0 often was. We wrote 56 pages meant to trick it, and it got 20 right. White text on white passed as visible, crossed-out prices passed without a word, "(1,200)" matched "1,200", and part of a Chinese sentence was called absent.

Version 0.2.1 got all 56 right, and 21 more. It still called transparent text visible on some short pages, and always did when a low opacity sat on a word inside a line rather than on a whole block. Both are fixed in 0.3.0, with 11 more pages, so 88 in all are now judged correctly. They were used to build it, so this shows that known tricks are covered and says little about unknown ones. All of them are in [tests/traps.txt](tests/traps.txt).

The other mistake would be to call honest text hidden. To check that, 6 to 14 passages that Chrome was showing on each of 18 public pages (252 in all, from Wikipedia, MDN, GOV.UK, IKEA, crates.io and others) were given to `prove`:

| Answer | Passages |
| --- | --- |
| `visible` | 239, seven of them with a caution |
| `altered` | 2 |
| `absent` | 10, most from lists that had changed between the two visits |
| `hidden` | 1, a product name that this visit had only as the description of a hidden picture |

Five more pages were left out because one of the two browsers was turned away.

## Hostile pages

About 60 pages that try to crash, hang or fill up a browser: endless scripts and downloads, a small file that unpacks to 1.5 GB, 200,000 nested tags, huge pictures, frames inside themselves. None crashed Netrai or got past its limits on time. Version 0.1.0 hung on deeply nested tags until its time limit; 0.2.0 reads the first few thousand levels and says that it stopped. About 10,000 randomly damaged pages caused no crash and no hang.

A 20 MB page of plain text takes up to 2.7 GB of memory to prove or draw.

## Reading PDFs

Version 0.3.0, on 27 December 2026. The text of 15 PDFs was compared, word by word and without regard to order, with what `pdftotext` finds: ten arXiv papers from 1999 to 2024, four web pages printed by Chrome, and one page from LibreOffice.

| | Words also found by Netrai |
| --- | --- |
| Web pages printed by Chrome | 99.1% to 99.9% |
| arXiv papers | 92.8% to 99.8% |

- The LibreOffice page is short. The only differences were a line in white on white, which Netrai rightly left out, and a raised figure, which it marks with ^.
- None of their readable text was called hidden. Five labels that one paper crops out of sight were, rightly.
- A 100-page paper of 5 MB is read in about 0.2 seconds, from a local server.
- 240 randomly damaged PDFs caused no crash and no hang.
- Formulas come out as loose symbols. Old TeX files draw letters without naming them. Netrai works most of them out from their numbers, shows the rest as �, and warns about both.
- A narrow table can lose a row to the text below it.

## Reading public pages

23 pages of different kinds. "Live" includes the network. "From tape" is the same page replayed, so it shows Netrai's own work.

| Page | Outcome | Live | From tape |
| --- | --- | --- | --- |
| example.com | ok | 0.2 s | 0.02 s |
| Hacker News | ok | 0.9 s | 0.02 s |
| Wikipedia article | ok | 0.9 s | 0.6 s |
| MDN, HTML | ok | 1.8 s | 0.2 s |
| Python docs, json | ok | 0.8 s | 0.06 s |
| W3C specifications list, 384,000 characters | ok | 1.5 s | 0.6 s |
| arXiv paper | ok | 0.9 s | 0.06 s |
| GOV.UK, driving | ok | 0.7 s | 0.06 s |
| DuckDuckGo search results | ok | 0.8 s | 0.02 s |
| IKEA bookcases | ok | 3.3 s | 1.0 s |
| Books to Scrape, practice shop | ok | 1.5 s | 0.2 s |
| Open Library search | ok | 19 s | 0.4 s |
| react.dev | ok | 2.6 s | 1.6 s |
| vuejs.org | ok | 0.9 s | 0.1 s |
| svelte.dev | ok | 0.8 s | 0.09 s |
| angular.dev | ok | 0.7 s | 0.5 s |
| nextjs.org | ok | 1.5 s | 0.3 s |
| Quotes to Scrape, built by script | ok | 0.9 s | 0.04 s |
| The Internet, practice pages | ok | 0.7 s | 0.1 s |
| Sauce Demo, practice shop | login_wall, correct | 0.6 s | 0.07 s |
| npm package page | **bot_check** | 0.4 s | |
| IMDb title | **bot_check** | 0.5 s | |
| eBay search | **http_error 403** | 0.3 s | |

- npm let Netrai read the page on the first visit and turned it away on a later one.
- Open Library was slow to answer: a plain download with curl failed after almost 5 seconds.
- Every tape gave the same text on two replays, and the same text as the live load.
- quotes.toscrape.com/js-delayed is a known miss. It holds its text back for 10 seconds with nothing on the page to say so, and the default is to play out 3. The JSON output reports `next_timer_ms`, and `--settle 12` reads it all.

## Using sites

Done through the MCP server, the way an agent would:

| Task | Result |
| --- | --- |
| Sauce Demo: sign in, add two items, check out, finish the order | Worked. A second run found the cart as the first had left it, from the session file |
| The Internet: sign in, delayed loading, drop-down, key press, confirm box, add and remove, shadow DOM, nested frames | Worked |
| The Internet: rich text editor in a frame | **Failed.** The editor never appeared |
| The Internet: pop-up advert on entry | **Missed.** It was not shown |
| TodoMVC in React: add two items, tick one | Worked |
| DuckDuckGo: type a search, press Enter | Worked |
| Wikipedia: type in the search box | Suggestions appeared. The page swaps the box for a new one, so the agent has to use the new number |
| Books to Scrape: open a category | Worked |

## Job postings

Two employers' postings from each system, compared with the text the hiring system's own public API returns for the same job. Recall is the share of the API's words found, in order. Precision is the share of Netrai's words that belong.

| System | Postings | Title | Recall | Precision |
| --- | --- | --- | --- | --- |
| Greenhouse | 4 | 4 of 4 | 1.000 | 0.990 to 0.998 |
| Lever | 2 | 2 of 2 | 1.000 | 0.997 |
| Ashby | 4 | 4 of 4 | 1.000 | 1.000 |
| Workday | 1 | read | not compared | not compared |

The Lever postings came from one employer. The Workday page's scripts were blocked by the test network, so its fields came from the structured data in the page, and its company field reads "2100 NVIDIA USA", as published there.

## Frameworks

Small apps built with React 19, Vue 3, Svelte 5 and jQuery load, re-render, and respond to typing, clicking and selecting. DOMPurify passes a short check.

## Playwright and Puppeteer

The real `playwright-core` 1.66.1 and `puppeteer-core` 26.3.0, connected to `netrai serve`, pass all 38 checks in [tests/clients](tests/clients). They cover navigation, locators, forms, keyboard and mouse, dialogs, pop-ups, uploads, cookies, contexts, network events, screenshots, and replaying a recorded run. Not supported: intercepting requests, frames inside a page.

## Pictures

Wikipedia, Hacker News and example.com were drawn by Netrai and by Chrome and compared by eye. Text, layout, images and colours matched closely. Differences seen: a missing space in the Hacker News header, and no margin beside inline links. This is not a pixel comparison.

## One order, next to Chrome

The same backpack order on Sauce Demo, placed through MCP the way an AI assistant would do it: by Netrai's own MCP server, and by Playwright MCP 0.0.88 at its default settings, driving Chrome 159. Checked on 28 December 2026 with version 0.3.0 on a Windows 11 laptop (Core i5-8265U, 8 GB). Median of nine runs each. The steps are fixed, so no AI model's thinking time is counted. The script is in [tests/compare](tests/compare).

| | Netrai | Chrome with Playwright MCP |
| --- | --- | --- |
| Time, from starting the server to the confirmed order | 1.2 s | 7.5 s |
| Memory held at that point, as Task Manager counts it | 15 MB | 258 MB, 72 MB of it Playwright MCP |
| Text to read: the list of tools and every reply | 2,976 tokens | 9,514 tokens |
| Calls | 12 | 15 |

- With several steps sent together, Netrai placed the same order in 5 calls, with 2,657 tokens to read, in 1.3 s.
- Playwright MCP waits at least half a second after each click unless told otherwise. That is 3 or more of its 7.5 seconds.
- With one plain Playwright script on both browsers, the order took 1.4 s in Netrai and 2.3 s in Chrome. On a faster Linux machine Chrome was the quicker one.
- The laptop had about 1 GB of memory free, which can make programs hold less than they otherwise would.
- Times depend on how busy the computer is. In an earlier run with 0.3 GB of memory free, the order took 2.3 s and 10.7 s.
- This is one order on one site.

## Speed and memory next to Chrome

The demo shop in [examples/shop.html](examples/shop.html), from a local server, starting a new process every time. Median of fifteen runs for Netrai and five for Chrome 159 (headless, with virtual time so that it need not wait for the page's timer either).

| | Read | Picture |
| --- | --- | --- |
| Netrai | 0.02 s, 14 MB peak | 0.07 s, 32 MB peak |
| Chrome | 0.5 s | 0.6 s |

Proving a quote draws the page, and took 0.06 s and 36 MB.

An earlier build without the drawing code, on four small framework apps. Five runs each on a local server, starting a new process every time.

| | Median time | Median peak memory |
| --- | --- | --- |
| Netrai | 0.05 s | 11 MB |
| Chrome 159, headless, new profile | 0.5 s | 305 MB |

This is Netrai's best case. Chrome pays its start-up cost on every run here, would share it across pages in real use, and does far more. Two hundred loads of the same apps through `netrai batch --parallel 8` took 2.3 seconds in one process with a peak of 51 MB.

## Known gaps

- `Intl` is a stand-in: dates and numbers come out in American English and UTC.
- Heavy applications such as mail, maps and office suites have not been tried and should be expected to fail.
