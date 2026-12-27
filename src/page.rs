//! A browsing session: navigation, actions, and what became of each page.

use crate::extract::{self, Control, Mode, Refs};
use crate::layout::{Rect, View};
use crate::js::{Exchange, Limits, Nav, Storage, World};
use crate::net::{Initiator, Net, Request, Response};
use crate::proof::{self, Proof, Verdict};
use crate::style::Visibility;
use crate::selector::Selector;
use crate::dom::{DOC, Id};
use sha2::{Digest, Sha256};
use similar::{ChangeTag, TextDiff};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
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

/// How a document came to be, for whoever is watching the tab.
pub struct Loaded<'a> {
    pub method: &'a str,
    /// None for a blank page.
    pub response: Option<&'a Response>,
}

/// Told of each new document before its scripts run.
pub type Hook = Rc<dyn Fn(&World, &Loaded)>;

/// Numbers set aside for the controls of each frame.
const FRAME_STEP: usize = 100_000;
const MAX_CLIENT_REDIRECTS: usize = 10;

pub struct Tab {
    net: Arc<Net>,
    storage: Storage,
    /// Tells this tab's session storage from other tabs'.
    id: u64,
    /// Embedded pages that have been opened, by their `<iframe>` and its source.
    frames: Vec<(Id, String, Tab)>,
    framed: bool,
    pub limits: Limits,
    pub view: View,
    /// Lay pages out for their scripts as they load, not just for pictures.
    pub geometry: bool,
    pub hook: Option<Hook>,
    world: Option<World>,
    refs: Refs,
    last: String,
    status: u16,
    settled: bool,
    receipt: Option<Receipt>,
    /// For a PDF, how reading it went.
    pdf: Option<Notes>,
    /// How many documents this tab has loaded.
    loads: usize,
}

#[derive(Debug, Default)]
struct Notes {
    warnings: Vec<String>,
    scans: Vec<usize>,
    guessed: Vec<usize>,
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
    pub fn new(net: Arc<Net>, storage: Storage, limits: Limits) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        Tab { net, storage, id, frames: vec![], framed: false, limits, view: View::default(), geometry: false, hook: None, world: None, refs: Refs::default(), last: String::new(), status: 0, settled: true, receipt: None, pdf: None, loads: 0 }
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
            let who = Initiator { page: from.clone(), navigation: !self.framed, omit_cookies: false };
            let method = nav.request.method.clone();
            let r = self.net.navigate(nav.request, &who, self.limits.timeout)?;
            let (html, notes) = document(&r, self.limits.timeout)?;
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
            self.reset();
            self.loads += 1;
            self.pdf = notes;
            // Drop the old page first, so two never hold memory at once.
            self.world = None;
            let w = World::new(&html, url.clone(), from.take().unwrap_or_default(), self.net.clone(), self.storage.clone(), self.id, entries, index, now, self.view, self.geometry)?;
            if let Some(hook) = &self.hook {
                hook(&w, &Loaded { method: &method, response: Some(&r) });
            }
            w.boot(&self.limits, start);
            self.settled = calm(&w, &self.limits, start);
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

    /// An empty page to start from.
    pub fn blank(&mut self) -> Result<(), String> {
        self.reset();
        let url = Url::parse("about:blank").map_err(|e| e.to_string())?;
        let w = World::new("<!DOCTYPE html><html><head></head><body></body></html>", url.clone(), String::new(), self.net.clone(), self.storage.clone(), self.id, vec![url.to_string()], 0, self.net.epoch_ms as f64, self.view, self.geometry)?;
        if let Some(hook) = &self.hook {
            hook(&w, &Loaded { method: "GET", response: None });
        }
        w.boot(&self.limits, Instant::now());
        self.settled = true;
        self.status = 200;
        self.world = Some(w);
        Ok(())
    }

