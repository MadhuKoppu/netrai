//! One JavaScript world per document: native bindings, script loading, event loop.

use crate::dom::{DOC, Data, Dom, HTML_NS, Id};
use crate::extract;
use crate::layout::{Assets, Layout, Rect, View};
use crate::net::{Initiator, Net, Request, Response, USER_AGENT};
use crate::selector::Selector;
use base64::{Engine, prelude::BASE64_STANDARD as B64};
use rquickjs::context::EvalOptions;
use rquickjs::loader::{ImportAttributes, Loader, Resolver};
use rquickjs::module::Declared;
use rquickjs::promise::PromiseState;
use rquickjs::{
    ArrayBuffer, CatchResultExt, IntoJs, CaughtError, Context, Ctx, Exception, Function, Module, Object, Persistent, Promise,
    Runtime, TypedArray, Value,
};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use url::Url;

const PRELUDE: &str = include_str!("prelude.js");
const CDP: &str = include_str!("cdp.js");
/// Longest a single uninterrupted stretch of page script may run.
const SCRIPT_BUDGET: Duration = Duration::from_secs(10);
const MEMORY_LIMIT: usize = 512 * 1024 * 1024;
const MAX_LOG: usize = 500;
/// Longest to wait for images and fonts before drawing without them.
const LAYOUT_WAIT: Duration = Duration::from_secs(12);
const SCRIPT_LAYOUT: Duration = Duration::from_secs(3);

pub type Storage = Rc<RefCell<HashMap<(String, String), BTreeMap<String, String>>>>;
type Fetched = Result<Response, String>;

#[derive(Debug, Clone)]
pub struct Nav {
    pub request: Request,
    pub replace: bool,
}

/// A request made while the page ran, for `--network`.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Exchange {
    pub method: String,
    pub url: String,
    pub kind: String,
    pub status: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content_type: Option<String>,
    pub bytes: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip)]
    pub body: Vec<u8>,
    #[serde(skip)]
    pub headers: Vec<(String, String)>,
}

pub struct Host {
    pub dom: Dom,
    pub url: Url,
    pub referrer: String,
    pub net: Arc<Net>,
    pub storage: Storage,
    pub tab: u64,
    pub log: Vec<String>,
    pub nav: Option<Nav>,
    pub traverse: Option<i32>,
    /// Whether confirm() and prompt() get a yes. No is the safer default.
    pub accept: bool,
    /// Session history: URLs, and where in them this document is.
    pub entries: Vec<String>,
    pub index: usize,
    /// Entries this document created itself, so it can go back to them unaided.
    pub owned: HashSet<usize>,
    pub exchanges: Vec<Exchange>,
    now: f64,
    pending: HashMap<u32, (String, String, String)>,
    send: Sender<(u32, Fetched)>,
    prefetched: HashMap<String, JoinHandle<Fetched>>,
    imports: Vec<(String, String)>,
    pub view: View,
    pub scroll: (f64, f64),
    /// Give scripts real positions and styles. Costs a layout after each change.
    pub geometry: bool,
    /// Where the pointer rests, for `:hover`.
    pub pointer: Option<(f64, f64)>,
    /// Times that scripts have asked for random bytes.
    drawn: u64,
    pub notes: Vec<Note>,
    pub ask: Option<Ask>,
    assets: Arc<Assets>,
    laid: Option<(u64, View, Option<Layout>)>,
    /// Real time that page scripts have spent on layout.
    laying: Duration,
}

/// Something the page has to say to a DevTools client.
#[derive(Debug)]
pub enum Note {
    /// The answer to a request, as JSON, or an error object.
    Reply(u64, bool, String),
    Event(String, String),
}

/// Asks a person or client to answer an alert, confirm or prompt box: its kind,
/// text and default. None is Cancel.
pub type Ask = Rc<dyn Fn(&Shared, &str, &str, &str) -> Option<String>>;

pub type Shared = Rc<RefCell<Host>>;

impl Host {
    pub fn base(&self) -> Url {
        let href = self.dom.descendants(DOC).into_iter().find_map(|n| (self.dom.tag(n) == "base").then(|| self.dom.attr(n, "href")).flatten());
        href.and_then(|h| self.url.join(h).ok()).unwrap_or_else(|| self.url.clone())
    }

    /// The page laid out as it stands now. None if it cannot be.
    pub fn layout(&mut self) -> Option<&mut Layout> {
        let now = self.dom.version;
        if self.laid.as_ref().is_none_or(|l| (l.0, l.1) != (now, self.view)) {
            let start = Instant::now();
            self.laid = None;
            let l = Layout::new(&self.dom, &self.base(), &self.assets, self.view, self.scroll, self.pointer, LAYOUT_WAIT);
            self.laying += start.elapsed();
            self.laid = Some((now, self.view, l));
        }
        self.laid.as_mut()?.2.as_mut()
    }

    /// The current layout, to be used together with the document it shows.
    pub fn lend(&mut self) -> Option<Layout> {
        self.laid.as_mut()?.2.take()
    }

    pub fn take_back(&mut self, l: Option<Layout>) {
        if let Some(laid) = &mut self.laid {
            laid.2 = l;
        }
    }

    /// For page scripts, which may ask after every change: past a point, old answers will do.
    fn geometry(&mut self) -> Option<&mut Layout> {
        if !self.geometry {
            return None;
        }
        if self.laying > SCRIPT_LAYOUT && self.laid.as_ref().is_some_and(|l| l.2.is_some()) {
            return self.laid.as_mut()?.2.as_mut();
        }
        self.layout()
    }

    /// Forget what page scripts spent, so that an outside caller gets fresh answers.
    pub fn fresh(&mut self) {
        self.laying = Duration::ZERO;
    }

