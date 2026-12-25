//! A Chrome DevTools Protocol server, so that Playwright, Puppeteer and other
//! tools written for Chrome can drive Netrai instead. The half that deals with
//! values and input runs inside the page: see `cdp.js`.

use crate::js::{Limits, Note, Shared, Storage, World};
use crate::layout::{Rect, View};
use crate::net::{Net, USER_AGENT};
use crate::page::{Loaded, Tab};
use crate::session::Session;
use base64::{Engine, prelude::BASE64_STANDARD as B64};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::io::{ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tungstenite::{Message, WebSocket};

const PRODUCT: &str = concat!("Netrai/", env!("CARGO_PKG_VERSION"));
const PROTOCOL: &str = "1.3";
/// How long a dialog may wait for the client before it is cancelled.
const DIALOG_WAIT: Duration = Duration::from_secs(30);

type Answer = Result<Value, (i64, String)>;

fn fresh(prefix: &str) -> String {
    format!("{prefix}{}", number())
}

fn number() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

fn seconds() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64())
}

fn refuse<T>(message: impl Into<String>) -> Result<T, (i64, String)> {
    Err((-32000, message.into()))
}

// -------------------------------------------------------------- connection

struct Conn {
    ws: WebSocket<TcpStream>,
    inbox: VecDeque<Value>,
    open: bool,
}

impl Conn {
    fn send(&mut self, v: &Value) {
        if self.open && self.ws.send(Message::text(v.to_string())).is_err() {
            self.open = false;
        }
    }

    fn event(&mut self, session: &str, method: &str, params: Value) {
        let mut m = json!({"method": method, "params": params});
        if !session.is_empty() {
            m["sessionId"] = session.into();
        }
        self.send(&m);
    }

    /// Take in whatever arrives within `wait`.
    fn receive(&mut self, wait: Duration) {
        let _ = self.ws.get_ref().set_read_timeout(Some(wait.max(Duration::from_millis(1))));
        match self.ws.read() {
            Ok(Message::Text(t)) => match serde_json::from_str(&t) {
                Ok(v) => self.inbox.push_back(v),
                Err(e) => self.send(&json!({"error": {"code": -32700, "message": e.to_string()}})),
            },
            Ok(Message::Close(_)) => self.open = false,
            Ok(_) => {}
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
            Err(_) => self.open = false,
        }
    }
}

type Wire = Rc<RefCell<Conn>>;

// ----------------------------------------------------------------- targets

/// What each new document of a page is told, shared with the hook that tells it.
struct Desk {
    frame: String,
    loader: String,
    /// The page's own execution context, then one for each named world.
    main: u64,
    contexts: Vec<(u64, String)>,
    worlds: Vec<String>,
    scripts: Vec<(String, String)>,
    bindings: Vec<(String, String)>,
    sessions: Vec<String>,
    status: Value,
    /// Bodies of responses by request.
    bodies: HashMap<String, Vec<u8>>,
}

struct Target {
    tab: Tab,
    desk: Rc<RefCell<Desk>>,
    context: String,
    opener: Option<String>,
    /// Where to go once the client has attached.
    start: Option<String>,
    url: String,
    /// Requests passed to the document and not yet answered, with their sessions.
    asked: HashMap<u64, (Value, String)>,
    exchanges: usize,
    credit: f64,
    last: Instant,
}

struct Attached {
    target: String,
    /// Puppeteer first attaches to a "tab", and through it to the page.
    tab: bool,
    enabled: HashSet<String>,
}

struct Browser {
    wire: Wire,
    net: Arc<Net>,
    storage: Storage,
    limits: Limits,
    contexts: BTreeMap<String, (Arc<Net>, Storage)>,
    targets: BTreeMap<String, Target>,
    sessions: BTreeMap<String, Attached>,
    /// Attach to new pages without being asked, and through a tab first.
    auto: Option<(bool, bool)>,
    discover: bool,
    noted: HashSet<String>,
}

const DEFAULT: &str = "default";

fn frame_info(d: &Desk, url: &str) -> Value {
    let (page, fragment) = url.split_once('#').map_or((url, None), |(a, b)| (a, Some(format!("#{b}"))));
    let origin = url::Url::parse(url).map(|u| u.origin().ascii_serialization()).unwrap_or_default();
    let mut f = json!({
        "id": d.frame, "loaderId": d.loader, "url": page, "domainAndRegistry": "", "securityOrigin": origin, "mimeType": "text/html",
        "adFrameStatus": {"adFrameType": "none"}, "secureContextType": "Secure", "crossOriginIsolatedContextType": "NotIsolated", "gatedAPIFeatures": [],
    });
    if let Some(s) = fragment {
        f["urlFragment"] = s.into();
    }
    f
}

fn context_info(d: &Desk, id: u64, name: &str, url: &str) -> Value {
    let origin = url::Url::parse(url).map(|u| u.origin().ascii_serialization()).unwrap_or_default();
    json!({"context": {"id": id, "origin": origin, "name": name, "uniqueId": format!("{id}.1"),
        "auxData": {"isDefault": id == d.main, "type": if id == d.main { "default" } else { "isolated" }, "frameId": d.frame}}})
}

fn headers(h: &[(String, String)]) -> Value {
    let mut m = serde_json::Map::new();
    for (k, v) in h {
        let e = m.entry(k.clone()).or_insert_with(|| "".into());
        *e = if e == "" { v.clone().into() } else { format!("{}\n{v}", e.as_str().unwrap_or("")).into() };
    }
    m.into()
}