    /// Go to an address as if typed in. One that only names a place on this page stays on it.
    pub fn navigate(&mut self, url: &str) -> Result<(), String> {
        if url == "about:blank" {
            return self.blank();
        }
        let to = Url::parse(url).map_err(|e| format!("bad URL {url}: {e}"))?;
        let part = |u: &Url| u.as_str().split('#').next().unwrap_or("").to_string();
        if to.fragment().is_some() && self.world.as_ref().is_some_and(|w| part(&w.host.borrow().url) == part(&to)) {
            self.eval(&format!("location.href = {}", serde_json::json!(url)))?;
            return Ok(());
        }
        self.go(Nav { request: Request::get(url), replace: false }, None)
    }

    pub fn reload(&mut self, url: &str) -> Result<(), String> {
        if url == "about:blank" {
            return self.blank();
        }
        self.go(Nav { request: Request::get(url), replace: true }, None)
    }

    /// Whether the page has asked to go somewhere else.
    pub fn leaving(&self) -> bool {
        self.world.as_ref().is_some_and(|w| {
            let h = w.host.borrow();
            h.nav.is_some() || h.traverse.is_some()
        })
    }

    /// Go where the page asked to go.
    pub fn follow(&mut self) -> Result<(), String> {
        let (nav, jump, url) = {
            let mut h = self.world()?.host.borrow_mut();
            (h.nav.take(), h.traverse.take(), h.url.to_string())
        };
        match (nav, jump) {
            (Some(nav), _) => self.go(nav, Some(url)),
            (None, Some(n)) => self.travel(n).map(|_| ()),
            _ => Ok(()),
        }
    }

    pub fn net(&self) -> &Net {
        &self.net
    }

    fn reset(&mut self) {
        self.refs = Refs::from(self.refs.base);
        self.last.clear();
        self.frames.clear();
        self.pdf = None;
    }

    /// Load the page inside an `<iframe>`; from then on it is part of this one.
    fn open_frame(&mut self, id: Id) -> Result<(), String> {
        let (source, base, inline) = {
            let h = self.world()?.host.borrow();
            let inline = h.dom.attr(id, "srcdoc").map(String::from);
            (h.dom.attr(id, "src").unwrap_or("").to_string(), h.base(), inline)
        };
        let mut t = Tab::new(self.net.clone(), self.storage.clone(), self.limits);
        t.framed = true;
        t.view = self.view;
        t.geometry = self.geometry;
        t.refs = Refs::from(self.refs.base + FRAME_STEP * (self.frames.len() + 1));
        match inline {
            Some(html) => {
                let w = World::new(&html, base.clone(), base.to_string(), self.net.clone(), self.storage.clone(), t.id, vec![base.to_string()], 0, self.net.epoch_ms as f64, t.view, t.geometry)?;
                let start = Instant::now();
                w.boot(&t.limits, start);
                t.settled = calm(&w, &t.limits, start);
                t.status = 200;
                t.world = Some(w);
            }
            None => {
                let url = base.join(&source).map_err(|e| format!("bad frame address {source}: {e}"))?;
                t.go(Nav { request: Request::get(url.as_str()), replace: false }, Some(base.to_string()))?;
            }
        }
        self.frames.push((id, source, t));
        Ok(())
    }

    /// Open every frame on the page that a person would see.
    pub fn open_frames(&mut self) -> Result<(), String> {
        self.snapshot();
        let found: Vec<Id> = {
            let h = self.world()?.host.borrow();
            h.dom.descendants(DOC).into_iter().filter(|&n| matches!(h.dom.tag(n), "iframe" | "frame") && self.refs.has(n) && !self.frames.iter().any(|f| f.0 == n)).take(8).collect()
        };
        for id in found {
            if let Err(e) = self.open_frame(id) {
                self.world()?.host.borrow_mut().note("error", &format!("frame: {e}"));
            }
        }
        Ok(())
    }

