//! Arena DOM. Nodes are addressed by index so JavaScript can hold plain integers.

use crate::style::Sheet;
use html5ever::interface::{ElementFlags, NodeOrText, QuirksMode, TreeSink};
use html5ever::tendril::{StrTendril, TendrilSink};
use html5ever::{Parser, Attribute, LocalName, Namespace, ParseOpts, QualName, ns, parse_document, parse_fragment};
use std::borrow::Cow;
use std::cell::{Ref, RefCell};
use std::collections::{HashMap, HashSet};

pub type Id = usize;
/// The document node is always the first node in the arena.
pub const DOC: Id = 0;

pub const HTML_NS: &str = "http://www.w3.org/1999/xhtml";
pub const SVG_NS: &str = "http://www.w3.org/2000/svg";
const VOID: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source", "track", "wbr",
];

#[derive(Debug, Clone)]
pub enum Data {
    Document,
    Fragment,
    Doctype(String),
    Element(Element),
    Text(String),
    Comment(String),
}

#[derive(Debug, Clone)]
pub struct Element {
    pub name: QualName,
    pub attrs: Vec<(String, String)>,
    /// Contents of a `<template>`.
    pub template: Option<Id>,
    pub shadow: Option<Id>,
}

#[derive(Debug, Clone)]
pub struct Node {
    pub data: Data,
    pub parent: Option<Id>,
    pub children: Vec<Id>,
}

#[derive(Debug, Default)]
pub struct Dom {
    nodes: Vec<Node>,
    /// Goes up with every change that could move something on screen.
    pub version: u64,
    /// Form state that has diverged from the markup, as after typing.
    pub values: HashMap<Id, String>,
    pub checks: HashMap<Id, bool>,
    /// Elements that page scripts listen for clicks on.
    pub clickable: HashSet<Id>,
    /// Linked stylesheets by their `<link>`; None if one could not be read.
    pub sheets: HashMap<Id, Option<Sheet>>,
    /// Rules that scripts added to a stylesheet, by its element.
    pub rules: HashMap<Id, String>,
    /// Set when a page was nested so deeply that the rest of it was left unread.
    pub cut: bool,
    /// What each opened `<iframe>` shows, already rendered.
    pub frames: HashMap<Id, String>,
}

impl Dom {
    pub fn new() -> Self {
        let mut d = Dom::default();
        d.push(Data::Document);
        d
    }

    pub fn parse(html: &str) -> Self {
        let sink = Sink::new(Dom::new());
        feed(parse_document(sink, opts()), html)
    }

    fn push(&mut self, data: Data) -> Id {
        self.nodes.push(Node { data, parent: None, children: vec![] });
        self.nodes.len() - 1
    }

    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn node(&self, id: Id) -> &Node {
        &self.nodes[id]
    }

    pub fn create_element(&mut self, ns: &str, tag: &str) -> Id {
        let name = QualName::new(None, Namespace::from(ns), LocalName::from(tag));
        self.create_named(name, vec![])
    }

    fn create_named(&mut self, name: QualName, attrs: Vec<(String, String)>) -> Id {
        let is_template = &*name.local == "template" && &*name.ns == HTML_NS;
        let template = is_template.then(|| self.push(Data::Fragment));
        self.push(Data::Element(Element { name, attrs, template, shadow: None }))
    }

    pub fn create_text(&mut self, s: &str) -> Id {
        self.push(Data::Text(s.into()))
    }
    pub fn create_comment(&mut self, s: &str) -> Id {
        self.push(Data::Comment(s.into()))
    }
    pub fn create_fragment(&mut self) -> Id {
        self.push(Data::Fragment)
    }

    pub fn el(&self, id: Id) -> Option<&Element> {
        match &self.nodes[id].data {
            Data::Element(e) => Some(e),
            _ => None,
        }
    }
    pub fn el_mut(&mut self, id: Id) -> Option<&mut Element> {
        match &mut self.nodes[id].data {
            Data::Element(e) => Some(e),
            _ => None,
        }
    }

    /// Local tag name, or "" for anything that is not an element.
    pub fn tag(&self, id: Id) -> &str {
        self.el(id).map(|e| &*e.name.local).unwrap_or("")
    }

