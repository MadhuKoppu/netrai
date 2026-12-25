# What has been tried

Checked on 25 December 2026 with version 0.1.0 on Linux x64. This is a small sample, not a benchmark. Analytics and advertising hosts were blocked by the test machine's network, which may flatter the timings.

## Public pages

| Page | Outcome | Live | From tape | Notes |
| --- | --- | --- | --- | --- |
| example.com | ok | 0.4 s | 15 ms | |
| news.ycombinator.com | ok | 0.9 s | 22 ms | |
| Wikipedia, "Web browser" | ok | 1.3 s | 0.3 s | |
| Wikipedia, missing article | not_found | 1.0 s | 0.2 s | Correctly not reported as content |
| quotes.toscrape.com/js | ok | 1.2 s | 35 ms | Content is built by script |
| quotes.toscrape.com/js-delayed | **ok, content missed** | 1.1 s | 35 ms | The page waits 10 seconds and the default is to play out 3. The JSON output reports `next_timer_ms: 9671`, and `--settle 12` reads it all |
| react.dev/learn | ok | 2.9 s | 1.9 s | Slowest page here. Most of it is script time |
| vuejs.org guide | ok | 1.2 s | 0.1 s | |
| MDN, HTML | ok | 1.8 s | 0.2 s | |
| TodoMVC, React | ok | | | Added two items and ticked one through the MCP server |

Every tape was replayed twice. Both replays gave the same text as each other and as the live load.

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

## Speed and memory next to Chrome

Four small framework apps on a local server, five runs each, starting a new process every time.

| | Median time | Median peak memory |
| --- | --- | --- |
| Netrai | 0.05 s | 10 MB |
| Chrome 159, headless, new profile | 0.5 s | 305 MB |

This is Netrai's best case. Chrome pays its start-up cost on every run here, would share it across pages in real use, and does far more, including drawing the page. Two hundred loads of the same apps through `netrai batch --parallel 8` took 2.3 seconds in one process with a peak of 51 MB.

## Known gaps

- `Intl` is a stand-in: dates and numbers come out in American English and UTC.
- Heavy applications such as mail, maps and office suites have not been tried and should be expected to fail.
- Windows and macOS builds are set up in CI but had not run when this was written.