    pub fn scroll_to(&mut self, x: f64, y: f64) {
        let view = self.view;
        let Some(l) = self.layout() else { return };
        let (w, h) = l.size();
        let to = (x.clamp(0.0, w - view.width as f64), y.clamp(0.0, h - view.height as f64));
        l.scroll(to);
        self.scroll = to;
    }

    pub fn note(&mut self, level: &str, text: &str) {
        if self.log.len() < MAX_LOG {
            self.log.push(format!("{level}: {}", text.chars().take(2000).collect::<String>()));
        }
    }

    fn record(&mut self, method: &str, url: &str, kind: &str, r: &Fetched) {
        let mut e = Exchange { method: method.into(), url: url.into(), kind: kind.into(), status: 0, content_type: None, bytes: 0, error: None, body: vec![], headers: vec![] };
        match r {
            Ok(r) => {
                e.status = r.status;
                e.content_type = r.header("content-type").map(String::from);
                e.bytes = r.body.len();
                e.headers = r.headers.clone();
                if matches!(kind, "fetch") {
                    e.body = r.body.clone();
                }
            }
            Err(m) => e.error = Some(m.clone()),
        }
        self.exchanges.push(e);
    }

    fn subresource(&self) -> Initiator {
        Initiator { page: Some(self.url.to_string()), ..Default::default() }
    }

    fn area(&self, kind: &str) -> (String, String) {
        // Local storage is shared by every tab; session storage is this tab's own.
        let kind = if kind == "local" { kind.into() } else { format!("{kind} {}", self.tab) };
        (kind, self.url.origin().ascii_serialization())
    }
}

/// Take a prefetched response, or load now. Never called with `host` borrowed.
fn load(host: &Shared, url: &str) -> Fetched {
    let waiting = host.borrow_mut().prefetched.remove(url);
    let r = match waiting {
        Some(t) => t.join().unwrap_or_else(|_| Err("loader failed".into())),
        None => {
            let (net, who) = (host.borrow().net.clone(), host.borrow().subresource());
            net.fetch(Request::get(url), &who)
        }
    };
    host.borrow_mut().record("GET", url, "script", &r);
    let r = r?;
    if r.ok() { Ok(r) } else { Err(format!("{url} returned {}", r.status)) }
}

struct Modules(Shared);

/// The engine's parser looks ahead by trial, and can leave the error of a failed
/// trial behind after a script parsed well. An import would then trip over it.
fn forget_stale_error(ctx: &Ctx) {
    drop(ctx.catch());
}

impl Resolver for Modules {
    fn resolve<'js>(&mut self, ctx: &Ctx<'js>, base: &str, name: &str, _: Option<ImportAttributes<'js>>) -> rquickjs::Result<String> {
        forget_stale_error(ctx);
        let host = self.0.borrow();
        for (k, v) in &host.imports {
            if name == k {
                return Ok(v.clone());
            }
            if k.ends_with('/') && name.starts_with(k.as_str()) {
                return Ok(format!("{v}{}", &name[k.len()..]));
            }
        }
        let relative = name.starts_with('/') || name.starts_with("./") || name.starts_with("../");
        let found = if relative { Url::parse(base).ok().and_then(|b| b.join(name).ok()) } else { Url::parse(name).ok() };
        found.map(String::from).ok_or_else(|| rquickjs::Error::new_resolving(base, name))
    }
}

impl Loader for Modules {
    fn load<'js>(&mut self, ctx: &Ctx<'js>, name: &str, attrs: Option<ImportAttributes<'js>>) -> rquickjs::Result<Module<'js, Declared>> {
        forget_stale_error(ctx);
        let r = load(&self.0, name).map_err(|e| Exception::throw_type(ctx, &format!("Failed to load module {name}: {e}")))?;
        let json = attrs.and_then(|a| a.get_type().ok().flatten()).as_deref() == Some("json");
        let src = if json { format!("export default {}", r.text()) } else { r.text() };
        let m = Module::declare(ctx.clone(), name, src)?;
        m.meta()?.set("url", name)?;
        Ok(m)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// Real time allowed for a page to load and settle.
    pub timeout: Duration,
    /// Virtual milliseconds of timers to play out once the page goes quiet.
    pub settle: f64,
}

/// A live document. Field order matters: JS values must drop before the runtime.
pub struct World {
    api: Persistent<Object<'static>>,
    ctx: Context,
    _rt: Runtime,
    pub host: Shared,
    recv: Receiver<(u32, Fetched)>,
    deadline: Rc<Cell<Instant>>,
}

impl World {
    #[allow(clippy::too_many_arguments)]
    pub fn new(html: &str, url: Url, referrer: String, net: Arc<Net>, storage: Storage, tab: u64, entries: Vec<String>, index: usize, now: f64, view: View, geometry: bool) -> Result<World, String> {
        let (send, recv) = channel();
        let host = Rc::new(RefCell::new(Host {
            dom: Dom::parse(html),
            assets: Assets::new(net.clone(), &url),
            view,
            scroll: (0.0, 0.0),
            geometry,
            pointer: None,
            drawn: 0,
            notes: vec![],
            ask: None,
            laid: None,
            laying: Duration::ZERO,
            url,
            referrer,
            net,
            storage,
            tab,
            log: vec![],
            nav: None,
            traverse: None,
            accept: false,
            entries,
            index,
            owned: HashSet::from([index]),
            exchanges: vec![],
            now,
            pending: HashMap::new(),
            send,
            prefetched: HashMap::new(),
            imports: vec![],
        }));
        let rt = Runtime::new().map_err(|e| e.to_string())?;
        rt.set_memory_limit(MEMORY_LIMIT);
        rt.set_max_stack_size(4 * 1024 * 1024);
        let deadline = Rc::new(Cell::new(Instant::now() + SCRIPT_BUDGET));
        let d = deadline.clone();
        rt.set_interrupt_handler(Some(Box::new(move || Instant::now() > d.get())));
        rt.set_loader(Modules(host.clone()), Modules(host.clone()));
        let ctx = Context::full(&rt).map_err(|e| e.to_string())?;
        let api = ctx.with(|ctx| -> Result<_, String> {
            let run = || -> rquickjs::Result<Persistent<Object<'static>>> {
                let h = bindings(&ctx, &host)?;
                let mut o = EvalOptions::default();
                o.filename = Some("netrai:prelude".into());
                let boot: Function = ctx.eval_with_options(PRELUDE, o)?;
                let api: Object = boot.call((h,))?;
                Ok(Persistent::save(&ctx, api))
            };
            run().catch(&ctx).map_err(|e| format!("prelude: {e}"))
        })?;
        Ok(World { api, ctx, _rt: rt, host, recv, deadline })
    }

