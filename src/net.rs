//! HTTP with cookies, a private-network guard, CORS for page scripts, and tapes.

use base64::{Engine, prelude::BASE64_STANDARD as B64};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::io::{BufRead, BufReader, Write};
use std::net::IpAddr;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use ureq::config::Config;
use ureq::unversioned::resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver};
use ureq::unversioned::transport::{DefaultConnector, NextTimeout};
use url::{Host, Url};

const MAX_BODY: u64 = 32 * 1024 * 1024;
const MAX_REDIRECTS: usize = 20;
pub const USER_AGENT: &str = concat!("Mozilla/5.0 (compatible; Netrai/", env!("CARGO_PKG_VERSION"), ")");

pub type Headers = Vec<(String, String)>;

#[derive(Debug, Clone, Default)]
pub struct Request {
    pub method: String,
    pub url: String,
    pub headers: Headers,
    pub body: Vec<u8>,
}

impl Request {
    pub fn get(url: &str) -> Self {
        Request { method: "GET".into(), url: url.into(), ..Default::default() }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Response {
    pub url: String,
    pub status: u16,
    pub headers: Headers,
    pub body: Vec<u8>,
    pub redirected: bool,
}

impl Response {
    pub fn header(&self, name: &str) -> Option<&str> {
        header(&self.headers, name)
    }

    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }

    /// Body as text: byte order mark, then header charset, then `<meta charset>`.
    pub fn text(&self) -> String {
        let from_header = self.header("content-type").and_then(charset);
        let head = String::from_utf8_lossy(&self.body[..self.body.len().min(1024)]).to_lowercase();
        let is_html = self.header("content-type").is_none_or(|t| t.contains("html"));
        let label = from_header.or_else(|| if is_html { charset(&head) } else { None });
        let enc = label.and_then(|l| encoding_rs::Encoding::for_label(l.as_bytes())).unwrap_or(encoding_rs::UTF_8);
        enc.decode(&self.body).0.into_owned()
    }
}

fn charset(s: &str) -> Option<String> {
    let lower = s.to_ascii_lowercase();
    let rest = lower.split_once("charset=")?.1.trim_start_matches(['"', '\'']);
    let end = rest.find(|c: char| !(c.is_ascii_alphanumeric() || "-_:".contains(c))).unwrap_or(rest.len());
    Some(rest[..end].to_string())
}

fn header<'a>(h: &'a Headers, name: &str) -> Option<&'a str> {
    h.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
}

/// Who is asking, which decides what cookies go along.
#[derive(Debug, Clone, Default)]
pub struct Initiator {
    /// URL of the page that caused the request. None when the user or agent did.
    pub page: Option<String>,
    pub navigation: bool,
    pub omit_cookies: bool,
}

