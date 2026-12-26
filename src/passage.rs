//! A page as one run of words, each remembering the text nodes it came from.

use crate::dom::{DOC, Data, Dom, Id, SVG_NS};
use crate::extract::BLOCK;
use crate::layout::Layout;
use crate::style::Visibility;
use std::ops::Range;
use unicode_normalization::UnicodeNormalization;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Text,
    /// Typed into a form field.
    Value,
    /// A choice in a drop-down list that is not the one showing.
    Choice,
    /// The description of a picture.
    Alt,
    /// Lettering inside an SVG drawing.
    Drawing,
}

#[derive(Debug, Clone)]
pub struct Piece {
    /// The text node, or the element for a value or a description.
    pub node: Id,
    pub kind: Kind,
    pub text: String,
    pub hidden: bool,
    pub struck: bool,
    raised: bool,
    /// Set apart from the text before it by a margin or padding alone.
    gap: bool,
    /// Counts up at every boundary between blocks.
    block: usize,
    /// The table row it is in, if any.
    row: Option<Id>,
}

#[derive(Debug, Clone, Default)]
pub struct Word {
    pub raw: String,
    /// Reduced to what matters for comparison.
    pub folded: String,
    /// The same without a raised ending such as a footnote mark.
    pub base: Option<String>,
    /// Whether a space belongs before it when quoted back.
    pub spaced: bool,
    pub block: usize,
    pub row: Option<Id>,
    /// Pieces and byte ranges it is made of.
    pub parts: Vec<(usize, Range<usize>)>,
}

/// Every piece of text in the document in reading order, code and styles aside.
pub fn pieces(d: &Dom, vis: &Visibility, layout: Option<&Layout>) -> Vec<Piece> {
    let mut w = Walk { d, vis, layout, out: vec![], hosts: vec![], block: 0, gap: false };
    w.node(DOC, State::default(), 0);
    w.out
}

#[derive(Clone, Copy, Default)]
struct State {
    hidden: bool,
    struck: bool,
    raised: bool,
    drawing: bool,
    row: Option<Id>,
}

struct Walk<'a> {
    d: &'a Dom,
    vis: &'a Visibility,
    layout: Option<&'a Layout>,
    out: Vec<Piece>,
    hosts: Vec<Id>,
    block: usize,
    gap: bool,
}

/// Deeper than any real page, and shallow enough for the stack.
const MAX_DEPTH: usize = 600;