#[allow(clippy::too_many_arguments)]
fn exchange(d: &Desk, id: &str, method: &str, url: &str, kind: &str, status: u16, head: &[(String, String)], size: usize, error: Option<&str>) -> Vec<Note> {
    let page = d.status["url"].as_str().unwrap_or("");
    let t = seconds();
    let mime = head.iter().find(|(k, _)| k.eq_ignore_ascii_case("content-type")).map_or("", |(_, v)| v.split(';').next().unwrap_or(""));
    let event = |m: &str, v: Value| Note::Event(m.into(), v.to_string());
    let mut out = vec![event("Network.requestWillBeSent", json!({
        "requestId": id, "loaderId": d.loader, "documentURL": page, "timestamp": t, "wallTime": t, "type": kind, "frameId": d.frame, "hasUserGesture": false, "redirectHasExtraInfo": false,
        "request": {"url": url, "method": method, "headers": {}, "initialPriority": "High", "referrerPolicy": "strict-origin-when-cross-origin"}, "initiator": {"type": "other"},
    }))];
    if let Some(e) = error {
        out.push(event("Network.loadingFailed", json!({"requestId": id, "timestamp": t, "type": kind, "errorText": e, "canceled": false})));
        return out;
    }
    let text = ureq::http::StatusCode::from_u16(status).ok().and_then(|s| s.canonical_reason()).unwrap_or("");
    out.push(event("Network.responseReceived", json!({
        "requestId": id, "loaderId": d.loader, "timestamp": t, "type": kind, "frameId": d.frame, "hasExtraInfo": false,
        "response": {"url": url, "status": status, "statusText": text, "headers": headers(head), "mimeType": mime, "charset": "", "connectionReused": false, "connectionId": 0,
            "encodedDataLength": size, "securityState": "unknown", "protocol": "http/1.1", "fromDiskCache": false, "fromServiceWorker": false},
    })));
    out.push(event("Network.dataReceived", json!({"requestId": id, "timestamp": t, "dataLength": size, "encodedDataLength": size})));
    out.push(event("Network.loadingFinished", json!({"requestId": id, "timestamp": t, "encodedDataLength": size})));
    out
}

/// Introduce a new document to the client, before any of its scripts run.
fn introduce(w: &World, loaded: &Loaded, desk: &Rc<RefCell<Desk>>, wire: &Wire) {
    if let Err(e) = w.attach() {
        eprintln!("netrai: could not attach to the page: {e}");
        return;
    }
    let url = w.host.borrow().url.to_string();
    let mut d = desk.borrow_mut();
    d.loader = fresh("L");
    d.main = number();
    d.contexts = d.worlds.iter().map(|n| (number(), n.clone())).collect();
    d.status = json!({"url": url});
    d.bodies.clear();
    let mut notes = vec![];
    if let Some(r) = loaded.response {
        let id = d.loader.clone();
        notes = exchange(&d, &id, loaded.method, &r.url, "Document", r.status, &r.headers, r.body.len(), None);
        d.bodies.insert(id, r.body.clone());
    }
    let event = |m: &str, v: Value| Note::Event(m.into(), v.to_string());
    notes.push(event("Page.frameStartedLoading", json!({"frameId": d.frame})));
    notes.push(event("Runtime.executionContextsCleared", json!({})));
    notes.push(event("Page.frameNavigated", json!({"frame": frame_info(&d, &url), "type": "Navigation"})));
    for name in ["init", "commit"] {
        notes.push(event("Netrai.lifecycle", json!({"name": name})));
    }
    notes.push(event("Runtime.executionContextCreated", context_info(&d, d.main, "", &url)));
    notes.extend(d.contexts.iter().map(|(id, name)| event("Runtime.executionContextCreated", context_info(&d, *id, name, &url))));
    let named = |world: &str| d.contexts.iter().find(|c| c.1 == world).map(|c| c.0);
    let bindings: Vec<Value> = d.bindings.iter().map(|(name, world)| json!({"name": name, "context": named(world)})).collect();
    let setup = json!({"serial": d.main, "main": d.main, "bindings": bindings}).to_string();
    let scripts: Vec<String> = d.scripts.iter().map(|s| json!({"source": s.1}).to_string()).collect();
    drop(d);
    {
        let mut h = w.host.borrow_mut();
        h.notes = notes;
        let (desk, wire) = (desk.clone(), wire.clone());
        h.ask = Some(Rc::new(move |host, kind, text, default| ask(host, &desk, &wire, kind, text, default)));
    }
    w.cdp(0, "setup", &setup);
    for s in scripts {
        w.cdp(0, "script", &s);
    }
}

/// Put a dialog to the client and hold the page's script until it answers.
fn ask(host: &Shared, desk: &Rc<RefCell<Desk>>, wire: &Wire, kind: &str, text: &str, default: &str) -> Option<String> {
    let notes = std::mem::take(&mut host.borrow_mut().notes);
    let (sessions, url) = (desk.borrow().sessions.clone(), host.borrow().url.to_string());
    let session = sessions.first()?;
    let mut c = wire.borrow_mut();
    let mut keep = vec![];
    for n in notes {
        match n {
            // Contexts and navigation have to be known before the dialog makes sense.
            Note::Event(m, p) if !m.starts_with("Netrai.") => c.event(session, &m, serde_json::from_str(&p).unwrap_or_default()),
            n => keep.push(n),
        }
    }
    c.event(session, "Page.javascriptDialogOpening", json!({"url": url, "message": text, "type": kind, "hasBrowserHandler": false, "defaultPrompt": default}));
    let start = Instant::now();
    let mut said = None;
    while c.open && start.elapsed() < DIALOG_WAIT {
        let at = c.inbox.iter().position(|m| m["method"] == "Page.handleJavaScriptDialog");
        if let Some(m) = at.and_then(|i| c.inbox.remove(i)) {
            let p = &m["params"];
            said = (p["accept"] == true).then(|| p["promptText"].as_str().unwrap_or(default).to_string());
            c.send(&json!({"id": m["id"], "sessionId": m["sessionId"], "result": {}}));
            break;
        }
        c.receive(Duration::from_millis(50));
    }
    c.event(session, "Page.javascriptDialogClosed", json!({"result": said.is_some(), "userInput": said.clone().unwrap_or_default()}));
    host.borrow_mut().notes.splice(0..0, keep);
    said
}

// ----------------------------------------------------------------- browser