    pub fn attr(&self, id: Id, name: &str) -> Option<&str> {
        self.el(id)?.attrs.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }

    pub fn set_attr(&mut self, id: Id, name: &str, value: &str) {
        self.version += 1;
        if let Some(e) = self.el_mut(id) {
            match e.attrs.iter_mut().find(|(k, _)| k == name) {
                Some(a) => a.1 = value.into(),
                None => e.attrs.push((name.into(), value.into())),
            }
        }
    }

    pub fn remove_attr(&mut self, id: Id, name: &str) {
        self.version += 1;
        if let Some(e) = self.el_mut(id) {
            e.attrs.retain(|(k, _)| k != name);
        }
    }

    pub fn detach(&mut self, id: Id) {
        self.version += 1;
        if let Some(p) = self.nodes[id].parent.take() {
            self.nodes[p].children.retain(|&c| c != id);
        }
    }

    /// True when `a` is `b` or one of its ancestors, looking through shadow
    /// roots and template contents, neither of which has a parent link.
    pub fn contains(&self, a: Id, b: Id) -> bool {
        let mut stack = vec![a];
        while let Some(n) = stack.pop() {
            if n == b {
                return true;
            }
            stack.extend(&self.nodes[n].children);
            if let Some(e) = self.el(n) {
                stack.extend(e.shadow);
                stack.extend(e.template);
            }
        }
        false
    }

    /// Insert `child` before `before`, or last. Fragments are spliced in.
    /// Returns false when that would create a cycle or `before` is misplaced.
    pub fn insert(&mut self, parent: Id, child: Id, before: Option<Id>) -> bool {
        self.version += 1;
        if matches!(self.nodes[parent].data, Data::Text(_) | Data::Comment(_) | Data::Doctype(_)) {
            return false;
        }
        // Only a node with descendants can create a cycle; skip the walk otherwise.
        let leaf = self.nodes[child].children.is_empty()
            && self.el(child).is_none_or(|e| e.shadow.is_none() && e.template.is_none());
        if child == parent || child == DOC || (!leaf && self.contains(child, parent)) {
            return false;
        }
        if before.is_some_and(|b| self.nodes[b].parent != Some(parent)) {
            return false;
        }
        if before == Some(child) {
            return true;
        }
        let items = if matches!(self.nodes[child].data, Data::Fragment) {
            std::mem::take(&mut self.nodes[child].children)
        } else {
            self.detach(child);
            vec![child]
        };
        for &c in &items {
            self.nodes[c].parent = Some(parent);
        }
        let list = &mut self.nodes[parent].children;
        let at = before.and_then(|b| list.iter().position(|&c| c == b)).unwrap_or(list.len());
        list.splice(at..at, items);
        true
    }

    pub fn sibling(&self, id: Id, step: isize) -> Option<Id> {
        let list = &self.nodes[self.nodes[id].parent?].children;
        let i = list.iter().position(|&c| c == id)? as isize + step;
        usize::try_from(i).ok().and_then(|i| list.get(i).copied())
    }

    pub fn text(&self, id: Id) -> String {
        match &self.nodes[id].data {
            Data::Text(s) | Data::Comment(s) => return s.clone(),
            _ => {}
        }
        let mut out = String::new();
        let mut stack: Vec<Id> = self.nodes[id].children.iter().rev().copied().collect();
        while let Some(n) = stack.pop() {
            if let Data::Text(s) = &self.nodes[n].data {
                out.push_str(s);
            }
            stack.extend(self.nodes[n].children.iter().rev());
        }
        out
    }

    pub fn set_data(&mut self, id: Id, s: &str) {
        self.version += 1;
        if let Data::Text(t) | Data::Comment(t) = &mut self.nodes[id].data {
            *t = s.into();
        }
    }

    pub fn clone_node(&mut self, id: Id, deep: bool) -> Id {
        let mut data = self.nodes[id].data.clone();
        if let Data::Element(e) = &mut data {
            e.shadow = None;
            if let Some(t) = e.template {
                e.template = Some(if deep { self.clone_node(t, true) } else { self.create_fragment() });
            }
        }
        let new = self.push(data);
        if deep {
            for c in self.nodes[id].children.clone() {
                let k = self.clone_node(c, true);
                self.nodes[k].parent = Some(new);
                self.nodes[new].children.push(k);
            }
        }
        new
    }