// ---------------------------------------------------------------- cookies

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
enum SameSite {
    Strict,
    Lax,
    None,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Cookie {
    name: String,
    value: String,
    domain: String,
    host_only: bool,
    path: String,
    secure: bool,
    http_only: bool,
    same_site: SameSite,
    expires: Option<SystemTime>,
}

#[derive(Debug, Default)]
struct Jar(Vec<Cookie>);

fn domain_match(host: &str, domain: &str) -> bool {
    host == domain || (host.ends_with(domain) && host[..host.len() - domain.len()].ends_with('.') && host.parse::<IpAddr>().is_err())
}

fn path_match(path: &str, prefix: &str) -> bool {
    path.strip_prefix(prefix).is_some_and(|r| r.is_empty() || prefix.ends_with('/') || r.starts_with('/'))
}

/// Registrable domain, or the host itself for IPs and single-label names.
fn site(u: &Url) -> String {
    let host = u.host_str().unwrap_or("").to_string();
    let reg = if matches!(u.host(), Some(Host::Domain(_))) { psl::domain_str(&host).map(String::from) } else { None };
    format!("{}://{}", u.scheme(), reg.unwrap_or(host))
}

fn secure_context(u: &Url) -> bool {
    u.scheme() == "https" || matches!(u.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
}

impl Jar {
    fn store(&mut self, u: &Url, line: &str, from_script: bool, now: SystemTime) {
        let host = u.host_str().unwrap_or("").to_string();
        let mut parts = line.split(';');
        let Some((name, value)) = parts.next().and_then(|p| p.split_once('=')) else { return };
        let default_path = match u.path().rfind('/') {
            Some(0) | None => "/",
            Some(i) => &u.path()[..i],
        };
        let mut c = Cookie {
            name: name.trim().into(),
            value: value.trim().into(),
            domain: host.clone(),
            host_only: true,
            path: default_path.into(),
            secure: false,
            http_only: false,
            same_site: SameSite::Lax,
            expires: None,
        };
        let mut max_age = None;
        for p in parts {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            let v = v.trim();
            match k.trim().to_ascii_lowercase().as_str() {
                "domain" if !v.is_empty() => {
                    c.domain = v.trim_start_matches('.').to_ascii_lowercase();
                    c.host_only = false;
                }
                "path" if v.starts_with('/') => c.path = v.into(),
                "secure" => c.secure = true,
                "httponly" => c.http_only = true,
                "samesite" => {
                    c.same_site = match v.to_ascii_lowercase().as_str() {
                        "strict" => SameSite::Strict,
                        "none" => SameSite::None,
                        _ => SameSite::Lax,
                    }
                }
                "expires" => c.expires = httpdate::parse_http_date(&v.replace('-', " ")).ok(),
                "max-age" => max_age = v.parse::<i64>().ok(),
                _ => {}
            }
        }
        if let Some(s) = max_age {
            c.expires = Some(if s <= 0 { UNIX_EPOCH } else { now + Duration::from_secs(s.min(400 * 86400) as u64) });
        }
        if !c.host_only {
            if c.domain == host {
                // `Domain=` naming a public suffix is only honoured for that exact host.
                c.host_only = psl::domain_str(&host).is_none();
            } else if !domain_match(&host, &c.domain) || psl::domain_str(&c.domain).is_none() {
                return;
            }
        }
        let bad_prefix = (c.name.starts_with("__Secure-") && !c.secure)
            || (c.name.starts_with("__Host-") && !(c.secure && c.host_only && c.path == "/"));
        if c.name.is_empty()
            || bad_prefix
            || (c.secure && !secure_context(u))
            || (c.same_site == SameSite::None && !c.secure)
            || (from_script && c.http_only)
        {
            return;
        }
        let same = |o: &Cookie| o.name == c.name && o.domain == c.domain && o.path == c.path;
        if from_script && self.0.iter().any(|o| same(o) && o.http_only) {
            return;
        }
        self.0.retain(|o| !same(o));
        if c.expires.is_none_or(|e| e > now) {
            self.0.push(c);
        }
    }

    fn header(&self, u: &Url, who: &Initiator, safe_method: bool, from_script: bool, now: SystemTime) -> String {
        let host = u.host_str().unwrap_or("");
        let same_site = who.page.as_ref().and_then(|p| Url::parse(p).ok()).is_none_or(|p| site(&p) == site(u));
        let mut hit: Vec<&Cookie> = self
            .0
            .iter()
            .filter(|c| if c.host_only { host == c.domain } else { domain_match(host, &c.domain) })
            .filter(|c| path_match(u.path(), &c.path))
            .filter(|c| !c.secure || secure_context(u))
            .filter(|c| !(from_script && c.http_only))
            .filter(|c| c.expires.is_none_or(|e| e > now))
            .filter(|c| match c.same_site {
                SameSite::None => true,
                SameSite::Lax => same_site || (who.navigation && safe_method),
                SameSite::Strict => same_site,
            })
            .collect();
        hit.sort_by_key(|c| std::cmp::Reverse(c.path.len()));
        hit.iter().map(|c| format!("{}={}", c.name, c.value)).collect::<Vec<_>>().join("; ")
    }
}

// ------------------------------------------------------- private-network guard

/// True for addresses reachable from anywhere, as opposed to loopback, LAN,
/// link-local (including cloud metadata services) and other special ranges.
pub fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            let [a, b, c, _] = v.octets();
            !(v.is_loopback()
                || v.is_private()
                || v.is_link_local()
                || v.is_broadcast()
                || v.is_documentation()
                || v.is_multicast()
                || a == 0
                || a >= 240
                || (a == 100 && (64..128).contains(&b))
                || (a == 198 && (18..20).contains(&b))
                || (a == 192 && b == 0 && c == 0))
        }
        IpAddr::V6(v) => {
            if let Some(v4) = v.to_ipv4_mapped() {
                return is_public(IpAddr::V4(v4));
            }
            let s = v.segments();
            let embedded = |hi: u16, lo: u16| is_public(IpAddr::from([(hi >> 8) as u8, hi as u8, (lo >> 8) as u8, lo as u8]));
            match s {
                [0x64, 0xff9b, 0, 0, 0, 0, hi, lo] | [0x2002, hi, lo, ..] => embedded(hi, lo),
                _ => (s[0] & 0xe000) == 0x2000 && !(s[0] == 0x2001 && s[1] == 0xdb8),
            }
        }
    }
}

#[derive(Debug, Default)]
struct GuardedResolver {
    inner: DefaultResolver,
    /// The configured proxy may itself be local, so it is exempt.
    proxy: Option<(String, u16)>,
}