/// Accepted without effect, because nothing here depends on them.
const HARMLESS: &[&str] = &[
    "Accessibility.enable", "Animation.enable", "Audits.enable", "Browser.setDownloadBehavior", "CSS.enable", "DOM.disable", "DOM.enable", "DOMSnapshot.enable",
    "Emulation.setAutoDarkModeOverride", "Emulation.setDefaultBackgroundColorOverride", "Emulation.setEmulatedMedia", "Emulation.setEmulatedVisionDeficiency",
    "Emulation.setFocusEmulationEnabled", "Emulation.setTouchEmulationEnabled", "Fetch.disable", "Inspector.enable", "Log.enable", "Log.disable",
    "Network.disable", "Network.setCacheDisabled", "Network.setBypassServiceWorker", "Network.emulateNetworkConditionsByRule", "Network.overrideNetworkState",
    "Page.bringToFront", "Page.setBypassCSP", "Page.setFontFamilies", "Page.setInterceptFileChooserDialog", "Page.setWebLifecycleState", "Page.stopLoading", "Page.stopScreencast",
    "Performance.enable", "Profiler.enable", "Runtime.discardConsoleEntries", "Runtime.disable", "Runtime.setAsyncCallStackDepth", "Security.enable", "ServiceWorker.enable", "WebMCP.enable",
];
/// Left alone but mentioned once, because the client may expect a difference.
const IGNORED: &[&str] = &[
    "Emulation.setGeolocationOverride", "Emulation.clearGeolocationOverride", "Emulation.setLocaleOverride", "Emulation.setTimezoneOverride", "Emulation.setUserAgentOverride",
    "Network.setUserAgentOverride", "Emulation.setCPUThrottlingRate", "Browser.grantPermissions", "Browser.resetPermissions", "Browser.setPermission", "Network.emulateNetworkConditions",
];

impl Browser {
    fn context(&self, id: &str) -> Result<(Arc<Net>, Storage), (i64, String)> {
        if id == DEFAULT {
            return Ok((self.net.clone(), self.storage.clone()));
        }
        self.contexts.get(id).cloned().ok_or((-32000, format!("Failed to find browser context with id {id}")))
    }

    fn info(&self, id: &str, tab: bool) -> Value {
        let t = &self.targets[id];
        let attached = self.sessions.values().any(|s| s.target == id && s.tab == tab);
        let mut v = json!({"targetId": if tab { format!("tab{id}") } else { id.to_string() }, "type": if tab { "tab" } else { "page" }, "title": t.tab.title().unwrap_or_default(),
            "url": t.url, "attached": attached, "canAccessOpener": t.opener.is_some(), "browserContextId": t.context});
        if let Some(o) = &t.opener {
            v["openerId"] = o.clone().into();
        }
        v
    }

    fn create(&mut self, context: &str, opener: Option<String>, start: Option<String>) -> Result<String, (i64, String)> {
        let (net, storage) = self.context(context)?;
        let id = fresh("P");
        let desk = Rc::new(RefCell::new(Desk {
            frame: id.clone(), loader: String::new(), main: 0, contexts: vec![], worlds: vec![], scripts: vec![], bindings: vec![], sessions: vec![], status: Value::Null, bodies: HashMap::new(),
        }));
        let mut tab = Tab::new(net, storage, self.limits);
        tab.geometry = true;
        let (d, w) = (desk.clone(), self.wire.clone());
        tab.hook = Some(Rc::new(move |world, loaded| introduce(world, loaded, &d, &w)));
        tab.blank().map_err(|e| (-32000, e))?;
        // Nothing is attached yet, so there is no one to tell about the blank page.
        tab.world().map_err(|e| (-32000, e))?.host.borrow_mut().notes.clear();
        let t = Target { tab, desk, context: context.into(), opener, start, url: "about:blank".into(), asked: HashMap::new(), exchanges: 0, credit: 0.0, last: Instant::now() };
        self.targets.insert(id.clone(), t);
        if self.discover {
            let info = self.info(&id, false);
            self.wire.borrow_mut().event("", "Target.targetCreated", json!({"targetInfo": info}));
        }
        if let Some((wait, through_tab)) = self.auto {
            self.attach(&id, "", through_tab, wait);
        } else {
            self.begin(&id);
        }
        Ok(id)
    }

    fn attach(&mut self, id: &str, parent: &str, tab: bool, waiting: bool) -> String {
        let session = fresh("S");
        self.sessions.insert(session.clone(), Attached { target: id.into(), tab, enabled: HashSet::new() });
        if !tab && let Some(t) = self.targets.get(id) {
            t.desk.borrow_mut().sessions.push(session.clone());
        }
        let info = self.info(id, tab);
        let waiting = waiting && self.targets.get(id).is_some_and(|t| t.start.is_some());
        self.wire.borrow_mut().event(parent, "Target.attachedToTarget", json!({"sessionId": session, "targetInfo": info, "waitingForDebugger": waiting}));
        session
    }

    /// Go where a new page was meant to go, now that someone may be watching.
    fn begin(&mut self, id: &str) {
        let Some(t) = self.targets.get_mut(id) else { return };
        if let Some(url) = t.start.take().filter(|u| u != "about:blank" && !u.is_empty()) {
            if let Err(e) = t.tab.navigate(&url)
                && let Ok(w) = t.tab.world()
            {
                w.host.borrow_mut().note("error", &e);
            }
            self.flush(id);
        }
    }

    fn close(&mut self, id: &str) {
        if self.targets.remove(id).is_none() {
            return;
        }
        let gone: Vec<(String, bool)> = self.sessions.iter().filter(|s| s.1.target == id).map(|(k, s)| (k.clone(), s.tab)).collect();
        let mut c = self.wire.borrow_mut();
        for (s, tab) in gone {
            self.sessions.remove(&s);
            let target = if tab { format!("tab{id}") } else { id.to_string() };
            c.event("", "Target.detachedFromTarget", json!({"sessionId": s, "targetId": target}));
        }
        if self.discover {
            c.event("", "Target.targetDestroyed", json!({"targetId": id}));
        }
    }

