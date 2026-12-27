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
use blitz_dom::{BaseDocument, CopyStyleGetters, DocumentConfig, DocumentMutator, NodeId, Point, QualName, UserAgentStylesheet, ns};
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

/// One stretch of text that [`Layout::look`] should find: a range of bytes in a text node.
pub struct Part {
    pub node: Id,
    pub range: std::ops::Range<usize>,
    pub word: usize,
}

#[derive(Debug, Default)]
pub struct Look {
    /// Words with a part that no person could see.
    pub unseen: std::collections::HashSet<usize>,
    /// Seen only after taking away something that floats over the page.
    pub covered: bool,
    /// Seen only after opening a `<details>`.
    pub shut: bool,
}

/// A text node, and what stands in for it while words are marked.
type Swap = (NodeId, Vec<NodeId>);
/// An element, an attribute and the value it had.
type Restyled = (NodeId, &'static str, Option<String>);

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
            if l.finish(assets, patience) {
                // Boxes made before a stylesheet arrived can stay wrong, so start again with all at hand.
                l = Layout::build(dom, base, assets, view);
                l.finish(assets, patience);
            }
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
            if let Some(css) = dom.rules.get(&DOC) {
                let sheet = b.sheet(css);
                b.m.append_children(n, &[sheet]);
            }
            b.m.append_children(root, &[n]);
        }
        drop(b);
        let from = to.iter().map(|(a, b)| (*b, *a)).collect();
        Layout { doc, to, from, view }
    }

    /// Lay out, load what that turns out to need, and repeat until nothing is missing.
    /// Says whether anything came late.
    fn finish(&mut self, assets: &Assets, patience: Duration) -> bool {
        let mut late = false;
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
            late = true;
            assets.wait(Duration::from_millis(100));
        }
        // Far enough on that entrances have played out.
        self.doc.resolve_frame(Timestamp::from_duration(Duration::from_secs(30)));
        late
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

    /// Look for words on the drawn page. Each part is a stretch of a text node, or a whole
    /// form field, that belongs to one of the words. None if the page cannot be drawn.
    ///
    /// The page is drawn twice, the second time with those words left transparent. A word
    /// that makes no difference cannot be seen, whatever the reason: its colour, something
    /// on top of it, a transform, clipping, or a place far off the page.
    pub fn look(&mut self, parts: &[Part]) -> Option<Look> {
        quietly(|| {
            let (marks, undo) = self.mark(parts);
            let faded = self.fade();
            let mut left: Vec<NodeId> = marks.clone();
            let mut look = Look::default();
            self.search(&mut left);
            if !left.is_empty() {
                // Out of view is not out of reach: open what a person could scroll or open.
                let (undo, shut) = self.reveal(&left);
                let before = left.len();
                if !undo.is_empty() {
                    self.search(&mut left);
                }
                look.shut = shut && left.len() < before;
                if !left.is_empty() {
                    let undo = self.uncover(&left);
                    let before = left.len();
                    if !undo.is_empty() {
                        self.search(&mut left);
                    }
                    look.covered = left.len() < before;
                    self.restore(undo);
                }
                self.restore(undo);
            }
            look.unseen = marks.iter().zip(parts).filter(|(m, _)| left.contains(m)).map(|(_, p)| p.word).collect();
            self.restore(faded);
            self.unmark(undo);
            look
        })
    }

    /// Put each part in an element of its own.
    fn mark(&mut self, parts: &[Part]) -> (Vec<NodeId>, Vec<Swap>) {
        let mut marks = vec![];
        let mut swaps: Vec<Swap> = vec![];
        let mut i = 0;
        while i < parts.len() {
            let node = self.to.get(&parts[i].node).copied();
            let end = parts[i..].iter().position(|p| p.node != parts[i].node).map_or(parts.len(), |n| i + n);
            let text = node.and_then(|n| Some(self.doc.get_node(n)?.text_data()?.content.to_string()));
            let mut m = self.doc.mutate();
            match (node, text) {
                (Some(n), Some(text)) => {
                    let (mut new, mut done) = (vec![], 0);
                    for p in &parts[i..end] {
                        let (Some(gap), Some(own)) = (text.get(done..p.range.start), text.get(p.range.clone())) else { continue };
                        if !gap.is_empty() {
                            new.push(m.create_text_node(gap));
                        }
                        let (mark, own) = (m.create_element(name(HTML_NS, "x-word"), vec![]), m.create_text_node(own));
                        m.append_children(mark, &[own]);
                        new.push(mark);
                        marks.push(mark);
                        done = p.range.end;
                    }
                    if let Some(rest) = text.get(done..).filter(|r| !r.is_empty()) {
                        new.push(m.create_text_node(rest));
                    }
                    m.replace_node_with(n, &new);
                    swaps.push((n, new));
                }
                (Some(n), None) => marks.extend((i..end).map(|_| n)),
                // Not part of the drawing at all, so nothing will be found for it.
                (None, _) => {
                    let nothing = m.create_element(name(HTML_NS, "x-word"), vec![]);
                    marks.extend((i..end).map(|_| nothing));
                }
            }
            drop(m);
            i = end;
        }
        (marks, swaps)
    }

    fn unmark(&mut self, swaps: Vec<Swap>) {
        let mut m = self.doc.mutate();
        for (n, new) in swaps {
            if let Some(&first) = new.first() {
                m.insert_nodes_before(first, &[n]);
            }
            new.into_iter().for_each(|n| drop(m.remove_and_drop_node(n)));
        }
        drop(m);
        self.doc.resolve_at_frame_time();
    }

    /// Lay out again with the window at a place. Layout pulls the window back to where it takes the
    /// page to end, which leaves out what is positioned below that, so put it there once more.
    /// Two drawings can only be compared if the window did not move between them.
    fn settle(&mut self, to: Point<f64>) {
        self.doc.set_viewport_scroll(to);
        self.doc.resolve_at_frame_time();
        self.doc.set_viewport_scroll(to);
    }

    /// Strike from the list every mark that can be seen, going down the page a screen at a time.
    fn search(&mut self, left: &mut Vec<NodeId>) {
        self.doc.resolve_at_frame_time();
        let home = self.doc.viewport_scroll();
        let (w, h) = (self.view.width as f64, self.view.height as f64);
        let place = |l: &Layout, n: NodeId| l.doc.get_node(n).and_then(|_| l.doc.get_client_bounding_rect(n)).filter(|r| r.width > 0.0 && r.height > 0.0);
        let mut tried: Vec<NodeId> = vec![];
        for _ in 0..12 {
            let Some((_, r)) = left.iter().filter(|n| !tried.contains(n)).find_map(|&n| Some((n, place(self, n)?))) else { break };
            let now = self.doc.viewport_scroll();
            let to = Point { x: (r.x + now.x + r.width - w).max(0.0), y: (r.y + now.y - h / 3.0).max(0.0) };
            self.settle(to);
            let area = |r: &blitz_dom::BoundingRect| r.x < w && r.y < h && r.x + r.width > 0.0 && r.y + r.height > 0.0;
            let here: Vec<(NodeId, Rect)> = left.iter().filter(|n| !tried.contains(n)).filter_map(|&n| Some((n, place(self, n).filter(area)?))).map(|(n, r)| (n, Rect { x: r.x, y: r.y, width: r.width, height: r.height })).collect();
            // Nobody scrolls several screens sideways.
            if here.is_empty() || to.x > w {
                tried.extend(left.iter().find(|n| !tried.contains(n) && place(self, **n).is_some()).copied());
                continue;
            }
                    let shown = self.paint(self.window()).unwrap_or_default();
            let undo = self.restyle(here.iter().map(|x| x.0), "color:transparent!important;-webkit-text-fill-color:transparent!important;text-shadow:none!important;text-decoration-color:transparent!important;transition:none!important");
            self.settle(to);
            let blank = self.paint(self.window()).unwrap_or_default();
            self.restore(undo);
            self.doc.resolve_at_frame_time();
            for (n, r) in here {
                    tried.push(n);
                if self.differs(&shown, &blank, r) || self.clipped(n) {
                    left.retain(|&l| l != n);
                }
            }
        }
        self.doc.set_viewport_scroll(home);
    }

    /// Whether the text shows in one picture of the window and not in the other.
    fn differs(&self, a: &[u8], b: &[u8], r: Rect) -> bool {
        let s = self.view.scale as f64;
        let (w, h) = ((self.view.width as f64 * s).round() as usize, (self.view.height as f64 * s).round() as usize);
        let side = |v: f64, max: usize| (v * s).clamp(0.0, max as f64) as usize;
        let (x0, x1, y0, y1) = (side(r.x.floor(), w), side((r.x + r.width).ceil(), w), side(r.y.floor(), h), side((r.y + r.height).ceil(), h));
        // Too small to read, however dark.
        if r.height * s < 4.0 || a.len() != b.len() || a.len() < w * h * 4 {
            return false;
        }
        let far = |i: usize| (0..3).any(|c| a[i + c].abs_diff(b[i + c]) >= 28);
        (y0..y1).flat_map(|y| (x0..x1).map(move |x| (y * w + x) * 4)).filter(|&i| far(i)).nth(2).is_some()
    }

    /// How much of an element its own style lets through, from 0 to 1.
    fn opacity(&self, n: NodeId) -> f32 {
        let Some(style) = self.doc.get_node(n).and_then(|x| x.primary_styles()) else { return 1.0 };
        let effects = style.get_effects();
        if effects.filter.0.is_empty() {
            return effects.opacity;
        }
        let filter = self.doc.resolved_style_value(n, "filter");
        let amounts = filter.split("opacity(").skip(1).filter_map(|f| f.split(')').next()?.trim().parse::<f32>().ok());
        effects.opacity * amounts.product::<f32>()
    }

    /// The renderer draws the text of inline elements at full strength whatever their opacity,
    /// so give what is in them fainter colours of its own. [`Layout::restore`] takes them away.
    fn fade(&mut self) -> Vec<Restyled> {
        let at = self.doc.viewport_scroll();
        self.settle(at);
        let mut faint = vec![];
        let mut next: Vec<(NodeId, f32)> = self.doc.try_root_element().map(|r| (r.id, 1.0)).into_iter().collect();
        while let Some((n, above)) = next.pop() {
            let Some(node) = self.doc.get_node(n) else { continue };
            let Some(e) = node.element_data() else { continue };
            let display = node.primary_styles().map(|s| s.clone_display());
            let replaced = matches!(&*e.name.local, "img" | "svg" | "input" | "textarea" | "select" | "button" | "video" | "canvas" | "iframe");
            // One that holds a block is drawn as a box, which does get its opacity.
            let blocks = node.is_or_contains_block();
            let below = if display.is_some_and(|d| d.is_contents()) {
                above
            } else if display.is_some_and(|d| d.is_inline_flow()) && !replaced && !blocks {
                let all = above * self.opacity(n);
                if all < 1.0 {
                    let mix = |p: &str| format!("{p}:color-mix(in srgb,{} {}%,transparent)!important;", self.doc.resolved_style_value(n, p), all * 100.0);
                    faint.push((n, format!("{}{}{}{}text-shadow:none!important;transition:none!important", mix("color"), mix("-webkit-text-fill-color"), mix("background-color"), mix("text-decoration-color"))));
                }
                all
            } else {
                if above < 1.0 {
                    let own = node.primary_styles().map_or(1.0, |s| s.get_effects().opacity);
                    let keep = |p: &str| format!("{p}:{}!important;", self.doc.resolved_style_value(n, p));
                    faint.push((n, format!("{}{}opacity:{}!important;transition:none!important", keep("color"), keep("-webkit-text-fill-color"), above * own)));
                }
                1.0
            };
            next.extend(node.children.iter().map(|&c| (c, below)));
        }
        let undo = faint.into_iter().flat_map(|(n, css)| self.restyle(std::iter::once(n), &css)).collect::<Vec<_>>();
        if !undo.is_empty() {
            self.settle(at);
        }
        undo
    }

    /// Text cut out of a background picture is transparent, yet it shows.
    fn clipped(&self, n: NodeId) -> bool {
        self.up(n).map(|a| self.opacity(a)).product::<f32>() >= 0.1 && self.doc.resolved_style_value(n, "color").replace(' ', "") == "rgba(0,0,0,0)" && self.up(n).any(|a| ["background-clip", "-webkit-background-clip"].iter().any(|p| self.doc.resolved_style_value(a, p) == "text"))
    }

    fn up(&self, n: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        std::iter::successors(self.doc.get_node(n).and_then(|x| x.parent), |&p| self.doc.get_node(p)?.parent).filter(|&p| self.doc.get_node(p).is_some_and(|x| x.element_data().is_some()))
    }

    /// Unroll scrolling boxes and open `<details>` above these. Says if any was shut.
    fn reveal(&mut self, marks: &[NodeId]) -> (Vec<Restyled>, bool) {
        let above: std::collections::HashSet<NodeId> = marks.iter().flat_map(|&m| self.up(m)).collect();
        let is = |n: &NodeId, tag: &str| self.doc.get_node(*n).and_then(|x| x.element_data()).is_some_and(|e| &*e.name.local == tag);
        let scrolls = |n: &NodeId| ["overflow-y", "overflow-x"].iter().any(|p| matches!(&*self.doc.resolved_style_value(*n, p), "auto" | "scroll"));
        let shut: Vec<NodeId> = above.iter().copied().filter(|n| is(n, "details") && self.attr(*n, "open").is_none()).collect();
        let boxes: Vec<NodeId> = above.iter().copied().filter(|n| !is(n, "html") && !is(n, "body") && scrolls(n)).collect();
        let mut undo = self.restyle(boxes.into_iter(), "overflow:visible!important;height:auto!important;max-height:none!important");
        let mut m = self.doc.mutate();
        for &n in &shut {
            m.set_attribute(n, attribute("open", "").name, "");
            undo.push((n, "open", None));
        }
        (undo, !shut.is_empty())
    }

    /// Hide what floats over the page, as a cookie notice does, unless the words are part of it.
    fn uncover(&mut self, marks: &[NodeId]) -> Vec<Restyled> {
        let keep: std::collections::HashSet<NodeId> = marks.iter().flat_map(|&m| self.up(m)).collect();
        let floats: Vec<NodeId> = self.from.keys().copied().filter(|n| !keep.contains(n) && matches!(&*self.doc.resolved_style_value(*n, "position"), "fixed" | "sticky")).collect();
        self.restyle(floats.into_iter(), "display:none!important")
    }

    fn attr(&self, n: NodeId, key: &str) -> Option<String> {
        self.doc.get_node(n)?.element_data()?.attrs().iter().find(|a| &*a.name.local == key).map(|a| a.value.to_string())
    }

    /// Add to elements' own styles, keeping what [`Layout::restore`] needs.
    fn restyle(&mut self, nodes: impl Iterator<Item = NodeId>, css: &str) -> Vec<Restyled> {
        let old: Vec<Restyled> = nodes.map(|n| (n, "style", self.attr(n, "style"))).collect();
        let mut m = self.doc.mutate();
        for (n, key, was) in &old {
            m.set_attribute(*n, attribute(key, "").name, &format!("{};{css}", was.as_deref().unwrap_or("")));
        }
        old
    }

    fn restore(&mut self, old: Vec<Restyled>) {
        let mut m = self.doc.mutate();
        for (n, key, was) in old {
            let key = attribute(key, "").name;
            match was {
                Some(v) => m.set_attribute(n, key, &v),
                None => m.clear_attribute(n, key),
            }
        }
    }

    /// Text that a stylesheet puts before and after an element's own.
    pub fn generated(&self, id: Id) -> [String; 2] {
        let e = self.to.get(&id).and_then(|&n| self.doc.get_node(n)?.element_data());
        let text = |n: Option<NodeId>| n.and_then(|n| self.doc.get_node(n)).map(|n| n.text_content()).unwrap_or_default();
        e.map(|e| [text(e.before), text(e.after)]).unwrap_or_default()
    }

    /// Paint part of the page, given in viewport coordinates, as a PNG.
    pub fn png(&mut self, area: Rect) -> Result<Vec<u8>, String> {
        let s = self.view.scale as f64;
        let area = Rect { width: area.width.min(MAX_HEIGHT), height: area.height.min(MAX_HEIGHT / s), ..area };
        let (w, h) = ((area.width * s).round() as u32, (area.height * s).round() as u32);
        let faded = self.fade();
        let pixels = self.paint(area);
        if !faded.is_empty() {
            let at = self.doc.viewport_scroll();
            self.restore(faded);
            self.settle(at);
        }
        let pixels = pixels?;
        let mut out = vec![];
        let mut e = png::Encoder::new(&mut out, w, h);
        e.set_color(png::ColorType::Rgba);
        e.set_depth(png::BitDepth::Eight);
        e.write_header().and_then(|mut w| w.write_image_data(&pixels)).map_err(|e| e.to_string())?;
        Ok(out)
    }

    /// The same as opaque RGBA rows.
    fn paint(&mut self, area: Rect) -> Result<Vec<u8>, String> {
        let s = self.view.scale as f64;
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
        Ok(pixels)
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
    fn sheet(&mut self, css: &str) -> NodeId {
        let (n, text) = (self.m.create_element(name(HTML_NS, "style"), vec![]), self.m.create_text_node(css));
        self.m.append_children(n, &[text]);
        n
    }

    fn copy(&mut self, id: Id) -> Option<NodeId> {
        let d = self.dom;
        let e = match &d.node(id).data {
            Data::Text(s) => {
                let n = self.m.create_text_node(s);
                self.to.insert(id, n);
                return Some(n);
            }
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
        let tree = self.hosts.last().map(|h| h.to_string());
        set("data-tree", tree.clone());
        set("data-host", e.shadow.map(|_| id.to_string()));
        let list = attrs.iter().map(|(k, v)| attribute(k, v)).collect();
        let n = self.m.create_element(name(&e.name.ns, tag), list);
        self.to.insert(id, n);
        let mut kids = vec![];
        if tag == "textarea" {
            kids.push(self.m.create_text_node(&d.value(id)));
        } else if tag == "style" {
            let css = d.text(id) + d.rules.get(&id).map_or("", |s| s.as_str());
            let css = tree.map_or(css.clone(), |t| crate::style::scoped(&css, &t));
            kids.push(self.m.create_text_node(&css));
        } else if let Some(s) = e.shadow {
            self.hosts.push(id);
            if let Some(css) = d.rules.get(&s) {
                kids.push(self.sheet(&crate::style::scoped(css, &id.to_string())));
            }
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