    /// Descendants in document order, without entering templates or shadow roots.
    pub fn descendants(&self, id: Id) -> Vec<Id> {
        let mut out = vec![];
        let mut stack: Vec<Id> = self.nodes[id].children.iter().rev().copied().collect();
        while let Some(n) = stack.pop() {
            out.push(n);
            stack.extend(self.nodes[n].children.iter().rev());
        }
        out
    }

    pub fn find(&self, tag: &str) -> Option<Id> {
        self.descendants(DOC).into_iter().find(|&n| self.tag(n) == tag)
    }

    /// Whether a checkbox, radio button or option is currently on.
    pub fn is_checked(&self, id: Id) -> bool {
        let default = if self.tag(id) == "option" { "selected" } else { "checked" };
        self.checks.get(&id).copied().unwrap_or_else(|| self.attr(id, default).is_some())
    }

    /// The option a single-choice `<select>` shows.
    pub fn selected_option(&self, select: Id) -> Option<Id> {
        let opts: Vec<Id> = self.descendants(select).into_iter().filter(|&n| self.tag(n) == "option").collect();
        let on = opts.iter().rev().copied().find(|&o| self.is_checked(o));
        let multiple = self.attr(select, "multiple").is_some();
        on.or_else(|| if multiple { None } else { opts.iter().copied().find(|&o| self.attr(o, "disabled").is_none()) })
    }

    /// Current value of a form control.
    pub fn value(&self, id: Id) -> String {
        if let Some(v) = self.values.get(&id) {
            return v.clone();
        }
        match self.tag(id) {
            "textarea" => self.text(id),
            "select" => self.selected_option(id).map(|o| self.value(o)).unwrap_or_default(),
            "option" => self.attr(id, "value").map(String::from).unwrap_or_else(|| self.text(id).trim().into()),
            "input" => {
                let on = matches!(self.attr(id, "type"), Some("checkbox" | "radio"));
                self.attr(id, "value").unwrap_or(if on { "on" } else { "" }).into()
            }
            _ => self.attr(id, "value").unwrap_or("").into(),
        }
    }

    /// Topmost node reachable through parent links.
    pub fn root(&self, mut id: Id) -> Id {
        while let Some(p) = self.nodes[id].parent {
            id = p;
        }
        id
    }

    /// Where content reads and writes go: a template's contents, or the node.
    fn content(&self, id: Id) -> Id {
        self.el(id).and_then(|e| e.template).unwrap_or(id)
    }

    pub fn parse_fragment(&mut self, context: Id, html: &str) -> Id {
        let name = match self.el(context) {
            Some(e) => e.name.clone(),
            None => QualName::new(None, ns!(html), LocalName::from("body")),
        };
        let base = self.len();
        let dom = std::mem::take(self);
        let sink = Sink { root: RefCell::new(None), dom: RefCell::new(dom) };
        // The fragment algorithm builds an <html> root inside a fresh fragment.
        let holder = sink.dom.borrow_mut().create_fragment();
        *sink.root.borrow_mut() = Some(holder);
        *self = feed(parse_fragment(sink, opts(), name, vec![], true), html);
        debug_assert!(self.len() > base);
        let frag = self.create_fragment();
        for top in self.nodes[holder].children.clone() {
            for c in self.nodes[top].children.clone() {
                self.insert(frag, c, None);
            }
        }
        frag
    }

    pub fn set_inner(&mut self, id: Id, html: &str) {
        let frag = self.parse_fragment(id, html);
        let target = self.content(id);
        for c in std::mem::take(&mut self.nodes[target].children) {
            self.nodes[c].parent = None;
        }
        self.insert(target, frag, None);
    }

    pub fn inner_html(&self, id: Id) -> String {
        let mut out = String::new();
        for &c in &self.nodes[self.content(id)].children {
            self.serialize(c, &mut out);
        }
        out
    }

