//! A browsing session: navigation, actions, and what became of each page.

use crate::extract::{self, Mode, Refs};
use crate::js::{Exchange, Limits, Nav, Storage, World};
use crate::net::{Initiator, Net, Request, Response};
use crate::proof::{self, Proof};
use crate::selector::Selector;
use crate::dom::{DOC, Id};
use sha2::{Digest, Sha256};
use similar::{ChangeTag, TextDiff};
use std::sync::Arc;
use std::time::{Duration, Instant};
use url::Url;

/// What a visit amounted to, so callers can tell "nothing there" from "could not look".
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Ok,
    LoginWall,
    BotCheck,
    RateLimited,
    NotFound,
    HttpError,
    /// Loaded, but there was no text on it.
    Empty,
    /// Still busy when time ran out; the content may be partial.
    Timeout,
}

impl Outcome {
    pub fn name(self) -> &'static str {
        match self {
            Outcome::Ok => "ok",
            Outcome::LoginWall => "login_wall",
            Outcome::BotCheck => "bot_check",
            Outcome::RateLimited => "rate_limited",
            Outcome::NotFound => "not_found",
            Outcome::HttpError => "http_error",
            Outcome::Empty => "empty",
            Outcome::Timeout => "timeout",
        }
    }
}

const MAX_CLIENT_REDIRECTS: usize = 10;

pub struct Tab {
    net: Arc<Net>,
    storage: Storage,
    pub limits: Limits,
    world: Option<World>,
    refs: Refs,
    last: String,
    status: u16,
    settled: bool,
    receipt: Option<Receipt>,
}

/// Identifies exactly which bytes a page was read from.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Receipt {
    pub url: String,
    pub status: u16,
    /// When the visit began, in Unix milliseconds. A replay keeps the original time.
    pub visited_ms: u64,
    /// SHA-256 of the document as the server sent it.
    pub sha256: String,
}

impl Tab {
    pub fn new(net: Arc<Net>, limits: Limits) -> Self {
        Tab { net, storage: Storage::default(), limits, world: None, refs: Refs::default(), last: String::new(), status: 0, settled: true, receipt: None }
    }

    pub fn world(&self) -> Result<&World, String> {
        self.world.as_ref().ok_or_else(|| "no page is open".into())
    }

    pub fn open(&mut self, url: &str) -> Result<(), String> {
        let url = if url.contains("://") { url.to_string() } else { format!("https://{url}") };
        self.go(Nav { request: Request::get(&url), replace: false }, None)
    }

    /// Load a document, following any navigations its scripts ask for.
    fn go(&mut self, mut nav: Nav, mut from: Option<String>) -> Result<(), String> {
        let start = Instant::now();
        for _ in 0..=MAX_CLIENT_REDIRECTS {
            let (mut entries, mut index, now) = match &self.world {
                Some(w) => {
                    let h = w.host.borrow();
                    (h.entries.clone(), h.index, w.now())
                }
                None => (vec![], 0, self.net.epoch_ms as f64),
            };
            nav.request.headers.push(("accept".into(), "text/html,application/xhtml+xml,*/*;q=0.8".into()));
            let who = Initiator { page: from.clone(), navigation: true, omit_cookies: false };
            let r = self.net.navigate(nav.request, &who, self.limits.timeout)?;
            let html = document(&r)?;
            let url = Url::parse(&r.url).map_err(|e| e.to_string())?;
            if nav.replace && !entries.is_empty() {
                entries[index] = r.url.clone();
            } else {
                entries.truncate(if entries.is_empty() { 0 } else { index + 1 });
                entries.push(r.url.clone());
                index = entries.len() - 1;
            }
            self.status = r.status;
            let sha256 = Sha256::digest(&r.body).iter().map(|b| format!("{b:02x}")).collect();
            self.receipt = Some(Receipt { url: r.url.clone(), status: r.status, visited_ms: self.net.epoch_ms, sha256 });
            self.refs = Refs::default();
            self.last.clear();
            // Drop the old page first, so two never hold memory at once.
            self.world = None;
            let w = World::new(&html, url.clone(), from.take().unwrap_or_default(), self.net.clone(), self.storage.clone(), entries, index, now)?;
            w.boot(&self.limits, start);
            self.settled = w.settle(&self.limits, start, &mut |_| false);
            let asked = w.host.borrow_mut().nav.take();
            let next = asked.or_else(|| meta_refresh(&w));
            w.host.borrow_mut().traverse = None;
            self.world = Some(w);
            match next {
                Some(n) => {
                    // A script sending the page elsewhere as it loads replaces it.
                    nav = Nav { replace: true, ..n };
                    from = Some(url.to_string());
                }
                None => return Ok(()),
            }
        }
        Err("the page kept redirecting".into())
    }