impl Resolver for GuardedResolver {
    fn resolve(&self, uri: &ureq::http::Uri, config: &Config, t: NextTimeout) -> Result<ResolvedSocketAddrs, ureq::Error> {
        let found = self.inner.resolve(uri, config, t)?;
        if let Some((h, p)) = &self.proxy
            && uri.host() == Some(h)
            && found.first().is_some_and(|a| a.port() == *p)
        {
            return Ok(found);
        }
        if let Some(a) = found.iter().find(|a| !is_public(a.ip())) {
            return Err(ureq::Error::Io(std::io::Error::other(blocked(&a.ip().to_string()))));
        }
        Ok(found)
    }
}

fn blocked(what: &str) -> String {
    format!("{what} is on a private network; pass --allow-private to permit it")
}

// ------------------------------------------------------------------- tapes

#[derive(Serialize, Deserialize)]
struct TapeHead {
    netrai_tape: u32,
    epoch_ms: u64,
}

#[derive(Serialize, Deserialize)]
struct Entry {
    method: String,
    url: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    request_body: String,
    status: u16,
    headers: Headers,
    body: String,
}

type Key = (String, String, String);

enum Tape {
    Off,
    Record(File),
    Replay(HashMap<Key, VecDeque<Entry>>),
}

pub struct Options {
    pub allow_private: bool,
    pub timeout: Duration,
    /// Least time between page loads from one host.
    pub pace: Duration,
    pub robots: bool,
    pub record: Option<String>,
    pub replay: Option<String>,
}

pub struct Net {
    agent: ureq::Agent,
    allow_private: bool,
    pace: Duration,
    /// When each host may next be visited.
    turns: Mutex<HashMap<String, Instant>>,
    robots: Option<Mutex<HashMap<String, String>>>,
    jar: Mutex<Jar>,
    tape: Arc<Mutex<Tape>>,
    /// Sent with every request, on a client's orders.
    extra: Mutex<Headers>,
    pub replaying: bool,
    /// Wall-clock start of the session; a replay reuses the recorded one.
    pub epoch_ms: u64,
}

impl Net {
    pub fn new(o: Options) -> Result<Self, String> {
        let mut epoch_ms = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
        let replaying = o.replay.is_some();
        let tape = if let Some(p) = o.replay {
            let (head, t) = load_tape(Path::new(&p)).map_err(|e| format!("cannot read tape {p}: {e}"))?;
            epoch_ms = head.epoch_ms;
            t
        } else if let Some(p) = o.record {
            let mut f = create_private(&p).map_err(|e| format!("cannot write tape {p}: {e}"))?;
            write_line(&mut f, &TapeHead { netrai_tape: 1, epoch_ms }).map_err(|e| e.to_string())?;
            Tape::Record(f)
        } else {
            Tape::Off
        };
        let proxy = ureq::Proxy::try_from_env();
        let config = Config::builder()
            .http_status_as_error(false)
            .max_redirects(0)
            .allow_non_standard_methods(true)
            .timeout_global(Some(o.timeout))
            .user_agent(USER_AGENT)
            .proxy(proxy.clone())
            .tls_config(ureq::tls::TlsConfig::builder().root_certs(ureq::tls::RootCerts::PlatformVerifier).build())
            .build();
        let agent = if o.allow_private {
            config.new_agent()
        } else {
            let proxy = proxy.map(|p| (p.host().to_string(), p.port()));
            ureq::Agent::with_parts(config, DefaultConnector::default(), GuardedResolver { proxy, ..Default::default() })
        };
        Ok(Net {
            agent,
            allow_private: o.allow_private,
            pace: o.pace,
            turns: Default::default(),
            robots: o.robots.then(Default::default),
            jar: Default::default(), tape: Arc::new(Mutex::new(tape)), extra: Default::default(), replaying, epoch_ms })
    }

    /// The same network and tape with cookies of its own.
    pub fn sibling(&self) -> Net {
        Net {
            agent: self.agent.clone(), allow_private: self.allow_private, pace: self.pace, turns: Default::default(), robots: self.robots.as_ref().map(|_| Default::default()),
            jar: Default::default(), tape: self.tape.clone(), extra: Default::default(), replaying: self.replaying, epoch_ms: self.epoch_ms,
        }
    }

    pub fn set_extra_headers(&self, h: Headers) {
        *self.extra.lock().unwrap() = h;
    }