    pub fn outer_html(&self, id: Id) -> String {
        let mut out = String::new();
        self.serialize(id, &mut out);
        out
    }

    fn serialize(&self, id: Id, out: &mut String) {
        match &self.nodes[id].data {
            Data::Document | Data::Fragment => out.push_str(&self.inner_html(id)),
            Data::Doctype(n) => {
                out.push_str("<!DOCTYPE ");
                out.push_str(n);
                out.push('>');
            }
            Data::Comment(s) => {
                out.push_str("<!--");
                out.push_str(s);
                out.push_str("-->");
            }
            Data::Text(s) => {
                let raw = self.nodes[id].parent.is_some_and(|p| {
                    matches!(self.tag(p), "script" | "style" | "xmp" | "iframe" | "noembed" | "noframes" | "plaintext")
                });
                if raw { out.push_str(s) } else { escape(s, false, out) }
            }
            Data::Element(e) => {
                let tag = &*e.name.local;
                out.push('<');
                out.push_str(tag);
                for (k, v) in &e.attrs {
                    out.push(' ');
                    out.push_str(k);
                    out.push_str("=\"");
                    escape(v, true, out);
                    out.push('"');
                }
                out.push('>');
                if VOID.contains(&tag) && &*e.name.ns == HTML_NS {
                    return;
                }
                out.push_str(&self.inner_html(id));
                out.push_str("</");
                out.push_str(tag);
                out.push('>');
            }
        }
    }
}

fn escape(s: &str, attr: bool, out: &mut String) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '\u{a0}' => out.push_str("&nbsp;"),
            '"' if attr => out.push_str("&quot;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            c => out.push(c),
        }
    }
}

fn opts() -> ParseOpts {
    let mut o = ParseOpts::default();
    o.tree_builder.scripting_enabled = true;
    o
}

/// Feeds html5ever's tree construction into a [`Dom`].
struct Sink {
    dom: RefCell<Dom>,
    /// Stands in for the document while parsing a fragment.
    root: RefCell<Option<Id>>,
}

impl Sink {
    fn new(dom: Dom) -> Self {
        Sink { dom: RefCell::new(dom), root: RefCell::new(None) }
    }

    fn add(&self, parent: Id, before: Option<Id>, child: NodeOrText<Id>) {
        let mut dom = self.dom.borrow_mut();
        match child {
            NodeOrText::AppendNode(n) => {
                dom.insert(parent, n, before);
            }
            NodeOrText::AppendText(t) => {
                // Adjacent character tokens belong to a single text node.
                let prev = match before {
                    Some(b) => dom.sibling(b, -1),
                    None => dom.nodes[parent].children.last().copied(),
                };
                if let Some(Data::Text(s)) = prev.map(|p| &mut dom.nodes[p].data) {
                    s.push_str(&t);
                    return;
                }
                let n = dom.create_text(&t);
                dom.insert(parent, n, before);
            }
        }
    }
}

fn plain(attrs: Vec<Attribute>) -> Vec<(String, String)> {
    attrs
        .into_iter()
        .map(|a| {
            let k = match &a.name.prefix {
                Some(p) => format!("{}:{}", p, a.name.local),
                None => a.name.local.to_string(),
            };
            (k, a.value.to_string())
        })
        .collect()
}

/// No real page comes near this, and beyond it every new tag takes the parser longer.
const MAX_NESTING: usize = 3000;

fn feed(mut p: Parser<Sink>, html: &str) -> Dom {
    let mut rest = html;
    while !rest.is_empty() {
        let (now, later) = rest.split_at(rest.floor_char_boundary(16384));
        rest = later;
        p.process(StrTendril::from(now));
        let mut d = p.tokenizer.sink.sink.dom.borrow_mut();
        let last = d.nodes.len() - 1;
        if !rest.is_empty() && std::iter::successors(Some(last), |&n| d.nodes[n].parent).nth(MAX_NESTING).is_some() {
            d.cut = true;
            break;
        }
    }
    p.finish()
}

impl TreeSink for Sink {
    type Handle = Id;
    type Output = Dom;
    type ElemName<'a> = Ref<'a, QualName>;

