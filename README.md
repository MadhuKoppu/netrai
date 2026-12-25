# Netrai

**A browser for AI agents that can prove what it read.**

Agents read a web page, then tell you what it said. Sometimes they get it wrong: a changed number, a dropped "not", a sentence that was hidden from people and written for the model. Netrai runs the page like a browser, gives the agent clean text and numbered controls, and lets you check any quote against the page afterwards.

```console
$ netrai --record offer.tape fetch https://example.com/offer

# Data Engineer

## Pay

The salary is $120,000 a year, plus **four** weeks of leave.

$ netrai --replay offer.tape prove https://example.com/offer "The salary is \$150,000 a year"
```

```json
{
  "quote": "The salary is $150,000 a year",
  "verdict": "altered",
  "differences": ["$150,000 -> $120,000"],
  "section": "Pay"
}
```

The second command never touched the network. It played back the tape, so the check still works after the page has changed or gone.

A quote is one of four things:

| Verdict | Meaning |
| --- | --- |
| `visible` | Word for word in text a person can see |
| `hidden` | On the page, but hidden from people, for example by `display:none`, zero opacity or a position off screen |
| `altered` | Something close is there. You get the page's own words and what differs |
| `absent` | Not on the page |

Every check carries a receipt with the URL, HTTP status, time and SHA-256 of the document.

## What else it does

- **Says when it did not get the page.** Each load ends in a named outcome: `ok`, `login_wall`, `bot_check`, `rate_limited`, `not_found`, `http_error`, `empty` or `timeout`. An error page is never passed off as content.
- **Tells the agent what its click did.** Actions return only the lines that changed, or `nothing on the page changed`.
- **Does not wait around.** When a page is only waiting on a timer, Netrai moves the page's clock forward. A page that shows its content after a 2.5 second delay is read in milliseconds.
- **Repeats exactly.** A tape replays with the same responses, clock and random numbers, which makes agent bugs reproducible and tests work offline.
- **Warns about text aimed at the model**, such as invisible instructions.
- **Keeps to public addresses.** Pages cannot reach localhost or your private network unless you pass `--allow-private`.
- **Is one file.** No Chrome, Node or Python.

## Install

Download a binary from [Releases](https://github.com/MadhuKoppu/netrai/releases), or build it with a current stable Rust and a C compiler:

```sh
cargo install --git https://github.com/MadhuKoppu/netrai
```

## Use it from an agent

Netrai speaks the Model Context Protocol on stdin and stdout. Most clients take a configuration like this:

```json
{ "mcpServers": { "netrai": { "command": "netrai", "args": ["mcp"] } } }
```

The agent gets `open`, `snapshot`, `read`, `prove`, `click`, `fill`, `press`, `wait`, `back`, `eval`, `network`, `job` and `close`. A session looks like this:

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

## Use it from a script

```sh
netrai fetch URL                      # Markdown
netrai fetch URL --as snapshot        # numbered controls; also text, links, html
netrai fetch URL --json --network     # outcome, receipt, warnings and the page's own requests
netrai fetch URL --eval 'document.title'
netrai prove URL "first quote" "second quote"
netrai job URL                        # a job posting as fields, with the evidence for each
netrai batch --parallel 8 < urls.txt  # one JSON line per URL
```

`--robots` obeys robots.txt and `--pace 2` leaves two seconds between loads from one host. Exit codes separate "read normally" (0) from failed (1), loaded but not readable (3), out of time (4) and quote not visible (5). `netrai --help` lists the rest.

## Limits

Netrai has its own DOM and CSS selector engine on top of the QuickJS JavaScript engine. It does not draw pages. Know this before relying on it:

- `visible` means no rule Netrai understands hides the text. It reads the page's stylesheets, but does no layout, so text in the same colour as its background or covered by another element still counts as visible. Rules added by script through `insertRule` are not seen.
- A receipt records what this copy of Netrai received. It is not signed, so it helps you check your own agent and does not settle a dispute with someone else.
- No screenshots, PDFs, WebSockets or frame contents.
- No Puppeteer or Playwright support.
- No disguise. Netrai names itself in its user agent and reports a bot check instead of evading it.
- Tapes contain full responses, which can include private data. Treat them like the pages themselves.
- JavaScript-heavy sites can still break. [RESULTS.md](RESULTS.md) lists what has been tried, failures included.

If you need pixels or Playwright, use Chrome. If you need a scriptable headless browser with a DevTools endpoint, look at [Lightpanda](https://github.com/lightpanda-io/browser) or [Obscura](https://github.com/h4ckf0r0day/obscura). Netrai shares no code with either.

## Contributing

`cargo test` runs everything, offline. A page that reads badly makes a good issue: attach a tape (`--record page.tape`) if the page is public, and the bug can be replayed exactly. [LEARNINGS.md](LEARNINGS.md) explains how the pieces work and why.

## Licence

[Apache-2.0](LICENSE)