    /// Cookies as DevTools describes them, optionally only those some addresses would get.
    pub fn cookie_list(&self, urls: Option<&[String]>) -> Vec<serde_json::Value> {
        let now = self.now();
        let urls: Option<Vec<Url>> = urls.map(|l| l.iter().filter_map(|u| Url::parse(u).ok()).collect());
        let wanted = |c: &&Cookie| {
            urls.as_ref().is_none_or(|l| {
                l.iter().any(|u| {
                    let host = u.host_str().unwrap_or("");
                    (if c.host_only { host == c.domain } else { domain_match(host, &c.domain) }) && path_match(u.path(), &c.path) && (!c.secure || secure_context(u))
                })
            })
        };
        let jar = self.jar.lock().unwrap();
        let live = jar.0.iter().filter(|c| c.expires.is_none_or(|e| e > now)).filter(wanted);
        live.map(|c| {
            let expires = c.expires.and_then(|e| e.duration_since(UNIX_EPOCH).ok()).map_or(-1.0, |d| d.as_secs_f64());
            serde_json::json!({
                "name": c.name, "value": c.value, "domain": if c.host_only { c.domain.clone() } else { format!(".{}", c.domain) }, "path": c.path, "expires": expires,
                "size": c.name.len() + c.value.len(), "httpOnly": c.http_only, "secure": c.secure, "session": c.expires.is_none(), "sameSite": format!("{:?}", c.same_site),
                "priority": "Medium", "sourceScheme": if c.secure { "Secure" } else { "NonSecure" }, "sourcePort": 443,
            })
        })
        .collect()
    }

    pub fn add_cookie(&self, v: &serde_json::Value) -> Result<(), String> {
        let text = |k: &str| v[k].as_str().map(String::from);
        let url = text("url").and_then(|u| Url::parse(&u).ok());
        let host = url.as_ref().and_then(|u| u.host_str().map(String::from));
        let domain = text("domain").or(host).ok_or("a cookie needs a url or a domain")?;
        let c = Cookie {
            name: text("name").ok_or("a cookie needs a name")?,
            value: text("value").unwrap_or_default(),
            host_only: !domain.starts_with('.'),
            domain: domain.trim_start_matches('.').to_ascii_lowercase(),
            path: text("path").unwrap_or_else(|| "/".into()),
            secure: v["secure"].as_bool().unwrap_or_else(|| url.is_some_and(|u| u.scheme() == "https")),
            http_only: v["httpOnly"] == true,
            same_site: match v["sameSite"].as_str() {
                Some("Strict") => SameSite::Strict,
                Some("None") => SameSite::None,
                _ => SameSite::Lax,
            },
            expires: v["expires"].as_f64().filter(|&e| e >= 0.0).and_then(|e| Some(UNIX_EPOCH + Duration::try_from_secs_f64(e).ok()?)),
        };
        let mut jar = self.jar.lock().unwrap();
        jar.0.retain(|o| !(o.name == c.name && o.domain == c.domain && o.path == c.path));
        jar.0.push(c);
        Ok(())
    }

    pub fn delete_cookies(&self, name: &str, host: Option<&str>, path: Option<&str>) {
        let host = host.map(|h| h.trim_start_matches('.'));
        self.jar.lock().unwrap().0.retain(|c| c.name != name || host.is_some_and(|h| h != c.domain && !domain_match(h, &c.domain)) || path.is_some_and(|p| p != c.path));
    }

    pub fn clear_cookies(&self) {
        self.jar.lock().unwrap().0.clear();
    }

    fn now(&self) -> SystemTime {
        if self.replaying { UNIX_EPOCH + Duration::from_millis(self.epoch_ms) } else { SystemTime::now() }
    }

    pub fn cookies_for_script(&self, url: &str) -> String {
        match Url::parse(url) {
            Ok(u) => self.jar.lock().unwrap().header(&u, &Initiator::default(), true, true, self.now()),
            Err(_) => String::new(),
        }
    }

    /// Every cookie held, for a session file.
    pub fn cookies(&self) -> serde_json::Value {
        serde_json::json!(self.jar.lock().unwrap().0)
    }

    pub fn restore_cookies(&self, v: &serde_json::Value) -> Result<(), String> {
        self.jar.lock().unwrap().0 = Vec::deserialize(v).map_err(|e| format!("bad cookies: {e}"))?;
        Ok(())
    }

    pub fn set_cookie_from_script(&self, url: &str, line: &str) {
        if let Ok(u) = Url::parse(url) {
            self.jar.lock().unwrap().store(&u, line, true, self.now());
        }
    }