    /// Send on what a page has said since last time.
    fn flush(&mut self, id: &str) {
        let Some(t) = self.targets.get_mut(id) else { return };
        let Ok(w) = t.tab.world() else { return };
        let (mut notes, url, exchanges) = {
            let mut h = w.host.borrow_mut();
            // A new document starts a new list.
            t.exchanges = t.exchanges.min(h.exchanges.len());
            let new: Vec<_> = h.exchanges[t.exchanges..].to_vec();
            t.exchanges = h.exchanges.len();
            (std::mem::take(&mut h.notes), h.url.to_string(), new)
        };
        let mut d = t.desk.borrow_mut();
        let known = d.status["url"].as_str().unwrap_or("").to_string();
        if known != url {
            notes.push(Note::Event("Page.navigatedWithinDocument".into(), json!({"frameId": d.frame, "url": url, "navigationType": "historyApi"}).to_string()));
            d.status["url"] = url.clone().into();
        }
        for e in exchanges {
            let id = fresh("R");
            let kind = if e.kind == "script" { "Script" } else { "Fetch" };
            notes.extend(exchange(&d, &id, &e.method, &e.url, kind, e.status, &e.headers, e.bytes, e.error.as_deref()));
            d.bodies.insert(id, e.body);
        }
        let (frame, loader, sessions) = (d.frame.clone(), d.loader.clone(), d.sessions.clone());
        drop(d);
        let moved = t.url != url;
        t.url = url;
        let mut popups = vec![];
        for n in notes {
            match n {
                Note::Reply(n, ok, body) => {
                    let Some((id, session)) = t.asked.remove(&n) else { continue };
                    let body: Value = serde_json::from_str(&body).unwrap_or_default();
                    self.wire.borrow_mut().send(&json!({"id": id, "sessionId": session, if ok { "result" } else { "error" }: body}));
                }
                Note::Event(method, params) => {
                    let params: Value = serde_json::from_str(&params).unwrap_or_default();
                    if method == "Netrai.popup" {
                        popups.push(params["url"].as_str().unwrap_or("about:blank").to_string());
                        continue;
                    }
                    let mut list = vec![(method, params)];
                    if list[0].0 == "Netrai.lifecycle" {
                        let name = list[0].1["name"].clone();
                        let at = seconds();
                        list = vec![("Page.lifecycleEvent".to_string(), json!({"frameId": frame, "loaderId": loader, "name": name, "timestamp": at}))];
                        if name == "DOMContentLoaded" {
                            list.push(("Page.domContentEventFired".into(), json!({"timestamp": at})));
                        } else if name == "load" {
                            list.push(("Page.loadEventFired".into(), json!({"timestamp": at})));
                            for quiet in ["networkAlmostIdle", "networkIdle"] {
                                list.push(("Page.lifecycleEvent".into(), json!({"frameId": frame, "loaderId": loader, "name": quiet, "timestamp": at})));
                            }
                            list.push(("Page.frameStoppedLoading".into(), json!({"frameId": frame})));
                        }
                    }
                    for (method, params) in list {
                        let domain = method.split('.').next().unwrap_or("");
                        for s in &sessions {
                            if self.sessions.get(s).is_some_and(|a| a.enabled.contains(domain)) {
                                self.wire.borrow_mut().event(s, &method, params.clone());
                            }
                        }
                    }
                }
            }
        }
        if moved && self.discover {
            let info = self.info(id, false);
            self.wire.borrow_mut().event("", "Target.targetInfoChanged", json!({"targetInfo": info}));
        }
        let context = self.targets[id].context.clone();
        for url in popups {
            let _ = self.create(&context, Some(id.into()), Some(url));
        }
    }

    /// Give a page a moment to run, and follow it if it goes elsewhere.
    fn pump(&mut self, id: &str) -> bool {
        let Some(t) = self.targets.get_mut(id) else { return false };
        let elapsed = t.last.elapsed().as_secs_f64() * 1000.0;
        t.last = Instant::now();
        let Ok(w) = t.tab.world() else { return false };
        let busy = w.step(elapsed, &mut t.credit);
        if t.tab.leaving() {
            self.flush(id);
            if let Err(e) = self.depart(id, |t| t.follow()) {
                eprintln!("netrai: {e}");
            }
        }
        self.flush(id);
        busy
    }

    /// Navigate, and tell whoever was waiting on the old document that it is gone.
    fn depart<R>(&mut self, id: &str, go: impl FnOnce(&mut Tab) -> Result<R, String>) -> Result<R, String> {
        let t = self.targets.get_mut(id).ok_or("the page was closed")?;
        let before = t.desk.borrow().main;
        let r = go(&mut t.tab);
        t.last = Instant::now();
        if t.desk.borrow().main != before {
            t.exchanges = 0;
            for (_, (id, session)) in t.asked.drain() {
                self.wire.borrow_mut().send(&json!({"id": id, "sessionId": session, "error": {"code": -32000, "message": "Execution context was destroyed."}}));
            }
        }
        r
    }

    fn handle(&mut self, m: &Value) {
        let (id, session) = (m["id"].clone(), m["sessionId"].as_str().unwrap_or("").to_string());
        let method = m["method"].as_str().unwrap_or("").to_string();
        let empty = json!({});
        let p = m.get("params").filter(|p| p.is_object()).unwrap_or(&empty);
        let answer = match self.sessions.get(&session) {
            Some(s) if !s.tab => {
                let target = s.target.clone();
                self.page(&target, &session, &id, &method, p)
            }
            Some(s) => {
                let target = s.target.clone();
                self.tab(&target, &session, &method, p).map(Some)
            }
            None if session.is_empty() => self.root(&method, p).map(Some),
            None => Err((-32001, "Session with given id not found.".into())),
        };
        let mut reply = match answer {
            Ok(None) => return,
            Ok(Some(v)) => json!({"id": id, "result": v}),
            Err((code, message)) => json!({"id": id, "error": {"code": code, "message": message}}),
        };
        if !session.is_empty() {
            reply["sessionId"] = session.into();
        }
        self.wire.borrow_mut().send(&reply);
    }