    pub fn now(&self) -> f64 {
        self.host.borrow().now
    }

    fn arm(&self) {
        self.deadline.set(Instant::now() + SCRIPT_BUDGET);
    }

    /// Call a prelude hook, returning what `read` makes of the result.
    fn call<R>(&self, name: &str, f: impl for<'js> FnOnce(&Ctx<'js>, Function<'js>) -> rquickjs::Result<R>) -> Result<R, String> {
        self.arm();
        self.ctx.with(|ctx| {
            let run = || {
                let api = self.api.clone().restore(&ctx)?;
                f(&ctx, api.get(name)?)
            };
            run().catch(&ctx).map_err(|e| describe(&e))
        })
    }

    fn log_err(&self, r: Result<(), String>) {
        if let Err(e) = r {
            self.host.borrow_mut().note("error", &e);
        }
    }

    fn drain(&self) {
        self.arm();
        // One failing job must not strand the ones queued behind it.
        for _ in 0..1000 {
            match self.ctx.with(|ctx| ctx.drain_jobs().map_err(|e| e.to_string())) {
                Ok(()) => return,
                Err(e) => self.host.borrow_mut().note("error", &e),
            }
        }
    }

    /// Run the document's own scripts in order, then fire the load events.
    pub fn boot(&self, limits: &Limits, start: Instant) {
        struct Script {
            id: Id,
            src: Option<String>,
            code: String,
            module: bool,
        }
        let (mut now, mut later) = (vec![], vec![]);
        {
            let mut h = self.host.borrow_mut();
            let base = h.base();
            let mut preload = HashSet::new();
            for id in h.dom.descendants(DOC) {
                let attr = |k| h.dom.attr(id, k);
                if h.dom.tag(id) == "link" && attr("rel") == Some("modulepreload") {
                    preload.extend(attr("href").and_then(|s| base.join(s).ok()).map(String::from));
                }
                if h.dom.tag(id) != "script" {
                    continue;
                }
                let kind = attr("type").unwrap_or("").trim().to_ascii_lowercase();
                let module = kind == "module";
                if kind == "importmap" {
                    let map: serde_json::Value = serde_json::from_str(&h.dom.text(id)).unwrap_or_default();
                    let found: Vec<_> = map["imports"].as_object().into_iter().flatten().filter_map(|(k, v)| Some((k.clone(), base.join(v.as_str()?).ok()?.to_string()))).collect();
                    h.imports.extend(found);
                    // Longest prefix wins.
                    h.imports.sort_by_key(|(k, _)| std::cmp::Reverse(k.len()));
                    continue;
                }
                let classic = matches!(kind.as_str(), "" | "text/javascript" | "application/javascript" | "application/x-javascript" | "text/ecmascript");
                if !(module || classic && attr("nomodule").is_none()) {
                    continue;
                }
                let src = attr("src").and_then(|s| base.join(s).ok()).map(String::from);
                preload.extend(src.clone());
                let deferred = module || (src.is_some() && (attr("defer").is_some() || attr("async").is_some()));
                let s = Script { id, src, code: h.dom.text(id), module };
                if deferred { later.push(s) } else { now.push(s) }
            }
            if !h.net.replaying {
                for u in preload.into_iter().take(64) {
                    let (net, who, req) = (h.net.clone(), h.subresource(), Request::get(&u));
                    h.prefetched.insert(u, std::thread::spawn(move || net.fetch(req, &who)));
                }
            }
        }
        self.log_err(self.call("styles", |_, f| f.call(())));
        let stop = || self.host.borrow().nav.is_some() || start.elapsed() > limits.timeout;
        let page = self.host.borrow().url.to_string();
        for (phase, scripts) in [now, later].into_iter().enumerate() {
            if phase == 1 {
                // Deferred scripts see a parsed document that has not fired its events yet.
            }
            for s in scripts {
                if stop() {
                    break;
                }
                let code = match &s.src {
                    Some(u) => match load(&self.host, u) {
                        Ok(r) => r.text(),
                        Err(e) => {
                            self.log_err(Err(e));
                            self.log_err(self.call("loaded", |_, f| f.call((s.id, false))));
                            continue;
                        }
                    },
                    None => s.code,
                };
                let name = s.src.clone().unwrap_or_else(|| page.clone());
                if s.module {
                    self.arm();
                    let r = self.ctx.with(|ctx| {
                        let run = || evaluate_module(&ctx, &self.host, &name, code).map(|_| ());
                        run().catch(&ctx).map_err(|e| describe(&e))
                    });
                    self.log_err(r);
                } else {
                    self.log_err(self.call("run", |_, f| f.call((s.id, code, name))));
                }
                self.drain();
                if s.src.is_some() {
                    self.log_err(self.call("loaded", |_, f| f.call((s.id, true))));
                }
            }
        }
        for state in ["interactive", "complete"] {
            if !stop() {
                self.log_err(self.call("ready", |_, f| f.call((state,))));
                self.drain();
            }
        }
    }

