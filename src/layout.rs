//! Where everything on a page sits, and what it looks like.
//!
//! Nothing here runs until a picture or a position is asked for: the page as it
//! stands is copied into Blitz, which does CSS layout and painting.

use crate::dom::{DOC, Data, Dom, HTML_NS, Id};
use crate::net::{Initiator, Net, Request};
use anyrender::render_to_buffer;
use anyrender_vello_cpu::VelloCpuImageRenderer;
use base64::{Engine, prelude::BASE64_STANDARD_NO_PAD};
use blitz_dom::node::Attribute;
use blitz_dom::{BaseDocument, DocumentConfig, DocumentMutator, NodeId, Point, QualName, UserAgentStylesheet, ns};
use blitz_html::HtmlProvider;
use blitz_traits::net::{Bytes, NetHandler, NetProvider, Request as Wanted};
use blitz_traits::shell::{ColorScheme, Viewport};
use blitz_traits::time::Timestamp;
use html5ever::{LocalName, Namespace};
use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use url::Url;

/// Pictures taller than this are cut; a page can be made to scroll forever.
const MAX_HEIGHT: f64 = 16_384.0;
const MAX_LOADS: usize = 600;
const PARALLEL: usize = 12;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct View {
    pub width: u32,
    pub height: u32,
    pub scale: f32,
}