    fn other(&mut self, method: &str) -> Answer {
        if IGNORED.contains(&method) && self.noted.insert(method.into()) {
            eprintln!("netrai: {method} has no effect here");
        }
        if HARMLESS.contains(&method) || IGNORED.contains(&method) { Ok(json!({})) } else { Err((-32601, format!("'{method}' is not supported by Netrai"))) }
    }

    /// Requests about the browser as a whole.
    fn root(&mut self, method: &str, p: &Value) -> Answer {
        let which = |p: &Value| p["browserContextId"].as_str().unwrap_or(DEFAULT).to_string();
        let target = |p: &Value| p["targetId"].as_str().unwrap_or("").to_string();
        Ok(match method {
            "Browser.getVersion" => json!({"protocolVersion": PROTOCOL, "product": PRODUCT, "revision": "", "userAgent": USER_AGENT, "jsVersion": "QuickJS"}),
            "Browser.close" => {
                self.wire.borrow_mut().open = false;
                json!({})
            }
            "Browser.getWindowForTarget" => json!({"windowId": 1, "bounds": {"left": 0, "top": 0, "width": 1280, "height": 800, "windowState": "normal"}}),
            "Browser.setWindowBounds" => json!({}),
            "Target.setDiscoverTargets" => {
                self.discover = p["discover"] == true;
                if self.discover {
                    for id in self.targets.keys() {
                        let info = self.info(id, false);
                        self.wire.borrow_mut().event("", "Target.targetCreated", json!({"targetInfo": info}));
                    }
                }
                json!({})
            }
            "Target.setAutoAttach" => {
                let through_tab = p["filter"].as_array().is_some_and(|f| f.iter().any(|x| x["type"] == "page" && x["exclude"] == true));
                self.auto = (p["autoAttach"] == true).then_some((p["waitForDebuggerOnStart"] == true, through_tab));
                if self.auto.is_some() {
                    let ids: Vec<String> = self.targets.keys().filter(|id| !self.sessions.values().any(|s| s.target == **id)).cloned().collect();
                    ids.iter().for_each(|id| drop(self.attach(id, "", through_tab, false)));
                }
                json!({})
            }
            "Target.getTargets" => json!({"targetInfos": self.targets.keys().map(|id| self.info(id, false)).collect::<Vec<_>>()}),
            "Target.getTargetInfo" => match target(p) {
                t if self.targets.contains_key(&t) => json!({"targetInfo": self.info(&t, false)}),
                _ => json!({"targetInfo": {"targetId": "browser", "type": "browser", "title": "", "url": "", "attached": true, "canAccessOpener": false}}),
            },
            "Target.getBrowserContexts" => json!({"browserContextIds": self.contexts.keys().collect::<Vec<_>>(), "defaultBrowserContextId": DEFAULT}),
            "Target.createBrowserContext" => {
                let id = fresh("C");
                self.contexts.insert(id.clone(), (Arc::new(self.net.sibling()), Storage::default()));
                json!({"browserContextId": id})
            }
            "Target.disposeBrowserContext" => {
                let id = which(p);
                let pages: Vec<String> = self.targets.iter().filter(|t| t.1.context == id).map(|t| t.0.clone()).collect();
                pages.iter().for_each(|t| self.close(t));
                self.contexts.remove(&id);
                json!({})
            }
            "Target.createTarget" => json!({"targetId": self.create(&which(p), None, p["url"].as_str().map(String::from))?}),
            "Target.closeTarget" => {
                self.close(target(p).trim_start_matches("tab"));
                json!({"success": true})
            }
            "Target.activateTarget" => json!({}),
            "Target.attachToTarget" => {
                let id = target(p);
                if !self.targets.contains_key(&id) {
                    return refuse("No target with given id found");
                }
                json!({"sessionId": self.attach(&id, "", false, false)})
            }
            "Target.detachFromTarget" => {
                let s = p["sessionId"].as_str().unwrap_or("");
                if let Some(a) = self.sessions.remove(s)
                    && let Some(t) = self.targets.get(&a.target)
                {
                    t.desk.borrow_mut().sessions.retain(|x| x != s);
                }
                json!({})
            }
            "Storage.getCookies" => json!({"cookies": self.context(&which(p))?.0.cookie_list(None)}),
            "Storage.setCookies" => {
                let net = self.context(&which(p))?.0;
                for c in p["cookies"].as_array().into_iter().flatten() {
                    net.add_cookie(c).map_err(|e| (-32602, e))?;
                }
                json!({})
            }
            "Storage.clearCookies" => {
                self.context(&which(p))?.0.clear_cookies();
                json!({})
            }
            m => return self.other(m),
        })
    }

    fn tab(&mut self, target: &str, session: &str, method: &str, p: &Value) -> Answer {
        match method {
            "Target.setAutoAttach" if p["autoAttach"] == true => {
                if !self.sessions.values().any(|s| s.target == target && !s.tab) {
                    self.attach(target, session, false, p["waitForDebuggerOnStart"] == true);
                }
                Ok(json!({}))
            }
            "Target.setAutoAttach" | "Runtime.runIfWaitingForDebugger" => Ok(json!({})),
            m if m.starts_with("Target.") || m.starts_with("Browser.") => self.root(m, p),
            m => self.other(m),
        }
    }