    fn finish(self) -> Dom {
        self.dom.into_inner()
    }
    fn parse_error(&self, _: Cow<'static, str>) {}
    fn get_document(&self) -> Id {
        self.root.borrow().unwrap_or(DOC)
    }
    fn elem_name<'a>(&'a self, t: &'a Id) -> Self::ElemName<'a> {
        Ref::map(self.dom.borrow(), |d| &d.el(*t).expect("parser only names elements").name)
    }
    fn create_element(&self, name: QualName, attrs: Vec<Attribute>, _: ElementFlags) -> Id {
        self.dom.borrow_mut().create_named(name, plain(attrs))
    }
    fn create_comment(&self, t: StrTendril) -> Id {
        self.dom.borrow_mut().create_comment(&t)
    }
    fn create_pi(&self, target: StrTendril, data: StrTendril) -> Id {
        self.dom.borrow_mut().create_comment(&format!("?{target} {data}"))
    }
    fn append(&self, p: &Id, c: NodeOrText<Id>) {
        self.add(*p, None, c)
    }
    fn append_based_on_parent_node(&self, el: &Id, prev: &Id, c: NodeOrText<Id>) {
        if self.dom.borrow().node(*el).parent.is_some() {
            self.append_before_sibling(el, c)
        } else {
            self.append(prev, c)
        }
    }
    fn append_doctype_to_document(&self, name: StrTendril, _: StrTendril, _: StrTendril) {
        let mut d = self.dom.borrow_mut();
        let n = d.push(Data::Doctype(name.to_string()));
        d.insert(DOC, n, None);
    }
    fn get_template_contents(&self, t: &Id) -> Id {
        self.dom.borrow().content(*t)
    }
    fn same_node(&self, a: &Id, b: &Id) -> bool {
        a == b
    }
    fn set_quirks_mode(&self, _: QuirksMode) {}
    fn append_before_sibling(&self, s: &Id, c: NodeOrText<Id>) {
        let parent = self.dom.borrow().node(*s).parent;
        if let Some(p) = parent {
            self.add(p, Some(*s), c)
        }
    }
    fn add_attrs_if_missing(&self, t: &Id, attrs: Vec<Attribute>) {
        let mut d = self.dom.borrow_mut();
        let have: HashSet<String> = d.el(*t).map(|e| e.attrs.iter().map(|a| a.0.clone()).collect()).unwrap_or_default();
        for (k, v) in plain(attrs) {
            if !have.contains(&k) {
                d.set_attr(*t, &k, &v);
            }
        }
    }
    fn remove_from_parent(&self, t: &Id) {
        self.dom.borrow_mut().detach(*t)
    }
    fn reparent_children(&self, n: &Id, p: &Id) {
        let mut d = self.dom.borrow_mut();
        for c in d.nodes[*n].children.clone() {
            d.insert(*p, c, None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_and_repairs_markup() {
        let d = Dom::parse("<!doctype html><title>a&amp;b</title><p>one<p>two<br>x<script>1<2</script>");
        assert_eq!(
            d.outer_html(DOC),
            "<!DOCTYPE html><html><head><title>a&amp;b</title></head><body><p>one</p><p>two<br>x<script>1<2</script></p></body></html>"
        );
    }

    #[test]
    fn inner_html_respects_context_and_templates() {
        let mut d = Dom::parse("<table></table><template><b>t</b></template>");
        let table = d.find("table").unwrap();
        d.set_inner(table, "<tr><td>1");
        assert_eq!(d.inner_html(table), "<tbody><tr><td>1</td></tr></tbody>");
        let t = d.find("template").unwrap();
        assert!(d.node(t).children.is_empty());
        assert_eq!(d.inner_html(t), "<b>t</b>");
    }

    #[test]
    fn refuses_cycles() {
        let mut d = Dom::parse("<div><p></p></div>");
        let (div, p) = (d.find("div").unwrap(), d.find("p").unwrap());
        assert!(!d.insert(p, div, None));
        assert!(!d.insert(div, div, None));
    }

    #[test]
    fn survives_deep_nesting() {
        let d = Dom::parse(&"<div>".repeat(3000));
        assert!(d.outer_html(DOC).len() > 30000);
    }
}