    /// Put what opened frames show where the page's own renderer will find it.
    fn embed(&mut self, mode: Mode) {
        let Some(w) = &self.world else { return };
        let mut h = w.host.borrow_mut();
        self.frames.retain(|(id, source, _)| h.dom.contains(DOC, *id) && h.dom.attr(*id, "src").unwrap_or("") == source);
        h.dom.frames.clear();
        for (id, _, t) in &mut self.frames {
            t.embed(mode);
            let Some(w) = &t.world else { continue };
            let i = w.host.borrow();
            let refs = (mode == Mode::Snapshot).then_some(&mut t.refs);
            h.dom.frames.insert(*id, extract::render(&i.dom, DOC, mode, Some(&i.base()), refs));
        }
    }

    /// The frame a control number belongs to, if not this page's own.
    fn inner(&mut self, n: usize) -> Option<&mut Tab> {
        self.frames.iter_mut().map(|f| &mut f.2).find(|t| n > t.refs.base && n < t.refs.base + FRAME_STEP)
    }

    /// Let the page react to an action, then follow wherever it went.
    /// Returns true if that loaded a new document.
    fn react(&mut self) -> Result<bool, String> {
        let w = self.world()?;
        let settled = calm(w, &self.limits, Instant::now());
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

    /// Run an action on whichever document holds control `n`, and describe the whole page's change.
    fn on(&mut self, n: usize, f: impl FnOnce(&World, Id) -> Result<(), String>) -> Result<String, String> {
        if self.inner(n).is_some() {
            if self.last.is_empty() {
                self.snapshot();
            }
            let before = self.last.clone();
            let t = self.inner(n).ok_or("the frame is gone; take a new snapshot")?;
            let own = t.on(n, f)?;
            self.react()?;
            self.snapshot();
            let changes = diff(&before, &self.last);
            return Ok(if changes.is_empty() { own } else { changes });
        }
        let id = self.target(n)?;
        self.act(|w| f(w, id))
    }

    /// How the page's confirm and prompt boxes are answered during the next action.
    pub fn accept_dialogs(&mut self, yes: bool) {
        for w in self.world.iter().chain(self.frames.iter().filter_map(|f| f.2.world.as_ref())) {
            w.host.borrow_mut().accept = yes;
        }
    }

    pub fn click(&mut self, n: usize) -> Result<String, String> {
        if self.inner(n).is_none() {
            let id = self.target(n)?;
            if self.world()?.host.borrow().dom.tag(id).ends_with("frame") {
                let before = self.last.clone();
                self.open_frame(id)?;
                self.snapshot();
                return Ok(diff(&before, &self.last));
            }
        }
        self.on(n, |w, id| w.click(id))
    }

    pub fn fill(&mut self, n: usize, value: &str) -> Result<String, String> {
        self.on(n, |w, id| w.fill(id, value))
    }

    pub fn press(&mut self, key: &str, n: Option<usize>) -> Result<String, String> {
        match n {
            Some(n) => self.on(n, |w, id| w.press(Some(id), key)),
            None => self.act(|w| w.press(None, key)),
        }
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
            // A tracker that could not be reached is not news.
            let site = h.url.host_str().unwrap_or("").to_string();
            let elsewhere = |l: &str| (l.starts_with("error: XMLHttpRequest: ") || l.starts_with("error: fetch: ")) && !l.contains(&site);
            for l in h.log.iter().skip(logged).filter(|l| !elsewhere(l) && !l.starts_with("log:") && !l.starts_with("info:") && !l.starts_with("debug:")) {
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

    /// Take several steps, given in words, and describe what they changed together.
    pub fn steps(&mut self, steps: &[String]) -> (Vec<String>, Option<String>, String) {
        self.snapshot();
        let (before, loads) = (self.last.clone(), self.loads);
        let done = crate::steps::run(self, steps);
        let after = self.snapshot();
        let changes = diff(&before, &self.last);
        let now = if self.loads != loads || changes.len() > after.len() { after } else if changes.is_empty() { "nothing on the page changed\n".into() } else { changes };
        (done.report, done.error, now)
    }

    /// The controls on the page as it is now, those of opened frames included.
    pub fn controls(&mut self) -> Vec<Control> {
        self.snapshot();
        self.shown()
    }

    fn shown(&self) -> Vec<Control> {
        let inner = self.frames.iter().flat_map(|f| f.2.shown());
        self.refs.shown.iter().cloned().chain(inner).collect()
    }

    pub fn snapshot(&mut self) -> String {
        self.embed(Mode::Snapshot);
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

    /// The snapshot cut down to the lines that have some words, under the page's title and address.
    pub fn find(&mut self, words: &str) -> String {
        let all = self.snapshot();
        let head = all.split_once("\n\n").map_or("", |x| x.0);
        format!("{head}\n\n{}", extract::find(&self.last, words))
    }

    pub fn read(&mut self, mode: Mode, main: bool) -> Result<String, String> {
        self.embed(mode);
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

    pub fn prove(&mut self, quote: &str) -> Result<Proof, String> {
        let mut p = self.find_quote(quote)?;
        let o = self.outcome();
        if o != Outcome::Ok && matches!(p.verdict, Verdict::Altered | Verdict::Absent) {
            p.caution.push(format!("the page was not read normally ({}), so not finding the quote proves little", o.name()));
        }
        Ok(p)
    }

    fn find_quote(&mut self, quote: &str) -> Result<Proof, String> {
        let own = {
            let mut h = self.world()?.host.borrow_mut();
            h.fresh();
            // Without fonts nothing would show, and everything would seem hidden.
            // A PDF was judged as it was read; what stands in for it here looks nothing like it.
            let mut l = if self.pdf.is_none() && crate::layout::check_fonts().is_ok() && h.layout().is_some() { h.lend() } else { None };
            let p = proof::check(&h.dom, l.as_mut(), quote);
            h.take_back(l);
            p
        };
        if let Some(notes) = &self.pdf {
            let mut own = own;
            let page = own.section.as_ref().and_then(|s| s.strip_prefix("Page ")?.parse().ok());
            if page.is_some_and(|n| notes.scans.contains(&n)) {
                own.caution.push("this page is a scan, and these words are a machine's reading of it: look at the page itself before relying on them".into());
            }
            if page.is_some_and(|n| notes.guessed.contains(&n)) {
                own.caution.push("the file does not name all letters on this page, so some were worked out and may be wrong".into());
            }
            return Ok(own);
        }
        if own.verdict == Verdict::Visible {
            return Ok(own);
        }
        // It may be in a frame. One that cannot be opened leaves the answer as it is.
        if !self.framed {
            let last = self.last.clone();
            let _ = self.open_frames();
            self.last = last;
        }
        let rank = |v: Verdict| [Verdict::Visible, Verdict::Hidden, Verdict::Altered, Verdict::Absent].iter().position(|&x| x == v);
        let mut best = own;
        for i in 0..self.frames.len() {
            let id = self.frames[i].0;
            let shown = !Visibility::new(&self.world()?.host.borrow().dom).strict().hidden(id);
            let mut p = self.frames[i].2.find_quote(quote)?;
            if !shown && p.verdict == Verdict::Visible {
                p.verdict = Verdict::Hidden;
            }
            if rank(p.verdict) < rank(best.verdict) {
                best = p;
            }
        }
        Ok(best)
    }

    /// A PNG of the window, the whole page or one element.
    pub fn picture(&mut self, what: &Picture) -> Result<Vec<u8>, String> {
        if self.pdf.is_some() {
            return Err("pictures of PDFs are not supported; read the text instead".into());
        }
        crate::layout::check_fonts()?;
        let element = match (&what.selector, what.control) {
            (Some(s), _) => {
                let s = Selector::parse(s)?;
                Some(s.first(&self.world()?.host.borrow().dom, DOC).ok_or("nothing on the page matches that selector")?)
            }
            (None, Some(n)) if self.inner(n).is_some() => return Err("controls inside a frame cannot be pictured on their own; take the whole page".into()),
            (None, Some(n)) => Some(self.target(n)?),
            _ => None,
        };
        let marks = if what.labels {
            self.snapshot();
            self.refs.all()
        } else {
            vec![]
        };
        let mut h = self.world()?.host.borrow_mut();
        let l = h.layout().ok_or("this page could not be laid out")?;
        let area = match element {
            Some(id) => l.rect(id).filter(|r| r.width >= 1.0 && r.height >= 1.0).ok_or("that element takes up no space on the page")?,
            None if what.full => l.whole(),
            None => l.window(),
        };
        // Whole pixels, so that edges are not blended with what is next to them.
        let (x, y) = (area.x.floor(), area.y.floor());
        let area = Rect { x, y, width: (area.x + area.width).ceil() - x, height: (area.y + area.height).ceil() - y };
        l.label(&marks);
        let png = l.png(area);
        if !marks.is_empty() {
            // The labels are not part of the page.
            h.dom.version += 1;
        }
        png
    }

    pub fn later(&self) -> Option<f64> {
        self.world.as_ref()?.later()
    }

    pub fn receipt(&self) -> Option<&Receipt> {
        self.receipt.as_ref()
    }

    pub fn warnings(&self) -> Vec<String> {
        let mut out = self.world.as_ref().map(|w| extract::warnings(&w.host.borrow().dom)).unwrap_or_default();
        out.extend(self.pdf.iter().flat_map(|p| p.warnings.clone()));
        out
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

    pub fn data(&self) -> Result<serde_json::Value, String> {
        Ok(extract::data(&self.world()?.host.borrow().dom))
    }

    pub fn tables(&self) -> Result<serde_json::Value, String> {
        Ok(serde_json::json!(extract::tables(&self.world()?.host.borrow().dom)))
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

#[derive(Debug, Default)]
pub struct Picture {
    pub full: bool,
    pub selector: Option<String>,
    /// A control's number in the snapshot.
    pub control: Option<usize>,
    /// Draw the snapshot's numbers over the controls.
    pub labels: bool,
}

const CHALLENGE: &str = "#challenge-form, #challenge-running, #cf-challenge-running, .cf-turnstile, #px-captcha, script[src*='/cdn-cgi/challenge-platform/'], iframe[src*='captcha-delivery.com'], #challenge-container, script[src*='awswaf.com']";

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

/// Wait for the page to go quiet, and longer while it says that it is still loading.
fn calm(w: &World, limits: &Limits, start: Instant) -> bool {
    let more = Limits { settle: limits.settle.max(5_000.0), ..*limits };
    let mut settled = w.settle(limits, start, &mut |_| false);
    for _ in 0..4 {
        if !settled || w.later().is_none() || !loading(&extract::render(&w.host.borrow().dom, DOC, Mode::Text, None, None)) {
            break;
        }
        settled = w.settle(&more, start, &mut |_| false);
    }
    settled
}

fn loading(text: &str) -> bool {
    text.lines().map(|l| l.trim().to_lowercase()).any(|l| {
        let bare = l.trim_end_matches(['.', '…', ' ', '!']);
        matches!(bare, "loading" | "please wait" | "processing" | "searching" | "one moment") || (l.len() < 40 && l != bare && bare.starts_with("loading"))
    })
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

fn document(r: &Response, limit: Duration) -> Result<(String, Option<Notes>), String> {
    let kind = r.header("content-type").unwrap_or("text/html").split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    match kind.as_str() {
        // Servers often do not say that a file is a PDF.
        k if k == "application/pdf" || (!k.starts_with("text/") && r.body.starts_with(b"%PDF-")) => {
            let p = crate::pdf::read(&r.body, &r.url, limit)?;
            Ok((p.html, Some(Notes { warnings: p.notes, scans: p.scans, guessed: p.guessed })))
        }
        "text/html" | "application/xhtml+xml" | "" => Ok((r.text(), None)),
        k if k.starts_with("text/") || k.ends_with("json") || k.ends_with("xml") || k.ends_with("javascript") => {
            let esc = r.text().replace('&', "&amp;").replace('<', "&lt;");
            Ok((format!("<!doctype html><body><pre>\n{esc}</pre>"), None))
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