    /// Load a document: robots.txt, pacing, and one retry when told to slow down.
    pub fn navigate(&self, req: Request, who: &Initiator, patience: Duration) -> Result<Response, String> {
        let url = Url::parse(&req.url).map_err(|e| format!("bad URL {}: {e}", req.url))?;
        if let Some(cache) = &self.robots {
            let origin = url.origin().ascii_serialization();
            let known = cache.lock().unwrap().get(&origin).cloned();
            let rules = match known {
                Some(r) => r,
                None => {
                    let r = self.fetch(Request::get(&format!("{origin}/robots.txt")), &Initiator { omit_cookies: true, ..Default::default() });
                    let r = r.ok().filter(|r| r.ok()).map(|r| r.text()).unwrap_or_default();
                    cache.lock().unwrap().insert(origin, r.clone());
                    r
                }
            };
            if !robots_allow(&rules, &url[url::Position::BeforePath..url::Position::AfterQuery]) {
                return Err(format!("robots.txt does not allow {url}"));
            }
        }
        self.wait_turn(&url);
        let r = self.fetch(req.clone(), who)?;
        let wait = r.header("retry-after").and_then(|s| s.trim().parse().ok()).map(Duration::from_secs);
        match wait {
            Some(w) if matches!(r.status, 429 | 503) && req.method == "GET" && w <= patience && !self.replaying => {
                std::thread::sleep(w);
                self.fetch(req, who)
            }
            _ => Ok(r),
        }
    }

    fn wait_turn(&self, url: &Url) {
        if self.pace.is_zero() || self.replaying {
            return;
        }
        let now = Instant::now();
        let at = {
            let mut turns = self.turns.lock().unwrap();
            let slot = turns.entry(url.host_str().unwrap_or("").into()).or_insert(now);
            let at = (*slot).max(now);
            *slot = at + self.pace;
            at
        };
        std::thread::sleep(at - now);
    }

    /// Follow redirects, applying cookies at every hop.
    pub fn fetch(&self, mut req: Request, who: &Initiator) -> Result<Response, String> {
        let mut url = Url::parse(&req.url).map_err(|e| format!("bad URL {}: {e}", req.url))?;
        for hop in 0..=MAX_REDIRECTS {
            let fragment = url.fragment().map(String::from);
            let mut resp = self.hop(&req, &url, who)?;
            let location = resp.header("location").map(String::from);
            let Some(loc) = location.filter(|_| matches!(resp.status, 301 | 302 | 303 | 307 | 308)) else {
                resp.url = url.to_string();
                resp.redirected = hop > 0;
                return Ok(resp);
            };
            let mut next = url.join(&loc).map_err(|e| format!("bad redirect to {loc}: {e}"))?;
            if next.fragment().is_none() {
                next.set_fragment(fragment.as_deref());
            }
            if resp.status == 303 && req.method != "HEAD" || (matches!(resp.status, 301 | 302) && req.method == "POST") {
                req.method = "GET".into();
                req.body.clear();
                req.headers.retain(|(k, _)| !k.eq_ignore_ascii_case("content-type"));
            }
            if next.origin() != url.origin() {
                req.headers.retain(|(k, _)| !k.eq_ignore_ascii_case("authorization"));
            }
            url = next;
        }
        Err(format!("too many redirects from {}", req.url))
    }

    fn hop(&self, req: &Request, url: &Url, who: &Initiator) -> Result<Response, String> {
        if !matches!(url.scheme(), "http" | "https") {
            return Err(format!("{}: URLs are not supported, only http and https", url.scheme()));
        }
        let mut wire = url.clone();
        wire.set_fragment(None);
        let body_key = if req.body.is_empty() { String::new() } else { B64.encode(&req.body) };
        let resp = if let Tape::Replay(m) = &mut *self.tape.lock().unwrap() {
            let q = m
                .get_mut(&(req.method.clone(), wire.to_string(), body_key.clone()))
                .ok_or_else(|| format!("{} {wire} is not on the tape", req.method))?;
            let e = if q.len() > 1 { q.pop_front().unwrap() } else { let e = &q[0]; Entry { headers: e.headers.clone(), body: e.body.clone(), method: String::new(), url: String::new(), request_body: String::new(), status: e.status } };
            Response { status: e.status, headers: e.headers, body: B64.decode(e.body).map_err(|e| format!("damaged tape: {e}"))?, ..Default::default() }
        } else {
            Response::default()
        };
        let resp = if self.replaying {
            resp
        } else {
            match self.send(req, &wire, who) {
                // Servers drop idle or busy connections; asking again is safe when nothing changes.
                Err(e) if req.method == "GET" && e.contains("reset by peer") => {
                    std::thread::sleep(Duration::from_millis(300));
                    self.send(req, &wire, who)?
                }
                r => r?,
            }
        };
        if let Tape::Record(f) = &mut *self.tape.lock().unwrap() {
            let e = Entry {
                method: req.method.clone(),
                url: wire.to_string(),
                request_body: body_key,
                status: resp.status,
                headers: resp.headers.clone(),
                body: B64.encode(&resp.body),
            };
            write_line(f, &e).map_err(|e| format!("cannot write tape: {e}"))?;
        }
        if !who.omit_cookies {
            let mut jar = self.jar.lock().unwrap();
            for (_, v) in resp.headers.iter().filter(|(k, _)| k.eq_ignore_ascii_case("set-cookie")) {
                jar.store(url, v, false, self.now());
            }
        }
        Ok(resp)
    }