    /// Let the page react to an action, then follow wherever it went.
    /// Returns true if that loaded a new document.
    fn react(&mut self) -> Result<bool, String> {
        let w = self.world()?;
        let settled = w.settle(&self.limits, Instant::now(), &mut |_| false);
        let (nav, jump, url) = {
            let mut h = w.host.borrow_mut();
            (h.nav.take(), h.traverse.take(), h.url.to_string())
        };
        self.settled = settled;
        if let Some(nav) = nav {
            self.go(nav, Some(url))?;
            return Ok(true);
        }
        match jump {
            Some(n) => self.travel(n),
            None => Ok(false),
        }
    }

    pub fn travel(&mut self, by: i32) -> Result<bool, String> {
        let w = self.world()?;
        let (to, target, same) = {
            let h = w.host.borrow();
            let to = usize::try_from(h.index as i64 + by as i64).ok().filter(|&i| i < h.entries.len());
            let to = to.ok_or("there is no page in that direction")?;
            let page = |u: &str| u.split('#').next().unwrap_or("").to_string();
            (to, h.entries[to].clone(), page(&h.entries[to]) == page(h.url.as_str()))
        };
        if same || self.pushed(to) {
            {
                let mut h = w.host.borrow_mut();
                h.index = to;
                h.url = Url::parse(&target).map_err(|e| e.to_string())?;
            }
            w.popstate();
            return self.react();
        }
        w.host.borrow_mut().index = to;
        self.go(Nav { request: Request::get(&target), replace: true }, None)?;
        Ok(true)
    }

    /// Whether entry `i` was made by this very document with history.pushState.
    fn pushed(&self, i: usize) -> bool {
        self.world.as_ref().is_some_and(|w| w.host.borrow().owned.contains(&i))
    }

    fn target(&self, n: usize) -> Result<Id, String> {
        let id = self.refs.node(n).ok_or_else(|| format!("no element is numbered {n}; take a new snapshot"))?;
        let h = self.world()?.host.borrow();
        let connected = h.dom.contains(DOC, id);
        if connected { Ok(id) } else { Err(format!("element {n} is no longer on the page; take a new snapshot")) }
    }

    pub fn click(&mut self, n: usize) -> Result<String, String> {
        let id = self.target(n)?;
        self.act(|w| w.click(id))
    }

    pub fn fill(&mut self, n: usize, value: &str) -> Result<String, String> {
        let id = self.target(n)?;
        self.act(|w| w.fill(id, value))
    }

    pub fn press(&mut self, key: &str, n: Option<usize>) -> Result<String, String> {
        let id = n.map(|n| self.target(n)).transpose()?;
        self.act(|w| w.press(id, key))
    }

    /// Perform an action and describe what it changed.
    fn act(&mut self, f: impl FnOnce(&World) -> Result<(), String>) -> Result<String, String> {
        if self.last.is_empty() {
            self.snapshot();
        }
        let before = self.last.clone();
        let (url, logged) = {
            let h = self.world()?.host.borrow();
            (h.url.to_string(), h.log.len())
        };
        f(self.world()?)?;
        let moved = self.react()?;
        let after = self.snapshot();
        if moved {
            return Ok(after);
        }
        let mut out = String::new();
        {
            let h = self.world()?.host.borrow();
            if h.url.as_str() != url {
                out += &format!("url is now {}\n", h.url);
            }
            for l in h.log.iter().skip(logged).filter(|l| !l.starts_with("log:") && !l.starts_with("info:") && !l.starts_with("debug:")) {
                out += &format!("({l})\n");
            }
        }
        let changes = diff(&before, &self.last);
        if changes.is_empty() && out.is_empty() {
            return Ok("nothing on the page changed".into());
        }
        // Past a point the diff is longer than starting over.
        Ok(out + if changes.len() > after.len() { &after } else { &changes })
    }

