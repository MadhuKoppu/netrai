mod cdp;
mod dom;
mod extract;
mod job;
mod js;
mod layout;
mod mcp;
mod net;
mod page;
mod passage;
mod pdf;
mod proof;
mod selector;
mod session;
mod steps;
mod style;

use clap::{Args, Parser, Subcommand, ValueEnum};
use extract::Mode;
use js::{Limits, Storage};
use session::Session;
use net::Net;
use layout::View;
use page::{Outcome, Picture, Tab};
use proof::Verdict;
use serde_json::{Value, json};
use std::io::{BufRead, Write};
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Deeply nested pages recurse deeply; memory is only committed if used.
const STACK: usize = 512 * 1024 * 1024;

#[derive(Parser)]
#[command(version, about = "The browser for AI agents. Opens real websites and lets an agent read, click, type and sign in.", after_help = "Exit codes: 0 read normally, 1 failed, 2 bad usage, 3 loaded but not readable (see the outcome),\n4 deadline passed, 5 quote not visible on the page.")]
struct Cli {
    #[command(flatten)]
    common: Common,
    #[command(subcommand)]
    command: Command,
}

#[derive(Args, Clone)]
struct Common {
    /// Seconds allowed for a page to load and settle
    #[arg(long, global = true, default_value_t = 30.0)]
    timeout: f64,
    /// Seconds of page timers to play out once the page goes quiet (skipped through, not waited for)
    #[arg(long, global = true, default_value_t = 3.0)]
    settle: f64,
    /// Save every response to a tape file, for replay and later proof
    #[arg(long, global = true, value_name = "FILE", conflicts_with = "replay")]
    record: Option<String>,
    /// Answer every request from a tape, without using the network
    #[arg(long, global = true, value_name = "FILE")]
    replay: Option<String>,
    /// Keep cookies and local storage in a file, to stay signed in between runs
    #[arg(long, global = true, value_name = "FILE", conflicts_with = "replay")]
    session: Option<String>,
    /// Permit localhost and private network addresses
    #[arg(long, global = true)]
    allow_private: bool,
    /// Skip pages that a site's robots.txt disallows
    #[arg(long, global = true)]
    robots: bool,
    /// Least seconds between page loads from the same host
    #[arg(long, global = true, default_value_t = 0.0)]
    pace: f64,
}

#[derive(Clone, Copy, ValueEnum)]
enum Format {
    Markdown,
    Text,
    Snapshot,
    Links,
    /// Each table's rows, as JSON
    Tables,
    /// What the page states for machines, such as products, articles and events
    Data,
    Html,
}