impl Walk<'_> {
    fn put(&mut self, node: Id, kind: Kind, text: String, s: State) {
        if !text.is_empty() {
            self.out.push(Piece { node, kind, text, hidden: s.hidden, struck: s.struck, raised: s.raised, gap: std::mem::take(&mut self.gap), block: self.block, row: s.row });
        }
    }

    fn all(&mut self, ids: &[Id], s: State, depth: usize) {
        ids.iter().for_each(|&c| self.node(c, s, depth + 1));
    }

    fn node(&mut self, id: Id, mut s: State, depth: usize) {
        let d = self.d;
        let e = match &d.node(id).data {
            Data::Text(t) => return self.put(id, if s.drawing { Kind::Drawing } else { Kind::Text }, t.clone(), s),
            Data::Element(e) => e,
            _ => return self.all(&d.node(id).children, s, depth),
        };
        let tag = &*e.name.local;
        if matches!(tag, "script" | "style" | "datalist") || depth > MAX_DEPTH {
            return;
        }
        let layout = self.layout;
        let value = |p: &str| layout.and_then(|l| l.style(id, p)).unwrap_or_default();
        let display = value("display");
        s.hidden |= self.vis.hidden(id) || display == "none" || matches!(tag, "head" | "noscript" | "template" | "noframes" | "iframe" | "object" | "audio" | "video" | "canvas");
        s.struck |= matches!(tag, "del" | "s" | "strike") || value("text-decoration-line").contains("line-through");
        s.raised |= tag == "sup";
        s.row = if tag == "tr" { Some(id) } else { s.row };
        s.drawing |= tag == "svg" && *e.name.ns == *SVG_NS;
        s.hidden |= s.drawing && matches!(tag, "title" | "desc" | "metadata" | "defs");
        let block = BLOCK.contains(&tag) || if display.is_empty() || display == "none" {
            matches!(tag, "td" | "th" | "option" | "button" | "textarea" | "select" | "caption")
        } else {
            !matches!(&*display, "inline" | "contents" | "inline-block" | "ruby" | "ruby-base") && !(s.drawing && tag != "text")
        };
        self.block += block as usize;
        // About the width of a space.
        let apart = |side: &str| ["margin", "padding"].iter().filter_map(|p| value(&format!("{p}-{side}")).strip_suffix("px")?.parse::<f32>().ok()).sum::<f32>() >= 3.0;
        self.gap |= !s.hidden && apart("left");
        match tag {
            "input" => {
                let kind = d.attr(id, "type").unwrap_or("text").to_ascii_lowercase();
                s.hidden |= kind == "password";
                if !matches!(&*kind, "checkbox" | "radio" | "file" | "image" | "range" | "color") {
                    self.block += 1;
                    self.put(id, Kind::Value, d.value(id), s);
                    self.block += 1;
                }
            }
            "textarea" => self.put(id, Kind::Value, d.value(id), s),
            "img" => self.put(id, Kind::Alt, d.attr(id, "alt").map(|a| format!(" {a} ")).unwrap_or_default(), s),
            "br" => self.put(id, Kind::Text, " ".into(), s),
            "option" => {
                let mut up = d.node(id).parent;
                while up.is_some_and(|p| d.tag(p) != "select") {
                    up = up.and_then(|p| d.node(p).parent);
                }
                // Only the current choice is laid out, so the others look undisplayed.
                let showing = up.is_some_and(|l| d.selected_option(l) == Some(id));
                s.hidden = up.is_some_and(|l| self.vis.hidden(l) || self.layout.is_some_and(|x| x.style(l, "display").as_deref() == Some("none")));
                self.put(id, if showing { Kind::Text } else { Kind::Choice }, d.text(id), s);
                if showing && let (Some(p), Some(&t)) = (self.out.last_mut(), d.node(id).children.first()) {
                    p.node = t;
                }
            }
            "slot" if !self.hosts.is_empty() => {
                let host = self.hosts.pop().unwrap_or(DOC);
                let wanted = d.attr(id, "name").unwrap_or("");
                let given: Vec<Id> = d.node(host).children.iter().copied().filter(|&c| d.attr(c, "slot").unwrap_or("") == wanted).collect();
                if given.is_empty() {
                    self.hosts.push(host);
                    self.all(&d.node(id).children, s, depth);
                } else {
                    self.all(&given, s, depth);
                    self.hosts.push(host);
                }
            }
            _ => {
                let under = e.shadow.or(e.template).map_or(&d.node(id).children, |t| &d.node(t).children);
                if e.shadow.is_some() {
                    self.hosts.push(id);
                }
                self.all(under, s, depth);
                if e.shadow.is_some() {
                    self.hosts.pop();
                }
            }
        }
        self.gap |= !s.hidden && apart("right");
        self.block += block as usize;
    }
}

/// Scripts written without spaces between words, where every character counts as one.
fn unspaced(c: char) -> bool {
    matches!(c, '\u{e00}'..='\u{eff}' | '\u{1000}'..='\u{109f}' | '\u{1780}'..='\u{17ff}' | '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}' | '\u{f900}'..='\u{faff}' | '\u{20000}'..='\u{323af}')
}

/// Marks that attach to the character before them.
fn attached(c: char) -> bool {
    matches!(c, '\u{e31}' | '\u{e34}'..='\u{e3a}' | '\u{e47}'..='\u{e4e}' | '\u{eb1}' | '\u{eb4}'..='\u{ebc}' | '\u{ec8}'..='\u{ecd}' | '\u{102b}'..='\u{103e}' | '\u{17b4}'..='\u{17d3}' | '\u{3099}' | '\u{309a}')
}

fn punctuation(c: char) -> bool {
    matches!(c, '\u{3000}'..='\u{303f}' | '\u{ff0c}' | '\u{ff0e}' | '\u{ff1a}' | '\u{ff1b}' | '\u{ff01}' | '\u{ff1f}' | '\u{ff08}' | '\u{ff09}')
}