    /// Run timers and network callbacks until the page is quiet. Returns false
    /// if time ran out first. `until` ends the wait early once it holds.
    pub fn settle(&self, limits: &Limits, start: Instant, until: &mut dyn FnMut(&World) -> bool) -> bool {
        let horizon = self.now() + limits.settle;
        loop {
            self.drain();
            {
                let h = self.host.borrow();
                if h.nav.is_some() || h.traverse.is_some() {
                    return true;
                }
            }
            if until(self) {
                return true;
            }
            let left = limits.timeout.saturating_sub(start.elapsed());
            if left.is_zero() {
                return false;
            }
            match self.call("tick", |_, f| f.call::<_, bool>(())) {
                Ok(true) => continue,
                Ok(false) => {}
                Err(e) => {
                    self.log_err(Err(e));
                    continue;
                }
            }
            if let Ok((id, r)) = self.recv.try_recv() {
                self.deliver(id, r);
                continue;
            }
            let next = self.call("next", |_, f| f.call::<_, f64>(())).unwrap_or(-1.0);
            let now = self.now();
            if self.host.borrow().pending.is_empty() {
                // Nothing in flight: skip straight to the next timer.
                if next < 0.0 {
                    return true;
                }
                if next > horizon {
                    // That time has passed for the page too, or later waits would never get further.
                    self.host.borrow_mut().now = horizon.max(now);
                    return true;
                }
                self.host.borrow_mut().now = next.max(now);
                continue;
            }
            // Waiting on the network, so let the clock run at its real speed.
            let wait = if next < 0.0 { left } else { left.min(Duration::from_secs_f64(((next - now) / 1000.0).max(0.0))) };
            let t = Instant::now();
            let got = self.recv.recv_timeout(wait);
            self.host.borrow_mut().now += t.elapsed().as_secs_f64() * 1000.0;
            match got {
                Ok((id, r)) => self.deliver(id, r),
                Err(RecvTimeoutError::Timeout) if next >= 0.0 => {
                    let mut h = self.host.borrow_mut();
                    h.now = h.now.max(next);
                }
                Err(_) => {}
            }
        }
    }

    fn deliver(&self, id: u32, r: Fetched) {
        let asked = self.host.borrow_mut().pending.remove(&id);
        if let Some((_, url, _)) = asked.as_ref().filter(|a| a.2 == "style") {
            // Pictures need the same stylesheets.
            self.host.borrow().assets.put(url, r.as_ref().ok().filter(|r| r.ok()).map(|r| &r.body[..]));
        }
        if let Some((method, url, kind)) = asked.filter(|a| a.2 != "style") {
            self.host.borrow_mut().record(&method, &url, &kind, &r);
        }
        let out = self.call("fetched", |ctx, f| match r {
            Ok(r) => f.call((id, response(ctx, r)?)),
            Err(e) => f.call((id, Value::new_null(ctx.clone()), e)),
        });
        self.log_err(out);
        self.drain();
    }

    /// Milliseconds of page time until a one-off timer that was not waited for.
    pub fn later(&self) -> Option<f64> {
        self.call("later", |_, f| f.call::<_, f64>(())).ok().filter(|&ms| ms > 0.0 && ms <= 60_000.0)
    }

    /// Let a DevTools client see and drive this document.
    pub fn attach(&self) -> Result<(), String> {
        self.arm();
        self.ctx.with(|ctx| {
            let run = || {
                let api = self.api.clone().restore(&ctx)?;
                api.get::<_, Function>("attach")?.call::<_, ()>((rquickjs::function::This(api.clone()), CDP))
            };
            run().catch(&ctx).map_err(|e| describe(&e))
        })
    }

    /// Pass on a client's request. The answer arrives among the notes, perhaps later.
    pub fn cdp(&self, id: u64, method: &str, params: &str) {
        self.host.borrow_mut().fresh();
        self.log_err(self.call("cdp", |_, f| f.call((id, method, params))));
        self.drain();
    }

    /// Let the page run for a moment without blocking: whatever is due or has
    /// arrived, and up to `credit` milliseconds of timers ahead of their time.
    pub fn step(&self, elapsed: f64, credit: &mut f64) -> bool {
        self.host.borrow_mut().now += elapsed;
        let start = Instant::now();
        let mut busy = false;
        while start.elapsed() < Duration::from_millis(50) {
            self.drain();
            {
                let h = self.host.borrow();
                if h.nav.is_some() || h.traverse.is_some() {
                    return true;
                }
            }
            match self.call("tick", |_, f| f.call::<_, bool>(())) {
                Ok(true) => {
                    busy = true;
                    continue;
                }
                Ok(false) => {}
                Err(e) => self.log_err(Err(e)),
            }
            if let Ok((id, r)) = self.recv.try_recv() {
                self.deliver(id, r);
                busy = true;
                continue;
            }
            let next = self.call("next", |_, f| f.call::<_, f64>(())).unwrap_or(-1.0);
            let ahead = next - self.now();
            if next < 0.0 || ahead > *credit || !self.host.borrow().pending.is_empty() {
                break;
            }
            *credit -= ahead.max(0.0);
            self.host.borrow_mut().now = next.max(self.now());
        }
        busy
    }