#[derive(Subcommand)]
enum Command {
    /// Load a page, run its scripts, and print it
    Fetch {
        url: String,
        #[arg(long = "as", value_enum, default_value = "markdown")]
        format: Format,
        /// Only the main content
        #[arg(long)]
        main: bool,
        /// Print a JSON object with the outcome, receipt, warnings and content
        #[arg(long)]
        json: bool,
        /// Include the requests the page made (implies --json)
        #[arg(long)]
        network: bool,
        /// Load the pages embedded in this one too
        #[arg(long)]
        frames: bool,
        /// Wait for a CSS selector to match first
        #[arg(long, value_name = "SELECTOR")]
        wait_for: Option<String>,
        /// Print only the parts of the page that have these words
        #[arg(long, value_name = "WORDS", conflicts_with_all = ["json", "network", "eval"])]
        find: Option<String>,
        /// Run JavaScript in the page and print its result instead
        #[arg(long, value_name = "CODE")]
        eval: Option<String>,
    },
    /// Open a page, take steps on it, and print where that led
    #[command(after_help = "Steps name a control by its label, or by its number in a snapshot:\n  open URL            fill NAME = VALUE   press KEY         wait TEXT\n  click NAME          confirm NAME        press KEY in NAME back\n\n`confirm` clicks and answers OK if the page asks \"Are you sure?\"; `click` answers Cancel.\nPut a password in a file or a pipe, one step per line, and pass - to read it from there:\n  netrai --session me.json do https://example.com/login - < steps.txt")]
    Do {
        url: String,
        /// Such as "fill Email = ann@example.com" or "click Sign in"; - reads them from stdin
        #[arg(required = true)]
        steps: Vec<String>,
        #[arg(long = "as", value_enum, default_value = "snapshot")]
        format: Format,
        /// Print a JSON object with the steps, outcome, receipt, warnings and content
        #[arg(long)]
        json: bool,
    },
    /// Save a picture of a page as a PNG
    Shot {
        url: String,
        /// Where to save it
        #[arg(short, long, default_value = "page.png", value_name = "FILE")]
        output: String,
        /// The whole page, not just the first screenful
        #[arg(long)]
        full: bool,
        /// Only the first element that a CSS selector matches
        #[arg(long, value_name = "SELECTOR", conflicts_with = "full")]
        select: Option<String>,
        /// Number the controls as in a snapshot, and print that snapshot
        #[arg(long)]
        labels: bool,
        /// Window size
        #[arg(long, default_value = "1280x800", value_name = "WxH", value_parser = size)]
        size: (u32, u32),
        /// Pixels per CSS pixel
        #[arg(long, default_value_t = 1.0)]
        scale: f32,
        /// Wait for a CSS selector to match first
        #[arg(long, value_name = "SELECTOR")]
        wait_for: Option<String>,
    },
    /// Check whether quotes are really on a page
    Prove {
        url: String,
        #[arg(required = true)]
        quotes: Vec<String>,
    },
    /// Read a job posting into JSON
    Job { url: String },
    /// Read many URLs from stdin, one per line, and print a JSON line for each
    Batch {
        /// Treat each as a job posting
        #[arg(long)]
        job: bool,
        #[arg(long, default_value_t = 4, value_parser = clap::value_parser!(u8).range(1..=32))]
        parallel: u8,
    },
    /// Let Playwright, Puppeteer or another DevTools client drive this browser
    Serve {
        /// Port to listen on, on this computer only; 0 picks a free one
        #[arg(long, default_value_t = 9222)]
        port: u16,
    },
    /// Print the guide that teaches an AI assistant to use this browser
    Skill {
        /// A short note for an assistant's memory or custom instructions instead of a SKILL.md
        #[arg(long)]
        memory: bool,
    },
    /// Serve the Model Context Protocol on stdin and stdout
    Mcp,
}

fn size(s: &str) -> Result<(u32, u32), String> {
    let parts = s.split_once('x').and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)));
    parts.filter(|(w, h)| (50..=8000).contains(w) && (50..=8000).contains(h)).ok_or("give a size such as 1280x800, from 50 to 8000".into())
}

fn limits(c: &Common) -> Result<Limits, String> {
    let secs = |s: f64| Duration::try_from_secs_f64(s).map_err(|_| "times must be zero or more seconds".to_string());
    Ok(Limits { timeout: secs(c.timeout)?, settle: secs(c.settle)?.as_secs_f64() * 1000.0 })
}

fn content(t: &mut Tab, f: Format, main: bool) -> Result<Value, String> {
    Ok(match f {
        Format::Markdown => t.read(Mode::Markdown, main)?.into(),
        Format::Text => t.read(Mode::Text, main)?.into(),
        Format::Html => t.html()?.into(),
        Format::Links => json!(t.links()?),
        Format::Data => t.data()?,
        Format::Tables => t.tables()?,
        Format::Snapshot => unreachable!("needs numbering"),
    })
}

fn report(t: &mut Tab, start: Instant, f: Format, main: bool, network: bool) -> Result<Value, String> {
    let content = if let Format::Snapshot = f { t.snapshot().into() } else { content(t, f, main)? };
    let mut v = json!({
        "outcome": t.outcome(), "url": t.url()?, "title": t.title()?, "receipt": t.receipt(), "warnings": t.warnings(),
        "elapsed_ms": start.elapsed().as_millis() as u64, "console": t.log(), "content": content,
    });
    if let Some(ms) = t.later() {
        // More of the page may be waiting behind this; --settle reaches it.
        v["next_timer_ms"] = json!(ms.ceil() as u64);
    }
    if network {
        v["network"] = json!(t.exchanges());
    }
    Ok(v)
}