impl Default for View {
    fn default() -> Self {
        View { width: 1280, height: 800, scale: 1.0 }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

// ------------------------------------------------------------------ assets

#[derive(Default)]
struct Loads {
    done: HashMap<String, Option<Bytes>>,
    started: usize,
    running: usize,
}

/// Stylesheets, images and fonts, kept for as long as the page is open.
pub struct Assets {
    net: Arc<Net>,
    page: String,
    state: Mutex<Loads>,
    change: Condvar,
}

impl Assets {
    pub fn new(net: Arc<Net>, page: &Url) -> Arc<Self> {
        Arc::new(Assets { net, page: page.to_string(), state: Mutex::default(), change: Condvar::new() })
    }

    /// Supply something that the page itself already loaded.
    pub fn put(&self, url: &str, body: Option<&[u8]>) {
        self.state.lock().unwrap().done.insert(url.into(), body.map(Bytes::copy_from_slice));
    }

    fn get(&self, url: &str) -> Option<Bytes> {
        if let Some(rest) = url.strip_prefix("data:") {
            let (kind, data) = rest.split_once(',')?;
            let raw = percent(data);
            return if kind.ends_with(";base64") {
                let clean: Vec<u8> = raw.into_iter().filter(|b| !b.is_ascii_whitespace() && *b != b'=').collect();
                BASE64_STANDARD_NO_PAD.decode(clean).ok().map(Bytes::from)
            } else {
                Some(Bytes::from(raw))
            };
        }
        let who = Initiator { page: Some(self.page.clone()), ..Default::default() };
        let r = self.net.fetch(Request::get(url), &who).ok().filter(|r| r.ok())?;
        Some(Bytes::from(r.body))
    }

    fn idle(&self) -> bool {
        self.state.lock().unwrap().running == 0
    }

    fn wait(&self, limit: Duration) {
        let s = self.state.lock().unwrap();
        if s.running > 0 {
            drop(self.change.wait_timeout(s, limit));
        }
    }
}

fn percent(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = (b[i] == b'%').then(|| s.get(i + 1..i + 3)).flatten().and_then(|h| u8::from_str_radix(h, 16).ok());
        out.push(hex.unwrap_or(b[i]));
        i += if hex.is_some() { 3 } else { 1 };
    }
    out
}

fn answer(handler: Box<dyn NetHandler>, url: String, body: Option<Bytes>) {
    match body {
        Some(b) => handler.bytes(url, b),
        None => handler.error(url, "could not be loaded".into()),
    }
}

/// Lets the renderer ask for assets. Orphan rules need a type of our own.
struct Provider(Arc<Assets>);

impl NetProvider for Provider {
    fn fetch(&self, _: usize, wanted: Wanted, handler: Box<dyn NetHandler>) {
        let url = wanted.url.to_string();
        let known = {
            let mut s = self.0.state.lock().unwrap();
            let known = s.done.get(&url).cloned();
            if known.is_none() {
                s.started += 1;
                if s.started > MAX_LOADS {
                    drop(s);
                    return answer(handler, url, None);
                }
                s.running += 1;
            }
            known
        };
        if let Some(body) = known {
            return answer(handler, url, body);
        }
        let assets = self.0.clone();
        let work = move || {
            let body = assets.get(&url);
            assets.state.lock().unwrap().done.insert(url.clone(), body.clone());
            // Reading the asset can panic on malformed input; the count must still go down.
            let _ = catch_unwind(AssertUnwindSafe(|| answer(handler, url, body)));
            assets.state.lock().unwrap().running -= 1;
            assets.change.notify_all();
        };
        if self.0.net.replaying {
            return work();
        }
        // Leave the asking thread free unless too much is under way already.
        if self.0.state.lock().unwrap().running > PARALLEL { work() } else { drop(std::thread::spawn(work)) }
    }
}

// ------------------------------------------------------------------ layout

pub struct Layout {
    doc: BaseDocument,
    to: HashMap<Id, NodeId>,
    from: HashMap<NodeId, Id>,
    view: View,
}

/// Without fonts a page is drawn with no text at all, which would mislead.
pub fn check_fonts() -> Result<(), String> {
    let found = quietly(|| fontique::Collection::new(Default::default()).family_names().next().is_some()).unwrap_or(false);
    if found { Ok(()) } else { Err("no fonts were found on this computer, so pictures would have no text (on Linux, install fontconfig and a font such as DejaVu)".into()) }
}

/// What the renderer's own defaults leave out, sized as Chrome sizes it.
const EXTRA_CSS: &str = r#"
slot { display: contents }
dialog:not([open]) { display: none }
input, select, button, textarea { font-size: 13.3333px }
input:not([type]), input[type=text], input[type=search], input[type=email], input[type=password], input[type=tel], input[type=url], input[type=number] { width: 147px }
input[type=file] { width: 253px; height: 21px }
select { display: inline-flex; border: 1px solid #767676; border-radius: 2px; background: white; color: black; padding: 0 4px; min-width: 22px; min-height: 17px; white-space: nowrap }
select::after { content: "\25BE"; padding-left: 4px }
select optgroup { display: contents }
option[selected] { display: block }
"#;

impl Layout {
    /// Lay the page out as it stands. None if the page defeated the renderer.
    pub fn new(dom: &Dom, base: &Url, assets: &Arc<Assets>, view: View, scroll: (f64, f64), pointer: Option<(f64, f64)>, patience: Duration) -> Option<Layout> {
        quietly(|| {
            let mut l = Layout::build(dom, base, assets, view);
            l.finish(assets, patience);
            l.doc.set_viewport_scroll(Point { x: scroll.0, y: scroll.1 });
            if let Some((x, y)) = pointer {
                l.hover(x, y);
            }
            l
        })
    }

    fn build(dom: &Dom, base: &Url, assets: &Arc<Assets>, view: View) -> Layout {
        let px = |n: u32| (n as f32 * view.scale).round() as u32;
        let mut doc = BaseDocument::new(DocumentConfig {
            viewport: Some(Viewport::new(px(view.width), px(view.height), view.scale, ColorScheme::Light)),
            base_url: Some(base.to_string()),
            ua_stylesheets: vec![UserAgentStylesheet::default_sheet(), UserAgentStylesheet::parse(EXTRA_CSS)],
            net_provider: Some(Arc::new(Provider(assets.clone()))),
            html_parser_provider: Some(Arc::new(HtmlProvider)),
            ..Default::default()
        });
        let root = doc.root_node().id;
        let mut to = HashMap::new();
        let mut b = Builder { dom, to: &mut to, hosts: vec![], m: doc.mutate() };
        let html = dom.node(DOC).children.iter().copied().find(|&n| dom.tag(n) == "html");
        if let Some(n) = html.and_then(|h| b.copy(h)) {
            b.m.append_children(root, &[n]);
        }
        drop(b);
        let from = to.iter().map(|(a, b)| (*b, *a)).collect();
        Layout { doc, to, from, view }
    }

    /// Lay out, load what that turns out to need, and repeat until nothing is missing.
    fn finish(&mut self, assets: &Assets, patience: Duration) {
        let start = Instant::now();
        loop {
            let idle = assets.idle();
            self.doc.resolve_at_time_origin();
            if idle && assets.idle() {
                break;
            }
            if start.elapsed() > patience {
                break;
            }
            assets.wait(Duration::from_millis(100));
        }
        // Far enough on that entrances have played out.
        self.doc.resolve_frame(Timestamp::from_duration(Duration::from_secs(30)));
    }

    /// An element's place relative to the viewport.
    pub fn rect(&self, id: Id) -> Option<Rect> {
        let r = self.doc.get_client_bounding_rect(*self.to.get(&id)?)?;
        Some(Rect { x: r.x, y: r.y, width: r.width, height: r.height })
    }

    /// Rest the pointer somewhere, which can restyle what is there.
    pub fn hover(&mut self, x: f64, y: f64) {
        if self.doc.set_hover_to(x as f32, y as f32) {
            self.doc.resolve_at_frame_time();
        }
    }

    pub fn scroll(&mut self, to: (f64, f64)) {
        self.doc.set_viewport_scroll(Point { x: to.0, y: to.1 });
    }

    pub fn style(&self, id: Id, property: &str) -> Option<String> {
        self.to.get(&id).map(|&n| self.doc.resolved_style_value(n, property))
    }

    /// Elements under a point of the viewport, innermost first.
    pub fn at(&self, x: f64, y: f64) -> Vec<Id> {
        self.doc.elements_from_point(x as f32, y as f32).iter().filter_map(|n| self.from.get(n).copied()).collect()
    }

    /// The size of the whole page, never less than the viewport.
    pub fn size(&self) -> (f64, f64) {
        let Some(root) = self.doc.try_root_element() else { return (self.view.width as f64, self.view.height as f64) };
        let (w, h) = (root.scroll_width() as f64, root.scroll_height() as f64);
        (w.max(self.view.width as f64), h.max(self.view.height as f64))
    }

    /// Write numbers over elements, so that a picture and a snapshot can be matched up.
    pub fn label(&mut self, marks: &[(usize, Id)]) {
        let scroll = self.doc.viewport_scroll();
        let boxes: Vec<(usize, Rect)> = marks.iter().filter_map(|&(n, id)| Some((n, self.rect(id).filter(|r| r.width > 0.0 && r.height > 0.0)?))).collect();
        let Some(root) = self.doc.try_root_element().map(|r| r.id) else { return };
        let mut m = self.doc.mutate();
        for (n, r) in boxes {
            let (x, y) = (r.x + scroll.x, r.y + scroll.y);
            let frame = format!("position:absolute;left:{x}px;top:{y}px;width:{}px;height:{}px;box-sizing:border-box;border:1px solid #d0104c;z-index:2147483646;background:none", r.width, r.height);
            let tag = format!("position:absolute;left:{}px;top:{}px;z-index:2147483647;background:#d0104c;color:#fff;font:bold 11px/13px sans-serif;padding:0 3px;border-radius:2px;white-space:nowrap", x.max(0.0), (y - 7.0).max(0.0));
            for (css, text) in [(frame, None), (tag, Some(n.to_string()))] {
                let el = m.create_element(name(HTML_NS, "div"), vec![attribute("style", &css)]);
                if let Some(t) = text {
                    let t = m.create_text_node(&t);
                    m.append_children(el, &[t]);
                }
                m.append_children(root, &[el]);
            }
        }
        drop(m);
        self.doc.resolve_at_frame_time();
    }

    /// Paint part of the page, given in viewport coordinates, as a PNG.
    pub fn png(&mut self, area: Rect) -> Result<Vec<u8>, String> {
        let s = self.view.scale as f64;
        let area = Rect { width: area.width.min(MAX_HEIGHT), height: area.height.min(MAX_HEIGHT / s), ..area };
        let (w, h) = ((area.width * s).round() as u32, (area.height * s).round() as u32);
        if w == 0 || h == 0 {
            return Err("there is nothing to draw: the area is empty".into());
        }
        let scroll = self.doc.viewport_scroll();
        let whole = Point { x: scroll.x + area.x, y: scroll.y + area.y };
        let doc = &mut self.doc;
        let pixels = quietly(|| {
            doc.set_viewport_scroll(whole);
            render_to_buffer::<VelloCpuImageRenderer, _>(|scene| blitz_paint::paint_scene(scene, doc, 1.0, w, h, 0, 0), w, h)
        });
        self.doc.set_viewport_scroll(scroll);
        let mut pixels = pixels.ok_or("the renderer failed on this page")?;
        // Whatever the page left unpainted is white paper; colours are premultiplied.
        for p in pixels.as_chunks_mut::<4>().0 {
            let rest = 255 - p[3];
            p.iter_mut().for_each(|c| *c = c.saturating_add(rest));
        }
        let mut out = vec![];
        let mut e = png::Encoder::new(&mut out, w, h);
        e.set_color(png::ColorType::Rgba);
        e.set_depth(png::BitDepth::Eight);
        e.write_header().and_then(|mut w| w.write_image_data(&pixels)).map_err(|e| e.to_string())?;
        Ok(out)
    }

    /// The whole page as an area for [`Layout::png`].
    pub fn whole(&self) -> Rect {
        let scroll = self.doc.viewport_scroll();
        let (width, height) = self.size();
        Rect { x: -scroll.x, y: -scroll.y, width: width.min(self.view.width as f64 * 2.0), height }
    }

    pub fn window(&self) -> Rect {
        Rect { x: 0.0, y: 0.0, width: self.view.width as f64, height: self.view.height as f64 }
    }
}

/// Run renderer code, turning a panic in it into None.
fn quietly<T>(f: impl FnOnce() -> T) -> Option<T> {
    thread_local!(static HUSH: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });
    static HOOK: std::sync::Once = std::sync::Once::new();
    HOOK.call_once(|| {
        let usual = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |i| {
            if !HUSH.get() {
                usual(i);
            }
        }));
    });
    HUSH.set(true);
    let r = catch_unwind(AssertUnwindSafe(f)).ok();
    HUSH.set(false);
    r
}