    fn send(&self, req: &Request, url: &Url, who: &Initiator) -> Result<Response, String> {
        if !self.allow_private {
            // Behind a proxy the resolver never sees the target, so check what the URL itself says.
            let local = match url.host() {
                Some(Host::Ipv4(ip)) => !is_public(ip.into()),
                Some(Host::Ipv6(ip)) => !is_public(ip.into()),
                Some(Host::Domain(h)) => {
                    let h = h.trim_end_matches('.');
                    h == "localhost" || [".localhost", ".local", ".internal"].iter().any(|s| h.ends_with(s))
                }
                None => true,
            };
            if local {
                return Err(blocked(url.host_str().unwrap_or("")));
            }
        }
        let mut b = ureq::http::Request::builder().method(req.method.as_str()).uri(url.as_str());
        let extra = self.extra.lock().unwrap().clone();
        for (k, v) in req.headers.iter().filter(|(k, _)| header(&extra, k).is_none()).chain(&extra) {
            b = b.header(k, v);
        }
        if header(&req.headers, "accept").is_none() {
            b = b.header("accept", "*/*");
        }
        if header(&req.headers, "accept-language").is_none() {
            b = b.header("accept-language", "en-US,en;q=0.9");
        }
        if !who.omit_cookies {
            let safe = matches!(req.method.as_str(), "GET" | "HEAD");
            let c = self.jar.lock().unwrap().header(url, who, safe, false, self.now());
            if !c.is_empty() {
                b = b.header("cookie", c);
            }
        }
        let fail = |e: &dyn std::fmt::Display| format!("{} {url}: {e}", req.method);
        let has_body = !req.body.is_empty() || matches!(req.method.as_str(), "POST" | "PUT" | "PATCH");
        let sent = if has_body {
            self.agent.run(b.body(&req.body[..]).map_err(|e| fail(&e))?)
        } else {
            self.agent.run(b.body(()).map_err(|e| fail(&e))?)
        };
        let mut r = sent.map_err(|e| fail(&e))?;
        let headers = r
            .headers()
            .iter()
            .map(|(k, v)| (k.to_string(), String::from_utf8_lossy(v.as_bytes()).into_owned()))
            .collect();
        let body = r.body_mut().with_config().limit(MAX_BODY).read_to_vec().map_err(|e| fail(&e))?;
        Ok(Response { status: r.status().as_u16(), headers, body, ..Default::default() })
    }

    /// A request made by page JavaScript: same-origin policy, preflights and all.
    pub fn fetch_from_page(&self, mut req: Request, page: &str, mode: &str, credentials: &str) -> Result<Response, String> {
        let origin = Url::parse(page).map_err(|e| e.to_string())?.origin();
        let target = Url::parse(&req.url).map_err(|e| e.to_string())?.origin();
        let cross = origin != target;
        let who = Initiator {
            page: Some(page.into()),
            navigation: false,
            omit_cookies: credentials == "omit" || (cross && credentials != "include"),
        };
        req.headers.retain(|(k, _)| !forbidden(k));
        let origin = origin.ascii_serialization();
        if !cross && req.method == "GET" {
            let r = self.fetch(req, &who)?;
            // A same-origin URL may still redirect somewhere else.
            let landed = Url::parse(&r.url).map_err(|e| e.to_string())?.origin().ascii_serialization();
            return if landed == origin || allows(&r, &origin, credentials) { Ok(r) } else { Err(cors_error(&r.url)) };
        }
        req.headers.push(("origin".into(), origin.clone()));
        if !cross {
            return self.fetch(req, &who);
        }
        if mode == "same-origin" {
            return Err(format!("{} is cross-origin and the request mode is same-origin", req.url));
        }
        let unsafe_headers: Vec<String> = req
            .headers
            .iter()
            .filter(|(k, v)| !safelisted(k, v))
            .map(|(k, _)| k.to_ascii_lowercase())
            .collect();
        let simple_method = matches!(req.method.as_str(), "GET" | "HEAD" | "POST");
        if mode == "no-cors" {
            if !simple_method || !unsafe_headers.is_empty() {
                return Err("no-cors requests are limited to simple methods and headers".into());
            }
            self.fetch(req, &who)?;
            return Ok(Response::default());
        }
        if !simple_method || !unsafe_headers.is_empty() {
            let mut pre = Request { method: "OPTIONS".into(), url: req.url.clone(), ..Default::default() };
            pre.headers.push(("origin".into(), origin.clone()));
            pre.headers.push(("access-control-request-method".into(), req.method.clone()));
            if !unsafe_headers.is_empty() {
                pre.headers.push(("access-control-request-headers".into(), unsafe_headers.join(",")));
            }
            let r = self.fetch(pre, &Initiator { omit_cookies: true, ..who.clone() })?;
            let wild = credentials != "include";
            let listed = |h: &str, v: &str| {
                r.header(h).is_some_and(|l| l.split(',').any(|x| x.trim().eq_ignore_ascii_case(v) || (wild && x.trim() == "*")))
            };
            let ok = r.ok()
                && !r.redirected
                && allows(&r, &origin, credentials)
                && (simple_method || listed("access-control-allow-methods", &req.method))
                && unsafe_headers.iter().all(|h| listed("access-control-allow-headers", h));
            if !ok {
                return Err(cors_error(&req.url));
            }
        }
        let r = self.fetch(req, &who)?;
        if allows(&r, &origin, credentials) { Ok(r) } else { Err(cors_error(&r.url)) }
    }
}