    pub fn click(&self, id: Id) -> Result<(), String> {
        self.call("click", |_, f| f.call((id,)))
    }
    pub fn fill(&self, id: Id, value: &str) -> Result<(), String> {
        self.call("fill", |_, f| f.call((id, value)))
    }
    pub fn press(&self, id: Option<Id>, key: &str) -> Result<(), String> {
        self.call("press", |_, f| f.call((id.map_or(-1, |i| i as i64), key)))
    }
    pub fn popstate(&self) {
        let i = self.host.borrow().index;
        self.log_err(self.call("popstate", |_, f| f.call((i,))));
    }

    /// Evaluate an expression or statements; promises are awaited.
    pub fn eval(&self, code: &str, limits: &Limits) -> Result<String, String> {
        self.arm();
        let saved = self.ctx.with(|ctx| {
            let run = || -> rquickjs::Result<Persistent<Value<'static>>> {
                let mut o = EvalOptions::default();
                o.strict = false;
                o.filename = Some("eval".into());
                let v: Value = if code.contains("await") {
                    let wrapped = format!("(async () => ({code}\n))()");
                    match ctx.eval_with_options(wrapped, clone_opts(&o)) {
                        Ok(v) => v,
                        Err(e) => {
                            let caught = ctx.catch();
                            if caught.as_exception().is_none() {
                                return Err(e);
                            }
                            ctx.eval_with_options(format!("(async () => {{ {code}\n }})()"), o)?
                        }
                    }
                } else {
                    ctx.eval_with_options(code, o)?
                };
                Ok(Persistent::save(&ctx, v))
            };
            run().catch(&ctx).map_err(|e| describe(&e))
        })?;
        let start = Instant::now();
        let settled = |w: &World| {
            w.ctx.with(|ctx| {
                let v = saved.clone().restore(&ctx);
                v.ok().and_then(|v| v.into_promise()).is_none_or(|p| p.state() != PromiseState::Pending)
            })
        };
        self.settle(limits, start, &mut |w| settled(w));
        self.call("show", |ctx, show| {
            let v = saved.restore(ctx)?;
            let v = match v.as_promise() {
                None => v,
                Some(p) => match p.result::<Value>() {
                    Some(r) => r?,
                    None => return Err(Exception::throw_message(ctx, "the promise did not settle in time")),
                },
            };
            show.call((v,))
        })
    }
}

fn clone_opts(o: &EvalOptions) -> EvalOptions {
    let mut n = EvalOptions::default();
    n.strict = o.strict;
    n.filename = o.filename.clone();
    n
}

fn describe(e: &CaughtError) -> String {
    match e {
        CaughtError::Exception(x) => {
            let m = x.message().unwrap_or_default();
            if m == "interrupted" { "script ran too long and was stopped".into() } else { m }
        }
        e => e.to_string(),
    }
}

fn response<'js>(ctx: &Ctx<'js>, r: Response) -> rquickjs::Result<Object<'js>> {
    let o = Object::new(ctx.clone())?;
    o.set("status", r.status)?;
    o.set("url", r.url)?;
    o.set("redirected", r.redirected)?;
    o.set("headers", r.headers.into_iter().flat_map(|(k, v)| [k, v]).collect::<Vec<_>>())?;
    o.set("body", ArrayBuffer::new(ctx.clone(), r.body)?)?;
    Ok(o)
}

fn evaluate_module<'js>(ctx: &Ctx<'js>, host: &Shared, name: &str, code: String) -> rquickjs::Result<Promise<'js>> {
    let m = Module::declare(ctx.clone(), name, code)?;
    m.meta()?.set("url", name)?;
    let (_, p) = m.eval()?;
    let h = host.clone();
    let fail = Function::new(ctx.clone(), move |e: Value| {
        let text = e.as_exception().map(|x| x.to_string()).unwrap_or_else(|| format!("{e:?}"));
        h.borrow_mut().note("error", &format!("Uncaught (in module) {text}"));
    })?;
    p.get::<_, Function>("catch")?.call::<_, Value>((rquickjs::function::This(p.clone()), fail))?;
    Ok(p)
}

fn bytes(a: &TypedArray<u8>) -> Vec<u8> {
    // SAFETY: the slice is copied before any JavaScript can run again.
    unsafe { a.as_bytes() }.unwrap_or(&[]).to_vec()
}

fn buffer(a: &ArrayBuffer) -> Vec<u8> {
    // SAFETY: as above.
    unsafe { a.as_bytes() }.unwrap_or(&[]).to_vec()
}

fn page_request(method: String, url: String, headers: Vec<String>, body: TypedArray<u8>) -> Request {
    let headers = headers.as_chunks::<2>().0.iter().map(|c| (c[0].clone(), c[1].clone())).collect();
    Request { method, url, headers, body: bytes(&body) }
}

fn url_parts(u: &Url) -> String {
    let port = u.port().map(|p| p.to_string()).unwrap_or_default();
    let hostname = u.host_str().unwrap_or("");
    let host = if port.is_empty() { hostname.to_string() } else { format!("{hostname}:{port}") };
    let lead = |c: &str, s: Option<&str>| s.filter(|s| !s.is_empty()).map(|s| format!("{c}{s}")).unwrap_or_default();
    serde_json::json!({
        "href": u.as_str(), "protocol": format!("{}:", u.scheme()), "host": host, "hostname": hostname, "port": port,
        "pathname": u.path(), "search": lead("?", u.query()), "hash": lead("#", u.fragment()),
        "origin": u.origin().ascii_serialization(), "username": u.username(), "password": u.password().unwrap_or(""),
    })
    .to_string()
}