struct Builder<'a, 'd> {
    dom: &'a Dom,
    to: &'a mut HashMap<Id, NodeId>,
    /// Shadow hosts we are inside, for filling slots.
    hosts: Vec<Id>,
    m: DocumentMutator<'d>,
}

fn name(ns: &str, tag: &str) -> QualName {
    QualName::new(None, Namespace::from(ns), LocalName::from(tag))
}

fn attribute(k: &str, v: &str) -> Attribute {
    Attribute { name: QualName::new(None, ns!(), LocalName::from(k)), value: v.into() }
}

impl Builder<'_, '_> {
    /// Copy a subtree as displayed: shadow trees in place, slots filled, forms as typed in.
    fn copy(&mut self, id: Id) -> Option<NodeId> {
        let d = self.dom;
        let e = match &d.node(id).data {
            Data::Text(s) => return Some(self.m.create_text_node(s)),
            Data::Element(e) => e,
            _ => return None,
        };
        let tag = &*e.name.local;
        if matches!(tag, "script" | "noscript" | "template" | "base") {
            return None;
        }
        let mut attrs: Vec<(&str, String)> = e.attrs.iter().filter(|(k, _)| !k.starts_with("on")).map(|(k, v)| (k.as_str(), v.clone())).collect();
        let mut set = |k: &'static str, v: Option<String>| {
            attrs.retain(|a| a.0 != k);
            attrs.extend(v.map(|v| (k, v)));
        };
        match tag {
            "input" => {
                set("checked", d.is_checked(id).then(String::new));
                if let Some(v) = d.values.get(&id) {
                    set("value", Some(v.clone()));
                }
            }
            "option" => {
                let mut up = d.node(id).parent;
                while up.is_some_and(|p| d.tag(p) != "select") {
                    up = up.and_then(|p| d.node(p).parent);
                }
                set("selected", up.is_some_and(|s| d.selected_option(s) == Some(id)).then(String::new));
            }
            // Below the fold is part of the picture too.
            "img" | "iframe" => set("loading", None),
            _ => {}
        }
        let list = attrs.iter().map(|(k, v)| attribute(k, v)).collect();
        let n = self.m.create_element(name(&e.name.ns, tag), list);
        self.to.insert(id, n);
        let mut kids = vec![];
        if tag == "textarea" {
            kids.push(self.m.create_text_node(&d.value(id)));
        } else if tag == "style" {
            let css = d.text(id) + d.rules.get(&id).map_or("", |s| s.as_str());
            kids.push(self.m.create_text_node(&css));
        } else if let Some(s) = e.shadow {
            self.hosts.push(id);
            kids.extend(d.node(s).children.iter().filter_map(|&c| self.copy(c)));
            self.hosts.pop();
        } else if let Some(host) = self.hosts.last().copied().filter(|_| tag == "slot") {
            let wanted = d.attr(id, "name").unwrap_or("");
            let mut from: Vec<Id> = d.node(host).children.iter().copied().filter(|&c| d.attr(c, "slot").unwrap_or("") == wanted).collect();
            if from.is_empty() {
                from.clone_from(&d.node(id).children);
            }
            // Slotted nodes belong to the outer tree.
            self.hosts.pop();
            kids.extend(from.into_iter().filter_map(|c| self.copy(c)));
            self.hosts.push(host);
        } else {
            kids.extend(d.node(id).children.iter().filter_map(|&c| self.copy(c)));
        }
        self.m.append_children(n, &kids);
        Some(n)
    }
}