/// Longest matching rule wins, from the group naming Netrai or else the `*` group.
fn robots_allow(rules: &str, path: &str) -> bool {
    #[derive(Default)]
    struct Group {
        agents: Vec<String>,
        rules: Vec<(bool, String)>,
    }
    let mut groups: Vec<Group> = vec![];
    let mut open = false;
    for line in rules.lines() {
        let Some((k, v)) = line.split('#').next().unwrap_or("").split_once(':') else { continue };
        let v = v.trim();
        match k.trim().to_ascii_lowercase().as_str() {
            "user-agent" => {
                if !open {
                    groups.push(Group::default());
                }
                open = true;
                groups.last_mut().unwrap().agents.push(v.to_ascii_lowercase());
            }
            k @ ("allow" | "disallow") => {
                open = false;
                if let Some(g) = groups.last_mut().filter(|_| !v.is_empty()) {
                    g.rules.push((k == "allow", v.into()));
                }
            }
            _ => {}
        }
    }
    let named = |n: &str| groups.iter().filter(|g| g.agents.iter().any(|a| a == n)).flat_map(|g| g.rules.clone()).collect::<Vec<_>>();
    let set = if groups.iter().any(|g| g.agents.iter().any(|a| a == "netrai")) { named("netrai") } else { named("*") };
    set.iter().filter(|(_, p)| glob(p, path)).max_by_key(|(allow, p)| (p.len(), *allow)).is_none_or(|r| r.0)
}

/// robots.txt patterns: a prefix, with `*` wildcards and an optional `$` anchor.
fn glob(pattern: &str, path: &str) -> bool {
    let (pattern, end) = pattern.strip_suffix('$').map_or((pattern, false), |p| (p, true));
    let mut parts = pattern.split('*');
    let Some(mut rest) = path.strip_prefix(parts.next().unwrap_or("")) else { return false };
    let mut parts = parts.peekable();
    while let Some(p) = parts.next() {
        if end && parts.peek().is_none() {
            return rest.ends_with(p);
        }
        match rest.find(p) {
            Some(i) => rest = &rest[i + p.len()..],
            None => return false,
        }
    }
    !end || rest.is_empty()
}

fn cors_error(url: &str) -> String {
    format!("{url} did not allow this cross-origin request")
}

fn allows(r: &Response, origin: &str, credentials: &str) -> bool {
    match r.header("access-control-allow-origin") {
        Some("*") => credentials != "include",
        Some(o) => o == origin && (credentials != "include" || r.header("access-control-allow-credentials") == Some("true")),
        None => false,
    }
}

fn safelisted(k: &str, v: &str) -> bool {
    match k.to_ascii_lowercase().as_str() {
        "accept" | "accept-language" | "content-language" | "origin" => true,
        "content-type" => {
            let t = v.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
            matches!(t.as_str(), "application/x-www-form-urlencoded" | "multipart/form-data" | "text/plain")
        }
        _ => false,
    }
}

/// Headers that page scripts may not set themselves.
fn forbidden(k: &str) -> bool {
    let k = k.to_ascii_lowercase();
    k.starts_with("sec-")
        || k.starts_with("proxy-")
        || matches!(
            k.as_str(),
            "accept-charset" | "accept-encoding" | "access-control-request-headers" | "access-control-request-method"
                | "connection" | "content-length" | "cookie" | "cookie2" | "date" | "dnt" | "expect" | "host"
                | "keep-alive" | "origin" | "referer" | "te" | "trailer" | "transfer-encoding" | "upgrade" | "via"
        )
}

fn write_line<T: Serialize>(f: &mut File, v: &T) -> std::io::Result<()> {
    let mut line = serde_json::to_vec(v)?;
    line.push(b'\n');
    f.write_all(&line)
}