    /// Requests about one page. None means that the answer comes later.
    fn page(&mut self, target: &str, session: &str, id: &Value, method: &str, p: &Value) -> Result<Option<Value>, (i64, String)> {
        let (domain, verb) = method.split_once('.').unwrap_or((method, ""));
        if verb == "enable" || method == "Page.setLifecycleEventsEnabled" {
            let first = self.sessions.get_mut(session).is_some_and(|s| s.enabled.insert(if verb == "enable" { domain.into() } else { method.into() }));
            let t = &self.targets[target];
            let d = t.desk.borrow();
            let mut c = self.wire.borrow_mut();
            if first && domain == "Runtime" {
                c.event(session, "Runtime.executionContextCreated", context_info(&d, d.main, "", &t.url));
                for (id, name) in &d.contexts {
                    c.event(session, "Runtime.executionContextCreated", context_info(&d, *id, name, &t.url));
                }
            } else if first && verb != "enable" {
                for name in ["commit", "DOMContentLoaded", "load", "networkAlmostIdle", "networkIdle"] {
                    c.event(session, "Page.lifecycleEvent", json!({"frameId": d.frame, "loaderId": d.loader, "name": name, "timestamp": seconds()}));
                }
            }
            return Ok(Some(json!({})));
        }
        if method == "Runtime.runIfWaitingForDebugger" {
            self.wire.borrow_mut().send(&json!({"id": id, "sessionId": session, "result": {}}));
            self.begin(target);
            return Ok(None);
        }
        let limits = self.limits;
        let Some(t) = self.targets.get_mut(target) else { return refuse("Target closed") };
        let gone = |e: String| (-32000, e);
        Ok(Some(match method {
            "Page.getFrameTree" | "Page.getResourceTree" => {
                // Chrome's address for a page that has yet to go where it was opened for.
                let url = if t.start.as_deref().is_some_and(|s| s != "about:blank") { ":" } else { &t.url };
                json!({"frameTree": {"frame": frame_info(&t.desk.borrow(), url), "resources": []}})
            }
            "Page.createIsolatedWorld" => {
                let name = p["worldName"].as_str().unwrap_or("").to_string();
                let mut d = t.desk.borrow_mut();
                let id = d.contexts.iter().find(|c| c.1 == name).map(|c| c.0);
                let id = id.unwrap_or_else(|| {
                    let id = number();
                    d.contexts.push((id, name.clone()));
                    id
                });
                let info = context_info(&d, id, &name, &t.url);
                drop(d);
                self.wire.borrow_mut().event(session, "Runtime.executionContextCreated", info);
                json!({"executionContextId": id})
            }
            "Page.addScriptToEvaluateOnNewDocument" => {
                let source = p["source"].as_str().unwrap_or("").to_string();
                let script = fresh("I");
                let mut d = t.desk.borrow_mut();
                if let Some(w) = p["worldName"].as_str().filter(|w| !w.is_empty() && !d.worlds.iter().any(|x| x == w)) {
                    d.worlds.push(w.into());
                }
                d.scripts.push((script.clone(), source.clone()));
                drop(d);
                if p["runImmediately"] == true {
                    t.tab.world().map_err(gone)?.cdp(0, "script", &json!({"source": source}).to_string());
                }
                json!({"identifier": script})
            }
            "Page.removeScriptToEvaluateOnNewDocument" => {
                t.desk.borrow_mut().scripts.retain(|s| p["identifier"] != s.0.as_str());
                json!({})
            }
            "Runtime.addBinding" => {
                let (name, world) = (p["name"].as_str().unwrap_or("").to_string(), p["executionContextName"].as_str().unwrap_or("").to_string());
                let mut d = t.desk.borrow_mut();
                d.bindings.push((name.clone(), world.clone()));
                let context = d.contexts.iter().find(|c| c.1 == world).map(|c| c.0);
                drop(d);
                t.tab.world().map_err(gone)?.cdp(0, "bind", &json!({"name": name, "context": context}).to_string());
                json!({})
            }
            "Runtime.removeBinding" => {
                t.desk.borrow_mut().bindings.retain(|b| p["name"] != b.0.as_str());
                json!({})
            }
            "Page.navigate" => {
                let url = p["url"].as_str().unwrap_or("").to_string();
                let before = t.desk.borrow().loader.clone();
                let r = self.depart(target, |t| t.navigate(&url));
                self.flush(target);
                let Some(t) = self.targets.get(target) else { return refuse("Target closed") };
                let d = t.desk.borrow();
                match r {
                    Ok(()) if d.loader == before => json!({"frameId": d.frame}),
                    Ok(()) => json!({"frameId": d.frame, "loaderId": d.loader}),
                    Err(e) => json!({"frameId": d.frame, "loaderId": fresh("L"), "errorText": format!("net::ERR_FAILED ({e})")}),
                }
            }
            "Page.reload" => {
                let url = t.url.clone();
                self.depart(target, |t| t.reload(&url)).map_err(gone)?;
                self.flush(target);
                json!({})
            }
            "Page.getNavigationHistory" => {
                let w = t.tab.world().map_err(gone)?;
                let h = w.host.borrow();
                let list: Vec<Value> = h.entries.iter().enumerate().map(|(i, u)| json!({"id": i, "url": u, "userTypedURL": u, "title": "", "transitionType": "link"})).collect();
                json!({"currentIndex": h.index, "entries": list})
            }
            "Page.navigateToHistoryEntry" => {
                let index = t.tab.world().map_err(gone)?.host.borrow().index as i64;
                let by = p["entryId"].as_i64().unwrap_or(index) - index;
                self.wire.borrow_mut().send(&json!({"id": id, "sessionId": session, "result": {}}));
                let r = self.depart(target, |t| t.travel(by as i32));
                self.flush(target);
                if let Err(e) = r {
                    eprintln!("netrai: {e}");
                }
                return Ok(None);
            }
            "Page.close" => {
                self.close(target);
                return Ok(None);
            }
            "Page.handleJavaScriptDialog" => return refuse("No dialog is showing"),
            "Page.getLayoutMetrics" => {
                let w = t.tab.world().map_err(gone)?;
                let mut h = w.host.borrow_mut();
                h.fresh();
                let (v, (x, y)) = (h.view, h.scroll);
                let (width, height) = h.layout().map_or((v.width as f64, v.height as f64), |l| l.size());
                let port = json!({"pageX": x, "pageY": y, "clientWidth": v.width, "clientHeight": v.height});
                let visual = json!({"offsetX": 0, "offsetY": 0, "pageX": x, "pageY": y, "clientWidth": v.width, "clientHeight": v.height, "scale": 1, "zoom": 1});
                let all = json!({"x": 0, "y": 0, "width": width.ceil(), "height": height.ceil()});
                json!({"layoutViewport": port, "visualViewport": visual, "contentSize": all, "cssLayoutViewport": port, "cssVisualViewport": visual, "cssContentSize": all})
            }
            "Page.captureScreenshot" => {
                if p["format"].as_str().is_some_and(|f| f != "png") {
                    return refuse("Netrai takes screenshots as PNG only");
                }
                let w = t.tab.world().map_err(gone)?;
                let mut h = w.host.borrow_mut();
                h.fresh();
                let (x, y) = h.scroll;
                let l = h.layout().ok_or((-32000, "this page could not be laid out".to_string()))?;
                let n = |k: &str| p["clip"][k].as_f64().unwrap_or(0.0);
                let area = if p["clip"].is_object() {
                    Rect { x: n("x") - x, y: n("y") - y, width: n("width"), height: n("height") }
                } else if p["captureBeyondViewport"] == true {
                    l.whole()
                } else {
                    l.window()
                };
                json!({"data": B64.encode(l.png(area).map_err(gone)?)})
            }
            "Emulation.setDeviceMetricsOverride" | "Emulation.clearDeviceMetricsOverride" => {
                let d = View::default();
                let n = |k: &str, or: u32| p[k].as_u64().filter(|&n| n > 0).map_or(or, |n| n.min(8000) as u32);
                let scale = p["deviceScaleFactor"].as_f64().filter(|&s| s > 0.0).unwrap_or(1.0) as f32;
                let v = View { width: n("width", d.width), height: n("height", d.height), scale: scale.min(4.0) };
                if v != t.tab.view {
                    t.tab.view = v;
                    let w = t.tab.world().map_err(gone)?;
                    w.host.borrow_mut().view = v;
                    w.cdp(0, "script", r#"{"source":"dispatchEvent(new Event('resize'))"}"#);
                }
                json!({})
            }
            "Network.getResponseBody" => match t.desk.borrow().bodies.get(p["requestId"].as_str().unwrap_or("")) {
                Some(b) => match std::str::from_utf8(b) {
                    Ok(s) => json!({"body": s, "base64Encoded": false}),
                    Err(_) => json!({"body": B64.encode(b), "base64Encoded": true}),
                },
                None => return refuse("No resource with given identifier found"),
            },
            "Network.setExtraHTTPHeaders" => {
                let list = p["headers"].as_object().into_iter().flatten().map(|(k, v)| (k.clone(), v.as_str().unwrap_or("").to_string())).collect();
                t.tab.net().set_extra_headers(list);
                json!({})
            }
            "Network.getCookies" => {
                let urls: Vec<String> = p["urls"].as_array().map(|u| u.iter().filter_map(|u| u.as_str().map(String::from)).collect()).unwrap_or_else(|| vec![t.url.clone()]);
                json!({"cookies": t.tab.net().cookie_list(Some(&urls))})
            }
            "Network.setCookie" | "Network.setCookies" => {
                let one = [p.clone()];
                for c in p["cookies"].as_array().map_or(&one[..], |l| &l[..]) {
                    t.tab.net().add_cookie(c).map_err(|e| (-32602, e))?;
                }
                json!({"success": true})
            }
            "Network.deleteCookies" => {
                let text = |k: &str| p[k].as_str().map(String::from);
                let host = text("domain").or_else(|| text("url").and_then(|u| url::Url::parse(&u).ok()?.host_str().map(String::from)));
                t.tab.net().delete_cookies(&text("name").unwrap_or_default(), host.as_deref(), p["path"].as_str());
                json!({})
            }
            "Network.clearBrowserCookies" => {
                t.tab.net().clear_cookies();
                json!({})
            }
            "Page.printToPDF" => return refuse("Netrai does not make PDFs"),
            "Fetch.enable" => {
                // Playwright does not pass this refusal on to its caller, so say it here too.
                if self.noted.insert(method.into()) {
                    eprintln!("netrai: requests cannot be intercepted, so page.route() will not see any");
                }
                return refuse("Netrai does not intercept requests, so routing them is not supported");
            }
            "Target.setAutoAttach" => json!({}),
            "Target.getTargetInfo" => json!({"targetInfo": self.info(target, false)}),
            "Runtime.evaluate" | "Runtime.callFunctionOn" | "Runtime.getProperties" | "Runtime.releaseObject" | "Runtime.releaseObjectGroup" | "DOM.describeNode" | "DOM.resolveNode"
            | "DOM.requestNode" | "DOM.getDocument" | "DOM.querySelector" | "DOM.querySelectorAll" | "DOM.getOuterHTML" | "DOM.focus" | "DOM.getContentQuads" | "DOM.getBoxModel"
            | "DOM.scrollIntoViewIfNeeded" | "DOM.setFileInputFiles" => {
                let mut p = p.clone();
                {
                    let d = t.desk.borrow();
                    let context = p.get("contextId").or_else(|| p.get("executionContextId")).and_then(|c| c.as_u64());
                    let known = context.is_none_or(|c| c == d.main || d.contexts.iter().any(|x| x.0 == c));
                    let serial = p["objectId"].as_str().and_then(|o| o.split('.').next()?.parse::<u64>().ok());
                    if !known || serial.is_some_and(|s| s != d.main) {
                        return if method == "Runtime.releaseObject" { Ok(Some(json!({}))) } else { refuse("Cannot find context with specified id") };
                    }
                }
                if method == "DOM.setFileInputFiles" {
                    let mut files = vec![];
                    for f in p["files"].as_array().into_iter().flatten().filter_map(|f| f.as_str()) {
                        let data = std::fs::read(f).map_err(|e| (-32000, format!("cannot read {f}: {e}")))?;
                        let name = std::path::Path::new(f).file_name().map(|n| n.to_string_lossy().into_owned());
                        files.push(json!({"name": name, "data": B64.encode(data)}));
                    }
                    p["files"] = files.into();
                }
                let n = number();
                t.asked.insert(n, (id.clone(), session.into()));
                if p["awaitPromise"] == true {
                    t.credit = limits.settle;
                }
                t.tab.world().map_err(gone)?.cdp(n, method, &p.to_string());
                self.flush(target);
                return Ok(None);
            }
            "Input.dispatchMouseEvent" | "Input.dispatchKeyEvent" | "Input.insertText" => {
                let w = t.tab.world().map_err(gone)?;
                if let (Some(x), Some(y)) = (p["x"].as_f64(), p["y"].as_f64()) {
                    let mut h = w.host.borrow_mut();
                    h.fresh();
                    h.pointer = Some((x, y));
                    if let Some(l) = h.layout() {
                        l.hover(x, y);
                    }
                }
                w.cdp(0, method, &p.to_string());
                t.credit = limits.settle;
                // Answer only once the page has reacted, and gone wherever that led.
                self.pump(target);
                json!({})
            }
            m if m.starts_with("Target.") || m.starts_with("Browser.") || m.starts_with("Storage.") => self.root(m, p)?,
            m => self.other(m)?,
        }))
    }

    fn run(&mut self) {
        while self.wire.borrow().open {
            let ids: Vec<String> = self.targets.keys().cloned().collect();
            let mut busy = false;
            for id in ids {
                busy |= self.pump(&id);
            }
            let wait = if busy || !self.wire.borrow().inbox.is_empty() { 1 } else { 10 };
            if self.wire.borrow().inbox.is_empty() {
                self.wire.borrow_mut().receive(Duration::from_millis(wait));
            }
            loop {
                let Some(m) = self.wire.borrow_mut().inbox.pop_front() else { break };
                self.handle(&m);
            }
        }
    }
}

// ------------------------------------------------------------------ server

/// Read a request's head without consuming it, so a WebSocket can still be made of it.
fn peek(s: &TcpStream) -> Option<String> {
    let mut buf = vec![0; 16 * 1024];
    let start = Instant::now();
    s.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
    while start.elapsed() < Duration::from_secs(5) {
        let n = s.peek(&mut buf).ok().filter(|&n| n > 0)?;
        let text = String::from_utf8_lossy(&buf[..n]);
        if let Some((head, _)) = text.split_once("\r\n\r\n") {
            return Some(head.to_string());
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    None
}

fn local(host: &str) -> bool {
    let name = host.rsplit_once(':').map_or(host, |(h, p)| if p.chars().all(|c| c.is_ascii_digit()) { h } else { host });
    name.eq_ignore_ascii_case("localhost") || name.trim_matches(['[', ']']).parse::<std::net::IpAddr>().is_ok()
}

fn client(mut s: TcpStream, address: &str, net: Arc<Net>, session: Option<String>, limits: Limits) -> Result<(), String> {
    let Some(head) = peek(&s) else { return Ok(()) };
    let field = |name: &str| head.lines().skip(1).find_map(|l| l.split_once(':').filter(|(k, _)| k.trim().eq_ignore_ascii_case(name)).map(|(_, v)| v.trim().to_string()));
    // A web page open elsewhere on this computer must not be able to take over.
    let safe = field("origin").is_none() && field("host").is_none_or(|h| local(&h));
    if safe && field("upgrade").is_some_and(|u| u.eq_ignore_ascii_case("websocket")) {
        let _ = s.set_nodelay(true);
        let ws = tungstenite::accept(s).map_err(|e| e.to_string())?;
        let storage = Storage::default();
        let mut saved = session.map(|p| Session::open(&p, &net, &storage)).transpose()?;
        let wire = Rc::new(RefCell::new(Conn { ws, inbox: VecDeque::new(), open: true }));
        let mut b = Browser {
            wire, net: net.clone(), storage: storage.clone(), limits, contexts: BTreeMap::new(), targets: BTreeMap::new(), sessions: BTreeMap::new(), auto: None, discover: false, noted: HashSet::new(),
        };
        b.create(DEFAULT, None, None).map_err(|e| e.1)?;
        b.run();
        if let Some(f) = &mut saved {
            f.save(&net, &storage)?;
        }
        return Ok(());
    }
    let mut rest = vec![0; head.len() + 4];
    let _ = s.read_exact(&mut rest);
    let path = head.split(' ').nth(1).unwrap_or("/").trim_end_matches('/');
    let socket = format!("ws://{address}/devtools/browser/netrai");
    let (status, body) = match path {
        _ if !safe => ("403 Forbidden", json!({"error": "requests from web pages are refused"})),
        "/json/version" => ("200 OK", json!({"Browser": PRODUCT, "Protocol-Version": PROTOCOL, "User-Agent": USER_AGENT, "webSocketDebuggerUrl": socket})),
        "/json" | "/json/list" => ("200 OK", json!([])),
        _ => ("404 Not Found", json!({"error": "connect Playwright or Puppeteer here, or see /json/version"})),
    };
    let body = body.to_string();
    write!(s, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).map_err(|e| e.to_string())
}

pub fn serve(port: u16, net: Arc<Net>, session: Option<String>, limits: Limits, stack: usize) -> Result<(), String> {
    let listener = TcpListener::bind(("127.0.0.1", port)).map_err(|e| format!("cannot listen on port {port}: {e}"))?;
    let address = listener.local_addr().map_err(|e| e.to_string())?.to_string();
    if let Err(e) = crate::layout::check_fonts() {
        eprintln!("netrai: {e}");
    }
    println!("Netrai is listening on http://{address}");
    let _ = std::io::stdout().flush();
    for s in listener.incoming().flatten() {
        let (net, session, address) = (net.clone(), session.clone(), address.clone());
        let work = move || {
            if let Err(e) = client(s, &address, net, session, limits) {
                eprintln!("netrai: {e}");
            }
        };
        if let Err(e) = std::thread::Builder::new().stack_size(stack).spawn(work) {
            eprintln!("netrai: could not serve a client: {e}");
        }
    }
    Ok(())
}