/// One word reduced to what matters for comparison. Digits and signs survive, so
/// "$150,000" never matches "$160,000"; only case and typography are forgiven.
pub fn fold(word: &str) -> String {
    let mut w = String::new();
    let mut raised = false;
    for c in word.nfc() {
        let was = std::mem::replace(&mut raised, matches!(c, '\u{b2}' | '\u{b3}' | '\u{b9}' | '\u{2070}' | '\u{2074}'..='\u{2079}'));
        match c {
            '\u{2018}' | '\u{2019}' | '\u{2032}' => w.push('\''),
            '\u{201c}' | '\u{201d}' | '\u{201e}' | '\u{ab}' | '\u{bb}' | '\u{2033}' => w.push('"'),
            '\u{2010}'..='\u{2015}' | '\u{2212}' => w.push('-'),
            '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{ad}' | '\u{feff}' | '\u{fe0e}' | '\u{fe0f}' => {}
            '\u{fb00}'..='\u{fb04}' => w.push_str(["ff", "fi", "fl", "ffi", "ffl"][c as usize - 0xfb00]),
            // Full-width forms of plain characters.
            '\u{ff01}'..='\u{ff5e}' => w.extend(char::from_u32(c as u32 - 0xfee0)),
            _ if raised => {
                if !was {
                    w.push('^');
                }
                w.push(match c {
                    '\u{b9}' => '1',
                    '\u{b2}' => '2',
                    '\u{b3}' => '3',
                    c => char::from_digit(c as u32 - 0x2070, 10).unwrap_or('0'),
                });
            }
            c => w.extend(c.to_lowercase()),
        }
    }
    let edge = |c: char| matches!(c, '"' | '\'' | '.' | ',' | ';' | ':' | '!' | '?' | '(' | ')' | '[' | ']' | '…') || punctuation(c);
    let t = w.trim_end_matches(edge);
    let start = t.trim_start_matches(edge);
    // ".5" is not "5", and accountants write a loss as "(1,200)".
    let point = &t[..t.len() - start.len()];
    let kept = if point.ends_with('.') && start.starts_with(|c: char| c.is_ascii_digit()) { &t[point.len() - 1..] } else { start };
    let digits = kept.chars().filter(char::is_ascii_digit).count();
    let year = digits == 4 && kept.len() == 4;
    if point.contains('(') && w[t.len()..].starts_with(')') && digits > 0 && !year && !kept.contains(char::is_alphabetic) {
        return format!("({kept})");
    }
    // A bullet or a lone dash is layout, not a word.
    if kept.chars().all(|c| matches!(c, '-' | '•' | '·' | '*' | '|' | '^' | '▾')) { String::new() } else { kept.into() }
}

/// Split into words the pieces that `keep` accepts, as if the others were not there.
/// With `gaps`, a margin between two letters parts words like a space does.
pub fn words(pieces: &[Piece], gaps: bool, keep: impl Fn(&Piece) -> bool) -> Vec<Word> {
    let mut out: Vec<Word> = vec![];
    let mut now = Word { spaced: true, ..Default::default() };
    // Where the raised ending starts, and the text to fold.
    let (mut text, mut base): (String, Option<usize>) = Default::default();
    let mut finish = |now: &mut Word, text: &mut String, base: &mut Option<usize>, spaced: bool| {
        now.folded = fold(text);
        now.base = base.take().map(|b| fold(&text[..b])).filter(|b| !b.is_empty());
        text.clear();
        let next = Word { spaced, block: now.block, row: now.row, ..Default::default() };
        let done = std::mem::replace(now, next);
        if !done.folded.is_empty() {
            out.push(done);
        } else if !done.raw.is_empty() {
            // Kept so that quoting back reads as the page does.
            now.spaced |= done.spaced;
            if let Some(last) = out.last_mut().filter(|_| !done.spaced) {
                last.raw.push_str(&done.raw);
            }
        }
    };
    for (i, p) in pieces.iter().enumerate().filter(|(_, p)| keep(p)) {
        if p.block != now.block {
            finish(&mut now, &mut text, &mut base, true);
            (now.block, now.row) = (p.block, p.row);
        }
        for (at, c) in p.text.char_indices() {
            if c.is_whitespace() {
                finish(&mut now, &mut text, &mut base, true);
                now.spaced = true;
                continue;
            }
            let alone = unspaced(c) || punctuation(c);
            if !attached(c) && !now.raw.is_empty() && (alone || now.raw.chars().next().is_some_and(unspaced)) {
                finish(&mut now, &mut text, &mut base, false);
            }
            if gaps && p.gap && at == 0 && c.is_alphabetic() && text.ends_with(char::is_alphabetic) {
                finish(&mut now, &mut text, &mut base, true);
            }
            if p.raised && base.is_none() && !text.is_empty() {
                base = Some(text.len());
                text.push('^');
            }
            let end = at + c.len_utf8();
            match now.parts.last_mut() {
                Some((n, r)) if *n == i => r.end = end,
                _ => now.parts.push((i, at..end)),
            }
            now.raw.push(c);
            text.push(c);
        }
    }
    finish(&mut now, &mut text, &mut base, true);
    out
}

/// The words of a quotation, which has no markup.
pub fn quoted(quote: &str) -> Vec<Word> {
    let p = Piece { node: DOC, kind: Kind::Text, text: quote.into(), hidden: false, struck: false, raised: false, gap: false, block: 0, row: None };
    words(&[p], false, |_| true)
}

/// Words put back together as running text.
pub fn join(words: &[Word]) -> String {
    let mut s = String::new();
    for w in words {
        if w.spaced && !s.is_empty() {
            s.push(' ');
        }
        s.push_str(&w.raw);
    }
    s
}