/// Tapes hold response headers, session cookies included, so only the owner may read them.
pub fn create_private(path: &str) -> std::io::Result<File> {
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    o.open(path)
}

fn load_tape(path: &Path) -> Result<(TapeHead, Tape), String> {
    let mut lines = BufReader::new(File::open(path).map_err(|e| e.to_string())?).lines();
    let first = lines.next().ok_or("file is empty")?.map_err(|e| e.to_string())?;
    let head: TapeHead = serde_json::from_str(&first).map_err(|_| "not a Netrai tape")?;
    if head.netrai_tape != 1 {
        return Err(format!("tape version {} is not supported", head.netrai_tape));
    }
    let mut m: HashMap<Key, VecDeque<Entry>> = HashMap::new();
    for l in lines {
        let e: Entry = serde_json::from_str(&l.map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        m.entry((e.method.clone(), e.url.clone(), e.request_body.clone())).or_default().push_back(e);
    }
    Ok((head, Tape::Replay(m)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    fn sent(j: &Jar, url: &str, who: &Initiator) -> String {
        j.header(&u(url), who, true, false, SystemTime::now())
    }

    #[test]
    fn cookie_scoping() {
        let mut j = Jar::default();
        let now = SystemTime::now();
        for c in [
            "host=1",
            "wide=1; Domain=example.com; Path=/",
            "evil=1; Domain=com",
            "other=1; Domain=other.com",
            "deep=1; Path=/deep",
            "gone=1; Max-Age=0",
            "strict=1; SameSite=Strict; Path=/",
            "loose=1; SameSite=None; Secure; Path=/",
            "__Host-x=1; Path=/",
        ] {
            j.store(&u("https://a.example.com/"), c, false, now);
        }
        let me = Initiator::default();
        assert_eq!(sent(&j, "https://a.example.com/", &me), "host=1; wide=1; strict=1; loose=1");
        assert_eq!(sent(&j, "https://b.example.com/", &me), "wide=1");
        assert_eq!(sent(&j, "https://notexample.com/", &me), "");
        assert_eq!(sent(&j, "https://a.example.com/deeper", &me), "host=1; wide=1; strict=1; loose=1");
        assert!(sent(&j, "https://a.example.com/deep/x", &me).starts_with("deep=1"));
        let foreign = Initiator { page: Some("https://evil.test/".into()), ..Default::default() };
        assert_eq!(sent(&j, "https://a.example.com/", &foreign), "loose=1");
        let link = Initiator { navigation: true, ..foreign };
        assert_eq!(sent(&j, "https://a.example.com/", &link), "host=1; wide=1; loose=1");
    }

    #[test]
    fn scripts_cannot_touch_http_only() {
        let mut j = Jar::default();
        let (at, now) = (u("https://a.test/"), SystemTime::now());
        j.store(&at, "s=secret; HttpOnly", false, now);
        j.store(&at, "s=stolen", true, now);
        assert_eq!(j.header(&at, &Initiator::default(), true, true, now), "");
        assert_eq!(sent(&j, "https://a.test/", &Initiator::default()), "s=secret");
    }

    #[test]
    fn robots() {
        let r = "User-agent: *\nDisallow: /private\nAllow: /private/ok\nDisallow: /*.pdf$\n\nUser-agent: other\nDisallow: /";
        for (path, want) in [("/", true), ("/private/x", false), ("/private/ok/1", true), ("/a.pdf", false), ("/a.pdf?x", true)] {
            assert_eq!(robots_allow(r, path), want, "{path}");
        }
        assert!(!robots_allow("User-agent: Netrai\nUser-agent: x\nDisallow: /\n\nUser-agent: *\nAllow: /", "/a"));
        assert!(robots_allow("", "/a"));
    }

    #[test]
    fn private_ranges() {
        for ip in ["127.0.0.1", "10.1.1.1", "192.168.0.1", "169.254.169.254", "100.64.0.1", "0.0.0.0", "::1", "fe80::1", "fd00::1", "::ffff:10.0.0.1", "64:ff9b::a00:1", "2002:7f00:1::"] {
            assert!(!is_public(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["1.1.1.1", "93.184.216.34", "2606:4700::1111"] {
            assert!(is_public(ip.parse().unwrap()), "{ip}");
        }
    }

    #[test]
    fn charsets() {
        let r = Response { headers: vec![("content-type".into(), "text/html; charset=ISO-8859-1".into())], body: b"caf\xe9".to_vec(), ..Default::default() };
        assert_eq!(r.text(), "café");
        let r = Response { body: b"<meta charset=\"windows-1251\">\xcf".to_vec(), ..Default::default() };
        assert!(r.text().ends_with('П'));
    }
}