fn set_url_part(u: &mut Url, part: &str, v: &str) {
    let strip = |c: char| Some(v.strip_prefix(c).unwrap_or(v)).filter(|s| !s.is_empty());
    // Setters ignore invalid values, as in browsers.
    match part {
        "protocol" => drop(u.set_scheme(v.trim_end_matches(':'))),
        "host" => {
            let (h, p) = v.rsplit_once(':').unwrap_or((v, ""));
            let _ = u.set_host(Some(h));
            let _ = u.set_port(p.parse().ok());
        }
        "hostname" => drop(u.set_host(Some(v))),
        "port" => drop(u.set_port(v.parse().ok())),
        "pathname" => u.set_path(v),
        "search" => u.set_query(strip('?')),
        "hash" => u.set_fragment(strip('#')),
        "username" => drop(u.set_username(v)),
        "password" => drop(u.set_password(Some(v).filter(|s| !s.is_empty()))),
        _ => {}
    }
}

/// The native functions handed to the prelude.
fn bindings<'js>(ctx: &Ctx<'js>, host: &Shared) -> rquickjs::Result<Object<'js>> {
    let o = Object::new(ctx.clone())?;
    // `def!(name, |h, args| body)` exposes a function with the host borrowed mutably.
    macro_rules! def {
        ($name:literal, |$h:ident $(, $a:ident : $t:ty)*| $body:expr) => {{
            let shared = host.clone();
            o.set($name, Function::new(ctx.clone(), move |$($a: $t),*| {
                #[allow(unused_mut)]
                let mut $h = shared.borrow_mut();
                $body
            })?)?;
        }};
    }
    /// The same, with the context first and errors thrown as exceptions.
    macro_rules! def_try {
        ($name:literal, |$c:ident, $h:ident $(, $a:ident : $t:ty)*| $body:expr) => {{
            let $h = host.clone();
            o.set($name, Function::new(ctx.clone(), move |$c: Ctx<'js> $(, $a: $t)*| -> rquickjs::Result<_> { $body })?)?;
        }};
    }

    def!("reply", |h, id: u64, ok: bool, json: String| h.notes.push(Note::Reply(id, ok, json)));
    def!("emit", |h, method: String, json: String| if h.notes.len() < 100_000 {
        h.notes.push(Note::Event(method, json));
    });
    // Undefined when no one can be asked.
    def_try!("ask", |c, h, kind: String, text: String, default: String| {
        let ask = h.borrow().ask.clone();
        match ask {
            None => Ok(Value::new_undefined(c.clone())),
            Some(f) => match f(&h, &kind, &text, &default) {
                Some(s) => s.into_js(&c),
                None => Ok(Value::new_null(c.clone())),
            },
        }
    });
    def!("type", |h, id: Id| match h.dom.node(id).data {
        Data::Element(_) => 1,
        Data::Text(_) => 3,
        Data::Comment(_) => 8,
        Data::Document => 9,
        Data::Doctype(_) => 10,
        Data::Fragment => 11,
    });
    def!("tag", |h, id: Id| h.dom.tag(id).to_string());
    def!("ns", |h, id: Id| h.dom.el(id).map(|e| e.name.ns.to_string()).unwrap_or_else(|| HTML_NS.into()));
    def!("parent", |h, id: Id| h.dom.node(id).parent);
    def!("children", |h, id: Id| h.dom.node(id).children.clone());
    def!("sibling", |h, id: Id, step: i32| h.dom.sibling(id, step as isize));
    def!("root", |h, id: Id| h.dom.root(id));
    def!("text", |h, id: Id| h.dom.text(id));
    def!("setData", |h, id: Id, s: String| h.dom.set_data(id, &s));
    def!("innerText", |h, id: Id| extract::inner_text(&h.dom, id));
    def!("accept", |h| h.accept);
    def!("media", |_h, q: String| crate::style::media(&q));
    // A failed load is remembered, so that a proof can say it is less certain.
    def!("sheet", |h, id: Id, css: Option<String>| {
        h.dom.version += 1;
        h.dom.sheets.insert(id, css.map(|c| crate::style::Sheet::parse(&c)));
    });
    def!("rules", |h, id: Id, css: String| {
        h.dom.version += 1;
        h.dom.rules.insert(id, css);
    });
    let list = |r: Rect| vec![r.x, r.y, r.width, r.height];
    def!("geometry", |h| h.geometry);
    def!("rect", |h, id: Id| h.geometry().and_then(|l| l.rect(id)).map(list));
    def!("css", |h, id: Id, property: String| h.geometry().and_then(|l| l.style(id, &property)));
    def!("at", |h, x: f64, y: f64| h.geometry().map(|l| l.at(x, y)).unwrap_or_default());
    def!("pageSize", |h| h.geometry().map(|l| l.size()).map(|(w, h)| vec![w, h]));
    def!("view", |h| vec![h.view.width as f64, h.view.height as f64, h.view.scale as f64]);
    def!("scroll", |h| vec![h.scroll.0, h.scroll.1]);
    def!("scrollTo", |h, x: f64, y: f64| if h.geometry { h.scroll_to(x, y) });
    def!("hidden", |h, id: Id| crate::style::is_hidden(&h.dom, id));
    def!("getAttr", |h, id: Id, k: String| h.dom.attr(id, &k).map(String::from));
    def!("setAttr", |h, id: Id, k: String, v: String| h.dom.set_attr(id, &k, &v));
    def!("delAttr", |h, id: Id, k: String| h.dom.remove_attr(id, &k));
    def!("attrs", |h, id: Id| h.dom.el(id).map(|e| e.attrs.iter().map(|a| a.0.clone()).collect::<Vec<_>>()).unwrap_or_default());
    def!("createElement", |h, ns: String, tag: String| h.dom.create_element(&ns, &tag));
    def!("createText", |h, s: String| h.dom.create_text(&s));
    def!("createComment", |h, s: String| h.dom.create_comment(&s));
    def!("createFragment", |h| h.dom.create_fragment());
    def!("insert", |h, p: Id, c: Id, before: i64| h.dom.insert(p, c, usize::try_from(before).ok()));
    def!("remove", |h, id: Id| h.dom.detach(id));
    def!("clone", |h, id: Id, deep: bool| h.dom.clone_node(id, deep));
    def!("inner", |h, id: Id| h.dom.inner_html(id));
    def!("outer", |h, id: Id| h.dom.outer_html(id));
    def!("setInner", |h, id: Id, s: String| h.dom.set_inner(id, &s));
    def!("fragment", |h, id: Id, s: String| h.dom.parse_fragment(id, &s));
    def!("parseDocument", |h, s: String| {
        // Detached documents live in the same arena, as a fragment holding <html>.
        let doc = Dom::parse(&s);
        let html = doc.find("html").map(|n| doc.outer_html(n)).unwrap_or_default();
        let ctx = h.dom.create_element(HTML_NS, "html");
        let root = h.dom.create_fragment();
        let el = h.dom.create_element(HTML_NS, "html");
        let inner = html.split_once('>').map(|x| x.1.trim_end_matches("</html>").to_string()).unwrap_or_default();
        let kids = h.dom.parse_fragment(ctx, &inner);
        h.dom.insert(el, kids, None);
        h.dom.insert(root, el, None);
        root
    });
    def!("template", |h, id: Id| h.dom.el(id).and_then(|e| e.template));
    def!("attachShadow", |h, id: Id| {
        if h.dom.el(id).is_none_or(|e| e.shadow.is_some()) {
            return None;
        }
        let root = h.dom.create_fragment();
        h.dom.version += 1;
        h.dom.el_mut(id)?.shadow = Some(root);
        Some(root)
    });
    def!("customs", |h, id: Id| {
        let mut out = vec![];
        let mut stack = vec![id];
        while let Some(n) = stack.pop() {
            if let Some(e) = h.dom.el(n) {
                if e.name.local.contains('-') {
                    out.push(n);
                }
                stack.extend(e.shadow);
            }
            stack.extend(h.dom.node(n).children.iter().rev());
        }
        out
    });
    def!("ids", |h| h.dom.descendants(DOC).into_iter().filter_map(|n| h.dom.attr(n, "id").map(String::from)).collect::<Vec<_>>());
    def!("clickable", |h, id: Id| {
        h.dom.clickable.insert(id);
    });
    def!("byId", |h, root: Id, v: String| h.dom.descendants(root).into_iter().find(|&n| h.dom.attr(n, "id") == Some(&v)));
    def_try!("query", |c, h, root: Id, s: String| {
        let sel = Selector::parse(&s).map_err(|e| Exception::throw_syntax(&c, &e))?;
        Ok(sel.first(&h.borrow().dom, root))
    });
    def_try!("queryAll", |c, h, root: Id, s: String| {
        let sel = Selector::parse(&s).map_err(|e| Exception::throw_syntax(&c, &e))?;
        Ok(sel.all(&h.borrow().dom, root))
    });
    def_try!("matches", |c, h, id: Id, s: String| {
        let sel = Selector::parse(&s).map_err(|e| Exception::throw_syntax(&c, &e))?;
        Ok(sel.matches(&h.borrow().dom, id, id))
    });

    def!("value", |h, id: Id| h.dom.value(id));
    def!("setValue", |h, id: Id, v: String| {
        h.dom.version += 1;
        h.dom.values.insert(id, v);
    });
    def!("checked", |h, id: Id| h.dom.is_checked(id));
    def!("setChecked", |h, id: Id, on: bool| {
        h.dom.version += 1;
        h.dom.checks.insert(id, on);
    });
    def!("selectedOption", |h, id: Id| h.dom.selected_option(id));
    def!("resetValue", |h, id: Id| {
        h.dom.version += 1;
        h.dom.values.remove(&id);
        for n in h.dom.descendants(id).into_iter().chain([id]) {
            h.dom.checks.remove(&n);
        }
    });

    // Reading the clock nudges it, so busy-wait loops still finish.
    def!("now", |h| {
        h.now += 0.01;
        h.now
    });
    def!("peek", |h| h.now);
    def!("seed", |h| if h.net.replaying { (h.net.epoch_ms & 0x7fff_ffff) as i32 | 1 } else { 0 });
    def!("log", |h, level: String, s: String| h.note(&level, &s));
    def!("userAgent", |_h| USER_AGENT);
    def!("url", |h| h.url.to_string());
    def!("base", |h| h.base().to_string());
    def!("referrer", |h| h.referrer.clone());
    def!("cookie", |h| h.net.cookies_for_script(h.url.as_str()));
    def!("setCookie", |h, s: String| h.net.set_cookie_from_script(h.url.as_str(), &s));
    def_try!("resolve", |c, h, s: String, base: String| {
        let _ = &h;
        let u = Url::parse(&base).and_then(|b| b.join(&s)).map_err(|e| Exception::throw_type(&c, &e.to_string()))?;
        Ok(u.to_string())
    });
    def_try!("parseUrl", |c, h, s: String, base: String| {
        let _ = &h;
        let r = if base.is_empty() { Url::parse(&s) } else { Url::parse(&base).and_then(|b| b.join(&s)) };
        r.map(|u| url_parts(&u)).map_err(|e| Exception::throw_type(&c, &e.to_string()))
    });
    def_try!("setUrl", |c, h, s: String, part: String, v: String| {
        let _ = &h;
        let mut u = Url::parse(&s).map_err(|e| Exception::throw_type(&c, &e.to_string()))?;
        set_url_part(&mut u, &part, &v);
        Ok(url_parts(&u))
    });

    def!("navigate", |h, url: String, method: String, kind: String, body: Option<TypedArray<'js, u8>>, replace: bool| {
        let mut request = Request { method, url, ..Default::default() };
        if let Some(b) = &body {
            request.body = bytes(b);
            request.headers.push(("content-type".into(), kind));
            request.headers.push(("origin".into(), h.url.origin().ascii_serialization()));
        }
        h.nav = Some(Nav { request, replace });
    });
    def!("pushUrl", |h, url: String, replace: bool| {
        if let Ok(u) = Url::parse(&url) {
            h.url = u;
            let i = h.index;
            if replace {
                h.entries[i] = url;
            } else {
                h.entries.truncate(i + 1);
                h.entries.push(url);
                h.index += 1;
                h.owned.retain(|&o| o <= i);
                h.owned.insert(i + 1);
            }
        }
    });
    def!("historyIndex", |h| h.index);
    def!("historyLength", |h| h.entries.len());
    def!("traverse", |h, n: i32| h.traverse = Some(n));

    def!("storageGet", |h, area: String, k: String| h.storage.borrow().get(&h.area(&area)).and_then(|m| m.get(&k).cloned()));
    def!("storageSet", |h, area: String, k: String, v: String| {
        h.storage.borrow_mut().entry(h.area(&area)).or_default().insert(k, v);
    });
    def!("storageDel", |h, area: String, k: String| {
        if let Some(m) = h.storage.borrow_mut().get_mut(&h.area(&area)) {
            m.remove(&k);
        }
    });
    def!("storageKeys", |h, area: String| h.storage.borrow().get(&h.area(&area)).map(|m| m.keys().cloned().collect::<Vec<_>>()).unwrap_or_default());

    def_try!("encode", |c, h, s: String| {
        let _ = &h;
        ArrayBuffer::new(c.clone(), s.into_bytes())
    });
    def_try!("decode", |c, h, b: ArrayBuffer<'js>, label: String| {
        let _ = (&h, &c);
        let enc = encoding_rs::Encoding::for_label(label.as_bytes()).unwrap_or(encoding_rs::UTF_8);
        Ok(enc.decode(&buffer(&b)).0.into_owned())
    });
    def_try!("btoa", |c, h, b: ArrayBuffer<'js>| {
        let _ = (&h, &c);
        Ok(B64.encode(buffer(&b)))
    });
    def_try!("atob", |c, h, s: String| {
        let _ = &h;
        let lax = base64::engine::GeneralPurpose::new(
            &base64::alphabet::STANDARD,
            base64::engine::GeneralPurposeConfig::new().with_decode_padding_mode(base64::engine::DecodePaddingMode::Indifferent).with_decode_allow_trailing_bits(true),
        );
        let b = lax.decode(s).map_err(|e| Exception::throw_type(&c, &e.to_string()))?;
        ArrayBuffer::new(c.clone(), b)
    });
    def_try!("random", |c, h, n: usize| {
        let mut b = vec![0u8; n.min(65536)];
        let (replaying, seed) = { let mut h = h.borrow_mut(); h.drawn += 1; (h.net.replaying, (h.net.epoch_ms ^ h.drawn).wrapping_mul(0x9e37_79b9_7f4a_7c15)) };
        if replaying {
            // Repeatable, and only ever used against a tape.
            let mut x = seed | 1;
            for v in &mut b {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                *v = (x >> 24) as u8;
            }
        } else {
            getrandom::fill(&mut b).map_err(|e| Exception::throw_message(&c, &e.to_string()))?;
        }
        ArrayBuffer::new(c.clone(), b)
    });

    def!("fetch", |h, id: u32, kind: String, method: String, url: String, headers: Vec<String>, body: TypedArray<'js, u8>, policy: String| {
        let req = page_request(method.clone(), url.clone(), headers, body);
        let (mode, credentials) = policy.split_once(' ').map(|(a, b)| (a.to_string(), b.to_string())).unwrap_or_default();
        h.pending.insert(id, (method, url, kind.clone()));
        let (net, page, who, send) = (h.net.clone(), h.url.to_string(), h.subresource(), h.send.clone());
        let work = move || {
            let r = if kind == "script" || kind == "style" { net.fetch(req, &who) } else { net.fetch_from_page(req, &page, &mode, &credentials) };
            let _ = send.send((id, r));
        };
        // A replay answers in request order, so that runs are repeatable.
        if h.net.replaying { work() } else { drop(std::thread::spawn(work)) }
    });
    def_try!("fetchSync", |c, h, method: String, url: String, headers: Vec<String>, body: TypedArray<'js, u8>, credentials: String| {
        let (net, page) = (h.borrow().net.clone(), h.borrow().url.to_string());
        let r = net.fetch_from_page(page_request(method.clone(), url.clone(), headers, body), &page, "cors", &credentials);
        h.borrow_mut().record(&method, &url, "fetch", &r);
        response(&c, r.map_err(|e| Exception::throw_message(&c, &e))?)
    });
    def_try!("evalScript", |c, h, code: String, url: String| {
        let _ = &h;
        let mut o = EvalOptions::default();
        o.strict = false;
        o.filename = Some(url);
        c.eval_with_options::<Value, _>(code, o).map(|_| ())
    });
    def_try!("runModule", |c, h, src: String, code: String| {
        let (name, code) = if src.is_empty() {
            (h.borrow().url.to_string(), code)
        } else {
            let r = load(&h, &src).map_err(|e| Exception::throw_type(&c, &e))?;
            (src, r.text())
        };
        evaluate_module(&c, &h, &name, code)
    });
    Ok(o)
}
