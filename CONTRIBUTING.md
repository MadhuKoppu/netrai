# Contributing

The most useful thing you can send is **a page that Netrai gets wrong**: a quote it misjudges, a site that stays empty, a click that does nothing. [Open an issue](https://github.com/MadhuKoppu/netrai/issues/new/choose) with the address and the command.

## Working on the code

You need a current stable Rust and a C compiler. On Linux, also `fontconfig` and a font.

```sh
cargo test                                # everything but the client suites
cargo clippy --all-targets -- -D warnings
cd tests/clients && npm ci && npm test    # Playwright and Puppeteer
```

- `tests/traps.txt` holds pages made to fool the quote check, one per line. If you found a new trick, add a line there first and watch it fail.
- `tests/browser.rs` runs the real program against a small local server.
- [LEARNINGS.md](LEARNINGS.md) explains why things are the way they are.

Keep pull requests to one subject, and say what you ran. Contributions are accepted under the [Apache 2.0 licence](LICENSE).

Netrai does not hide from bot checks, and changes that make it do so will not be merged.