    pub fn snapshot(&mut self) -> String {
        let Some(w) = &self.world else { return String::new() };
        let (body, title, url) = {
            let h = w.host.borrow();
            let body = extract::render(&h.dom, DOC, Mode::Snapshot, Some(&h.url), Some(&mut self.refs));
            (body, extract::title(&h.dom), h.url.to_string())
        };
        self.last = body.clone();
        let mut head = format!("page: {title}\nurl: {url}\n");
        let outcome = self.outcome();
        if outcome != Outcome::Ok {
            head += &format!("outcome: {} (HTTP {})\n", outcome.name(), self.status);
        }
        for w in self.warnings() {
            head += &format!("warning: {w}\n");
        }
        format!("{head}\n{body}")
    }

    pub fn read(&self, mode: Mode, main: bool) -> Result<String, String> {
        let h = self.world()?.host.borrow();
        let root = if main { extract::main_content(&h.dom) } else { DOC };
        Ok(extract::render(&h.dom, root, mode, Some(&h.base()), None))
    }

    pub fn eval(&mut self, code: &str) -> Result<String, String> {
        let r = self.world()?.eval(code, &self.limits)?;
        self.react()?;
        Ok(r)
    }

    /// Wait for a selector to match or text to appear.
    pub fn wait(&mut self, selector: Option<&str>, text: Option<&str>, limit: Duration) -> Result<bool, String> {
        let sel = selector.map(Selector::parse).transpose()?;
        let limits = Limits { timeout: limit, settle: limit.as_secs_f64() * 1000.0 };
        let mut hit = false;
        self.world()?.settle(&limits, Instant::now(), &mut |w| {
            let h = w.host.borrow();
            hit = sel.as_ref().is_none_or(|s| s.first(&h.dom, DOC).is_some())
                && text.is_none_or(|t| extract::render(&h.dom, DOC, Mode::Text, None, None).contains(t));
            hit
        });
        if !hit && self.react()? {
            return self.wait(selector, text, limit);
        }
        Ok(hit)
    }

    pub fn prove(&self, quote: &str) -> Result<Proof, String> {
        Ok(proof::check(&self.world()?.host.borrow().dom, quote))
    }

    pub fn later(&self) -> Option<f64> {
        self.world.as_ref()?.later()
    }

    pub fn receipt(&self) -> Option<&Receipt> {
        self.receipt.as_ref()
    }

    pub fn warnings(&self) -> Vec<String> {
        self.world.as_ref().map(|w| extract::warnings(&w.host.borrow().dom)).unwrap_or_default()
    }

    pub fn exchanges(&self) -> Vec<Exchange> {
        self.world.as_ref().map(|w| w.host.borrow().exchanges.clone()).unwrap_or_default()
    }

    pub fn log(&self) -> Vec<String> {
        self.world.as_ref().map(|w| w.host.borrow().log.clone()).unwrap_or_default()
    }

    pub fn url(&self) -> Result<String, String> {
        Ok(self.world()?.host.borrow().url.to_string())
    }

    pub fn title(&self) -> Result<String, String> {
        Ok(extract::title(&self.world()?.host.borrow().dom))
    }

    pub fn html(&self) -> Result<String, String> {
        Ok(self.world()?.host.borrow().dom.outer_html(DOC))
    }

    pub fn links(&self) -> Result<Vec<extract::Link>, String> {
        let h = self.world()?.host.borrow();
        Ok(extract::links(&h.dom, &h.base()))
    }

    pub fn status(&self) -> u16 {
        self.status
    }

    pub fn outcome(&self) -> Outcome {
        let Some(w) = &self.world else { return Outcome::HttpError };
        let h = w.host.borrow();
        let text = extract::render(&h.dom, DOC, Mode::Text, None, None);
        let found = |s: &str| Selector::parse(s).is_ok_and(|s| s.first(&h.dom, DOC).is_some());
        let has_password = h.dom.descendants(DOC).into_iter().any(|n| {
            h.dom.tag(n) == "input" && h.dom.attr(n, "type") == Some("password") && !crate::style::is_hidden(&h.dom, n)
        });
        classify(self.status, &extract::title(&h.dom), &text, h.url.path(), has_password, found(CHALLENGE), self.settled)
    }
}