/// The page on stdout, and anything to know about it on stderr.
fn print_page(t: &mut Tab, f: Format, main: bool) -> Result<(), String> {
    match f {
        Format::Snapshot => print!("{}", t.snapshot()),
        Format::Links => t.links()?.iter().for_each(|l| println!("{}\t{}", l.url, l.text)),
        Format::Data => show(&t.data()?),
        Format::Tables => println!("{}", t.tables()?),
        f => print!("{}", content(t, f, main)?.as_str().unwrap_or_default()),
    }
    for w in t.warnings() {
        eprintln!("netrai: warning: {w}");
    }
    let o = t.outcome();
    if o != Outcome::Ok {
        eprintln!("netrai: outcome: {} (HTTP {})", o.name(), t.status());
    }
    Ok(())
}

fn failed(url: &str, e: &str) -> Value {
    let late = e.to_lowercase().contains("timeout");
    json!({"outcome": if late { "timeout" } else { "error" }, "url": url, "error": e})
}

fn show(v: &Value) {
    println!("{}", serde_json::to_string_pretty(v).unwrap_or_default());
}

/// Last resort for scripts or servers that outlast every other limit.
fn watchdog(after: Duration, url: &str) {
    let v = failed(url, "timeout: the page did not finish in time");
    std::thread::spawn(move || {
        std::thread::sleep(after);
        let _ = writeln!(std::io::stdout(), "{v}");
        std::process::exit(4);
    });
}

fn run(cli: Cli) -> Result<u8, String> {
    let c = cli.common;
    let lim = limits(&c)?;
    let net = Arc::new(Net::new(net::Options {
        allow_private: c.allow_private,
        timeout: lim.timeout,
        pace: Duration::try_from_secs_f64(c.pace).map_err(|e| e.to_string())?,
        robots: c.robots,
        record: c.record.clone(),
        replay: c.replay.clone(),
    })?);
    let storage = Storage::default();
    let mut session = c.session.as_deref().map(|p| Session::open(p, &net, &storage)).transpose()?;
    let done = dispatch(cli.command, net.clone(), storage.clone(), &mut session, lim);
    if let Some(s) = &mut session {
        s.save(&net, &storage)?;
    }
    done
}