const CHALLENGE: &str = "#challenge-form, #challenge-running, #cf-challenge-running, .cf-turnstile, #px-captcha, script[src*='/cdn-cgi/challenge-platform/'], iframe[src*='captcha-delivery.com']";

fn classify(status: u16, title: &str, text: &str, path: &str, password: bool, challenge: bool, settled: bool) -> Outcome {
    let short = text.len() < 1500;
    let t = format!("{title}\n{text}").to_lowercase();
    let says = |list: &[&str]| list.iter().any(|p| t.contains(p));
    let robot = ["verify you are human", "verifying you are human", "are you a robot", "are you human", "just a moment...", "unusual traffic", "complete the security check", "enable javascript and cookies to continue", "press & hold"];
    // Many ordinary pages embed a captcha widget, so it only counts on a page with little else.
    if short && (challenge || says(&robot)) {
        return Outcome::BotCheck;
    }
    match status {
        401 | 407 => return Outcome::LoginWall,
        404 | 410 => return Outcome::NotFound,
        429 => return Outcome::RateLimited,
        s if s >= 400 => return Outcome::HttpError,
        _ => {}
    }
    let login_path = ["login", "signin", "sign-in", "sign_in", "authwall", "/sso", "/auth"].iter().any(|p| path.to_lowercase().contains(p));
    if short && ((password && says(&["log in", "login", "sign in", "password"])) || (login_path && says(&["sign in", "log in"]))) {
        return Outcome::LoginWall;
    }
    if !settled {
        return Outcome::Timeout;
    }
    if text.trim().is_empty() { Outcome::Empty } else { Outcome::Ok }
}

/// Lines added and removed, in order, without unchanged context.
fn diff(a: &str, b: &str) -> String {
    let d = TextDiff::from_lines(a, b);
    let lines = d.iter_all_changes().filter_map(|c| match c.tag() {
        ChangeTag::Delete => Some(format!("- {}", c.value())),
        ChangeTag::Insert => Some(format!("+ {}", c.value())),
        ChangeTag::Equal => None,
    });
    lines.collect()
}

fn document(r: &Response) -> Result<String, String> {
    let kind = r.header("content-type").unwrap_or("text/html").split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    match kind.as_str() {
        "text/html" | "application/xhtml+xml" | "" => Ok(r.text()),
        k if k.starts_with("text/") || k.ends_with("json") || k.ends_with("xml") || k.ends_with("javascript") => {
            let esc = r.text().replace('&', "&amp;").replace('<', "&lt;");
            Ok(format!("<!doctype html><body><pre>\n{esc}</pre>"))
        }
        k => Err(format!("{} is {k}, not a page ({} bytes)", r.url, r.body.len())),
    }
}

fn meta_refresh(w: &World) -> Option<Nav> {
    let h = w.host.borrow();
    let d = &h.dom;
    let is_refresh = |&n: &Id| d.tag(n) == "meta" && d.attr(n, "http-equiv").is_some_and(|v| v.eq_ignore_ascii_case("refresh"));
    let content = d.attr(d.descendants(DOC).iter().copied().find(is_refresh)?, "content")?;
    let (delay, rest) = content.split_once([';', ','])?;
    let i = rest.to_ascii_lowercase().find("url=")?;
    let to = rest[i + 4..].trim().trim_matches(['"', '\'']);
    let url = h.base().join(to).ok()?;
    (delay.trim().parse::<f64>().ok()? <= 5.0 && url != h.url).then(|| Nav { request: Request::get(url.as_str()), replace: true })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outcomes() {
        let long = "word ".repeat(500);
        let c = |status, text: &str, path, pw, ch, done| classify(status, "", text, path, pw, ch, done);
        assert_eq!(c(200, "hello", "/", false, false, true), Outcome::Ok);
        assert_eq!(c(200, "", "/", false, false, true), Outcome::Empty);
        assert_eq!(c(429, "", "/", false, false, true), Outcome::RateLimited);
        assert_eq!(c(403, "Verifying you are human", "/", false, false, true), Outcome::BotCheck);
        assert_eq!(c(403, "no", "/", false, false, true), Outcome::HttpError);
        assert_eq!(c(200, "Sign in to continue", "/", true, false, true), Outcome::LoginWall);
        assert_eq!(c(200, &long, "/", true, true, true), Outcome::Ok);
        assert_eq!(c(200, &long, "/", false, false, false), Outcome::Timeout);
    }
}