fn dispatch(command: Command, net: Arc<Net>, storage: Storage, session: &mut Option<Session>, lim: Limits) -> Result<u8, String> {
    let hard = lim.timeout * 2 + Duration::from_secs(5);
    let start = Instant::now();
    let read_code = |o: Outcome| if o == Outcome::Ok { 0 } else { 3 };
    match command {
        Command::Fetch { url, format, main, json, network, frames, wait_for, find, eval } => {
            watchdog(hard, &url);
            let json = json || network;
            let mut t = Tab::new(net.clone(), storage.clone(), lim);
            if let Err(e) = t.open(&url) {
                if json {
                    show(&failed(&url, &e));
                    return Ok(1);
                }
                return Err(e);
            }
            if let Some(s) = wait_for {
                let limit = t.limits.timeout;
                if !t.wait(Some(&s), None, limit)? {
                    eprintln!("netrai: nothing matched {s}");
                }
            }
            if frames {
                t.open_frames()?;
            }
            if let Some(code) = eval {
                println!("{}", t.eval(&code)?);
                return Ok(0);
            }
            let o = t.outcome();
            if json {
                show(&report(&mut t, start, format, main, network)?);
                return Ok(read_code(o));
            }
            match find {
                Some(words) => print!("{}", t.find(&words)),
                None => print_page(&mut t, format, main)?,
            }
            Ok(read_code(o))
        }
        Command::Do { url, steps, format, json } => {
            let steps = if steps == ["-"] {
                let lines = std::io::stdin().lines().collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())?;
                lines.into_iter().filter(|l| !l.trim().is_empty()).collect()
            } else {
                steps
            };
            // Any step may load a page.
            watchdog(hard * (steps.len() as u32 + 1), &url);
            let mut t = Tab::new(net.clone(), storage.clone(), lim);
            t.open(&url)?;
            let (done, error, _) = t.steps(&steps);
            let o = t.outcome();
            if json {
                let mut v = report(&mut t, start, format, false, false)?;
                v["steps"] = json!(done);
                if let Some(e) = &error {
                    v["error"] = json!(e);
                }
                show(&v);
            } else {
                done.iter().for_each(|l| eprintln!("netrai: {l}"));
                print_page(&mut t, format, false)?;
                if let Some(e) = &error {
                    eprintln!("netrai: {e}");
                }
            }
            Ok(if error.is_some() { 1 } else { read_code(o) })
        }
        Command::Shot { url, output, full, select, labels, size, scale, wait_for } => {
            watchdog(hard + Duration::from_secs(20), &url);
            let mut t = Tab::new(net.clone(), storage.clone(), lim);
            t.view = View { width: size.0, height: size.1, scale: scale.clamp(0.25, 4.0) };
            t.geometry = true;
            t.open(&url)?;
            if let Some(s) = wait_for {
                let limit = t.limits.timeout;
                if !t.wait(Some(&s), None, limit)? {
                    eprintln!("netrai: nothing matched {s}");
                }
            }
            let png = t.picture(&Picture { full, selector: select, control: None, labels })?;
            std::fs::write(&output, &png).map_err(|e| format!("cannot write {output}: {e}"))?;
            if labels {
                print!("{}", t.snapshot());
            }
            let o = t.outcome();
            if o != Outcome::Ok {
                eprintln!("netrai: outcome: {} (HTTP {})", o.name(), t.status());
            }
            Ok(read_code(o))
        }
        Command::Prove { url, quotes } => {
            watchdog(hard, &url);
            let mut t = Tab::new(net.clone(), storage.clone(), lim);
            t.open(&url)?;
            let proofs = quotes.iter().map(|q| t.prove(q)).collect::<Result<Vec<_>, _>>()?;
            show(&json!({"outcome": t.outcome(), "receipt": t.receipt(), "warnings": t.warnings(), "proofs": proofs}));
            Ok(if proofs.iter().all(|p| p.verdict == Verdict::Visible) { 0 } else { 5 })
        }
        Command::Job { url } => {
            watchdog(hard, &url);
            let mut t = Tab::new(net.clone(), storage.clone(), lim);
            if let Err(e) = t.open(&url) {
                show(&failed(&url, &e));
                return Ok(1);
            }
            let j = job::read(&t)?;
            show(&json!(j));
            Ok(if j.outcome == "ok" { 0 } else { 3 })
        }
        Command::Batch { job, parallel } => {
            let urls = Mutex::new(std::io::BufReader::new(std::io::stdin()).lines());
            let next = || urls.lock().unwrap().by_ref().map_while(Result::ok).map(|l| l.trim().to_string()).find(|l| !l.is_empty());
            let work = || {
                while let Some(url) = next() {
                    let start = Instant::now();
                    // A fresh tab each time keeps one page's storage from another's.
                    let mut t = Tab::new(net.clone(), Storage::default(), lim);
                    let r = t.open(&url).and_then(|_| if job { job::read(&t).map(|j| json!(j)) } else { report(&mut t, start, Format::Markdown, false, false) });
                    let mut v = r.unwrap_or_else(|e| failed(&url, &e));
                    v["requested"] = url.into();
                    let _ = writeln!(std::io::stdout(), "{v}");
                }
            };
            std::thread::scope(|s| {
                for _ in 0..parallel {
                    let b = std::thread::Builder::new().stack_size(STACK);
                    if let Err(e) = b.spawn_scoped(s, work) {
                        eprintln!("netrai: could not start a worker: {e}");
                    }
                }
            });
            Ok(0)
        }
        Command::Serve { port } => cdp::serve(port, net, session.take().map(|s| s.path), lim, STACK).map(|_| 0),
        Command::Skill { memory } => {
            print!("{}", if memory { include_str!("../skills/memory.md") } else { include_str!("../skills/netrai/SKILL.md") });
            Ok(0)
        }
        Command::Mcp => mcp::serve(net, storage, session, lim).map(|_| 0),
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let t = std::thread::Builder::new().stack_size(STACK).spawn(move || run(cli));
    match t.map(|t| t.join()) {
        Ok(Ok(Ok(code))) => ExitCode::from(code),
        Ok(Ok(Err(e))) => {
            eprintln!("netrai: {e}");
            ExitCode::from(1)
        }
        _ => ExitCode::from(1),
    }
}
