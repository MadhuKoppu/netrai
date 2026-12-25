//! Just enough CSS to know what a page hides. No layout: only the properties that
//! take text out of sight, resolved through the normal cascade.

use crate::dom::{DOC, Dom, Id};
use crate::selector::{Key, Selector};
use std::collections::{HashMap, HashSet};

/// The properties that matter, by index into a rule's declarations.
const PROPS: &[&str] = &["display", "visibility", "opacity", "font-size", "left", "top", "text-indent", "clip", "clip-path", "filter", "content-visibility", "height", "max-height", "overflow", "-webkit-text-fill-color", "background-clip", "-webkit-background-clip"];
const GONE: std::ops::Range<usize> = 0..2;
const FAINT: std::ops::Range<usize> = 2..11;
const HEIGHTS: std::ops::Range<usize> = 11..13;
const OVERFLOW: usize = 13;
const FILL: usize = 14;
const CLIPS: std::ops::Range<usize> = 15..17;

/// The window every page is told it has.
const WIDTH: f64 = 1280.0;
const HEIGHT: f64 = 800.0;

#[derive(Debug, Clone, Copy)]
struct Decl {
    prop: usize,
    conceals: bool,
    important: bool,
}

#[derive(Debug)]
struct Rule {
    selector: Selector,
    specificity: usize,
    decls: Vec<Decl>,
}

#[derive(Debug, Default)]
pub struct Sheet(Vec<Rule>);

impl Sheet {
    pub fn parse(css: &str) -> Self {
        let mut clean = String::with_capacity(css.len());
        let mut rest = css;
        while let Some((a, b)) = rest.split_once("/*") {
            clean.push_str(a);
            rest = b.split_once("*/").map_or("", |x| x.1);
        }
        clean.push_str(rest);
        let mut sheet = Sheet::default();
        sheet.rules(&clean, 0);
        sheet
    }

    fn rules(&mut self, css: &str, depth: usize) {
        let mut rest = css;
        while let Some(open) = rest.find('{') {
            // Anything before a semicolon is a statement such as @import.
            let head = rest[..open].rsplit(';').next().unwrap_or("").trim();
            let Some(close) = closing(&rest[open..]) else { return };
            let body = &rest[open + 1..open + close];
            rest = &rest[open + close + 1..];
            if let Some(at) = head.strip_prefix('@') {
                let (name, condition) = at.split_once(|c: char| c.is_whitespace() || c == '(').map_or((at, ""), |(n, _)| (n, &at[n.len()..]));
                let applies = match name.to_ascii_lowercase().as_str() {
                    "media" => media(condition),
                    "supports" | "layer" => true,
                    _ => false,
                };
                if applies && depth < 8 {
                    self.rules(body, depth + 1);
                }
                continue;
            }
            let decls = declarations(body);
            if decls.is_empty() {
                continue;
            }
            for s in split_top(head, ',') {
                if let Ok(selector) = Selector::parse(s.trim()) {
                    self.0.push(Rule { selector, specificity: specificity(s), decls: decls.clone() });
                }
            }
        }
    }
}

/// Offset of the brace that closes the one `s` starts with.
fn closing(s: &str) -> Option<usize> {
    let (mut depth, mut quote) = (0, None);
    let mut chars = s.char_indices();
    while let Some((i, c)) = chars.next() {
        match (quote, c) {
            (_, '\\') => {
                chars.next();
            }
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, '{') => depth += 1,
            (None, '}') => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

/// Split on `sep` where it is not inside brackets.
fn split_top(s: &str, sep: char) -> Vec<&str> {
    let (mut depth, mut from, mut out) = (0, 0, vec![]);
    for (i, c) in s.char_indices() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth -= 1,
            c if c == sep && depth == 0 => {
                out.push(&s[from..i]);
                from = i + c.len_utf8();
            }
            _ => {}
        }
    }
    out.push(&s[from..]);
    out
}

fn specificity(s: &str) -> usize {
    let count = |c: &[char]| s.matches(c).count();
    let tags = s.split([' ', '>', '+', '~']).filter(|p| p.starts_with(|c: char| c.is_alphabetic())).count();
    count(&['#']) * 10_000 + count(&['.', '[', ':']) * 100 + tags
}

fn declarations(css: &str) -> Vec<Decl> {
    let mut out: Vec<Decl> = vec![];
    for part in css.split(';') {
        // A nested rule is not a declaration of its parent.
        let part = part.rsplit('}').next().unwrap_or("");
        let Some((k, v)) = part.split_once(':').filter(|_| !part.contains('{')) else { continue };
        let Some(prop) = PROPS.iter().position(|p| k.trim().eq_ignore_ascii_case(p)) else { continue };
        let v = v.trim().to_ascii_lowercase();
        let (v, important) = v.strip_suffix("!important").map_or((v.as_str(), false), |v| (v.trim(), true));
        out.retain(|d| d.prop != prop || (d.important && !important));
        if !out.iter().any(|d| d.prop == prop) {
            out.push(Decl { prop, conceals: conceals(prop, v), important });
        }
    }
    out
}

/// Whether a value takes the element out of sight.
fn conceals(prop: usize, v: &str) -> bool {
    let number = |v: &str| v.trim_end_matches(|c: char| c.is_ascii_alphabetic() || c == '%').parse::<f64>().ok();
    match PROPS[prop] {
        "display" => v == "none",
        "visibility" => matches!(v, "hidden" | "collapse"),
        "opacity" | "height" | "max-height" => number(v) == Some(0.0),
        "font-size" => number(v) == Some(0.0) || v == "1px",
        "left" | "top" | "text-indent" => number(v).is_some_and(|n| n <= if v.ends_with("em") { -60.0 } else { -900.0 }) && !v.ends_with('%'),
        "clip" => {
            let sides: Vec<&str> = v.trim_start_matches("rect(").trim_end_matches(')').split([',', ' ']).filter(|s| !s.is_empty()).map(|s| s.trim_end_matches("px")).collect();
            v.starts_with("rect(") && sides.len() == 4 && sides.iter().all(|s| *s == sides[0] && *s != "auto")
        }
        "clip-path" => v.replace(' ', "").starts_with("circle(0") || v.strip_prefix("inset(").and_then(number_in).is_some_and(|n| n >= 50.0),
        "filter" => v.replace(' ', "").contains("opacity(0)") || v.replace(' ', "").contains("opacity(0%)"),
        "content-visibility" => v == "hidden",
        "overflow" => matches!(v, "hidden" | "clip"),
        "-webkit-text-fill-color" => v == "transparent",
        "background-clip" | "-webkit-background-clip" => v == "text",
        _ => false,
    }
}

fn number_in(v: &str) -> Option<f64> {
    v.split([' ', ')']).next()?.strip_suffix('%')?.parse().ok()
}

/// Evaluate a media query list for a 1280 by 800 desktop screen with a mouse.
pub fn media(list: &str) -> bool {
    let list = list.trim().to_ascii_lowercase();
    list.is_empty() || split_top(&list, ',').into_iter().any(|q| {
        let q = q.trim();
        let (q, negate) = q.strip_prefix("not ").map_or((q, false), |q| (q, true));
        let q = q.strip_prefix("only ").unwrap_or(q);
        q.split(" and ").all(feature) != negate
    })
}

fn feature(f: &str) -> bool {
    let f = f.trim().trim_start_matches('(').trim_end_matches(')').trim();
    let px = |v: &str| {
        let v = v.trim();
        let unit = v.trim_start_matches(|c: char| c.is_ascii_digit() || matches!(c, '.' | '-' | '+'));
        let n: f64 = v[..v.len() - unit.len()].parse().ok()?;
        Some(if unit.ends_with("em") { n * 16.0 } else { n })
    };
    let have = |name: &str| match name.trim() {
        "width" | "device-width" => Some(WIDTH),
        "height" | "device-height" => Some(HEIGHT),
        _ => None,
    };
    if let Some((k, v)) = f.split_once(':') {
        let (k, v) = (k.trim(), v.trim());
        for (edge, sign) in [("min-", 1.0), ("max-", -1.0)] {
            if let Some(size) = k.strip_prefix(edge).and_then(have) {
                return px(v).is_some_and(|n| (size - n) * sign >= 0.0);
            }
        }
        return matches!(
            (k, v),
            ("orientation", "landscape") | ("hover" | "any-hover", "hover") | ("pointer" | "any-pointer", "fine") | ("prefers-color-scheme", "light") | ("prefers-reduced-motion", "reduce")
        );
    }
    // Range form: (width >= 600px) or (400px <= width < 900px).
    let parts: Vec<&str> = f.split(['<', '>', '=']).map(str::trim).filter(|p| !p.is_empty()).collect();
    if parts.len() > 1 {
        let ops: Vec<&str> = f.split(|c| !matches!(c, '<' | '>' | '=')).filter(|o| !o.is_empty()).collect();
        let value = |p: &str| have(p).or_else(|| px(p));
        return ops.len() + 1 == parts.len()
            && ops.iter().zip(parts.windows(2)).all(|(op, w)| match (value(w[0]), value(w[1])) {
                (Some(a), Some(b)) => (op.contains('<') && a < b) || (op.contains('>') && a > b) || (op.contains('=') && a == b),
                _ => false,
            });
    }
    matches!(f, "all" | "screen" | "hover" | "pointer" | "color")
}

/// Rewrite the styles of a shadow tree so that they reach only elements marked as part of it.
pub fn scoped(css: &str, mark: &str) -> String {
    let (mut out, mut rest) = (String::new(), css);
    while let Some(open) = rest.find('{') {
        let Some(close) = closing(&rest[open..]) else { break };
        let from = rest[..open].rfind([';', '/']).map_or(0, |i| i + 1);
        let (before, head, body) = (&rest[..from], rest[from..open].trim(), &rest[open + 1..open + close]);
        rest = &rest[open + close + 1..];
        out.push_str(before);
        let at = head.strip_prefix('@').map(|a| a.split(|c: char| !c.is_ascii_alphabetic()).next().unwrap_or("").to_ascii_lowercase());
        let (head, body) = match at.as_deref() {
            Some("media" | "supports" | "layer" | "container") => (head.into(), scoped(body, mark)),
            Some(_) => (head.into(), body.into()),
            None => (split_top(head, ',').into_iter().map(|s| scope(s.trim(), mark)).collect::<Vec<_>>().join(", "), body.into()),
        };
        out.push_str(&format!("{head} {{{body}}}\n"));
    }
    out + rest
}

fn scope(selector: &str, mark: &str) -> String {
    if let Some((_, s)) = selector.split_once("::slotted(") {
        return format!("slot:where([data-tree=\"{mark}\"]) > {}", s.trim_end_matches(')'));
    }
    let host = format!("[data-host=\"{mark}\"]");
    let s = match selector.split_once(":host(") {
        Some((a, b)) => format!("{a}{host}{}", b.replacen(')', "", 1)),
        None => selector.replace(":host", &host),
    };
    // The subject is what follows the last combinator.
    let (mut depth, mut last) = (0, 0);
    for (i, c) in s.char_indices() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth -= 1,
            ' ' | '>' | '+' | '~' if depth == 0 => last = i + 1,
            _ => {}
        }
    }
    if s[last..].contains(&host) {
        return s;
    }
    let end = s[last..].find("::").map_or(s.len(), |i| last + i);
    format!("{}:where([data-tree=\"{mark}\"]){}", &s[..end], &s[end..])
}

/// What an element's own markup says, before any stylesheet.
fn by_markup(d: &Dom, id: Id) -> bool {
    d.attr(id, "hidden").is_some_and(|v| v != "until-found")
        || (d.tag(id) == "input" && d.attr(id, "type") == Some("hidden"))
        || (d.tag(id) == "dialog" && d.attr(id, "open").is_none())
}

/// Hidden by markup or inline style, on the element or any ancestor.
pub fn is_hidden(d: &Dom, id: Id) -> bool {
    let mut cur = Some(id);
    while let Some(n) = cur {
        if by_markup(d, n) || d.attr(n, "style").is_some_and(|s| declarations(s).iter().any(|x| GONE.contains(&x.prop) && x.conceals)) {
            return true;
        }
        cur = d.node(n).parent;
    }
    false
}

/// Which elements a page keeps out of sight, by markup, inline style or stylesheet.
#[derive(Default)]
pub struct Visibility {
    gone: HashSet<Id>,
    /// Laid out, but not where or how a person could read it.
    faint: HashSet<Id>,
}

impl Visibility {
    pub fn new(d: &Dom) -> Self {
        let mut out = Visibility::default();
        let mut roots = vec![DOC];
        while let Some(root) = roots.pop() {
            out.tree(d, root, &mut roots);
        }
        out
    }

    /// One tree, the document's or a shadow root's: neither styles the other.
    fn tree(&mut self, d: &Dom, root: Id, roots: &mut Vec<Id>) {
        let nodes: Vec<Id> = d.descendants(root).into_iter().filter(|&n| d.el(n).is_some()).collect();
        roots.extend(nodes.iter().filter_map(|&n| d.el(n)?.shadow));
        let adopted = d.rules.get(&root).map(|css| Sheet::parse(css));
        let inline: HashMap<Id, Sheet> = nodes.iter().filter(|&&n| d.tag(n) == "style").map(|&n| (n, Sheet::parse(&(d.text(n) + d.rules.get(&n).map_or("", |s| s.as_str()))))).collect();
        // Rules filed under the part of the selector an element must have.
        let mut filed: HashMap<Key, Vec<(usize, &Rule)>> = HashMap::new();
        let mut order = 0;
        let linked = nodes.iter().filter(|&&n| media(d.attr(n, "media").unwrap_or(""))).filter_map(|n| inline.get(n).or_else(|| d.sheets.get(n)?.as_ref()));
        for r in linked.chain(&adopted).flat_map(|s| &s.0) {
            order += 1;
            filed.entry(r.selector.key()).or_default().push((order, r));
        }
        for &n in &nodes {
            let keys = std::iter::once(Key::Any)
                .chain(std::iter::once(Key::Tag(d.tag(n).to_ascii_lowercase())))
                .chain(d.attr(n, "id").map(|i| Key::Id(i.into())))
                .chain(d.attr(n, "class").unwrap_or("").split_whitespace().map(|c| Key::Class(c.into())));
            // Strongest declaration so far for each property, and whether it conceals.
            let mut won = [((false, 0, 0), false); PROPS.len()];
            let mut offer = |x: &Decl, specificity: usize, order: usize| {
                let rank = (x.important, specificity, order);
                if rank >= won[x.prop].0 {
                    won[x.prop] = (rank, x.conceals);
                }
            };
            let mut seen = HashSet::new();
            for (order, r) in keys.filter_map(|k| filed.get(&k)).flatten() {
                if seen.insert(*order) && r.selector.matches(d, n, root) {
                    r.decls.iter().for_each(|x| offer(x, r.specificity, *order));
                }
            }
            let own = d.attr(n, "style").map(declarations).unwrap_or_default();
            own.iter().for_each(|x| offer(x, usize::MAX, usize::MAX));
            let on = |r: std::ops::Range<usize>| won[r].iter().any(|w| w.1);
            // Pages often hide the whole body until their fonts arrive.
            let frame = matches!(d.tag(n), "html" | "body") && own.is_empty();
            if by_markup(d, n) || (on(GONE) && !frame) {
                self.gone.insert(n);
            }
            if !frame && (on(FAINT) || (on(HEIGHTS) && won[OVERFLOW].1) || (won[FILL].1 && !on(CLIPS))) {
                self.faint.insert(n);
            }
        }
    }

    /// Markup and inline styles alone, which is quick enough for scripts to ask often.
    pub fn markup_only(d: &Dom, under: Id) -> Self {
        let own = |&n: &Id| by_markup(d, n) || d.attr(n, "style").is_some_and(|s| declarations(s).iter().any(|x| GONE.contains(&x.prop) && x.conceals));
        Visibility { gone: d.descendants(under).into_iter().filter(own).collect(), ..Default::default() }
    }

    /// Count text that is laid out but unreadable as hidden too.
    pub fn strict(mut self) -> Self {
        self.gone.extend(self.faint.drain());
        self
    }

    /// Not displayed. Says nothing about ancestors.
    pub fn hidden(&self, id: Id) -> bool {
        self.gone.contains(&id)
    }

    pub fn faint(&self, id: Id) -> bool {
        self.faint.contains(&id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_queries() {
        for (q, want) in [
            ("", true), ("print", false), ("screen, print", true), ("only screen and (min-width: 48em)", true), ("(max-width:600px)", false),
            ("not print", true), ("(width >= 640px)", true), ("(400px <= width < 900px)", false), ("screen and (min-width:1px) and (max-width:2000px)", true),
        ] {
            assert_eq!(media(q), want, "{q}");
        }
    }

    #[test]
    fn finds_every_way_of_hiding() {
        let page = "<style>
            .sr{position:absolute;clip:rect(0, 0, 0, 0)} .off{position:absolute;left:-9999px} .zero{opacity:0} .zero.on{opacity:1}
            .fold{height:0;overflow:hidden} .short{height:0} .tiny{font-size:0px} .imp{display:none!important} .cp{clip-path:inset(50%)}
            @media (max-width:600px){.phone{display:none}} @media screen{@supports (display:grid){.deep{display:none}}}
            .a:hover{display:none} p:is(.x,.y){display:none} .nest{color:red;& .kid{display:none}}
            </style>
            <p class=sr><p class=off><p class=zero><p class='zero on'><p class=fold><p class=short><p class=tiny><p class=imp style='display:block'>
            <p class=cp><p class=phone><p class=deep><p class=a><p class=y><p class=nest><p class=zero style='opacity:1'><p style='visibility:hidden'>";
        let d = Dom::parse(page);
        let v = Visibility::new(&d).strict();
        let got: Vec<u8> = d.descendants(DOC).into_iter().filter(|&n| d.tag(n) == "p").map(|n| v.hidden(n) as u8).collect();
        assert_eq!(got, [1, 1, 1, 0, 1, 0, 1, 1, 1, 0, 1, 0, 1, 0, 0, 1]);
    }
}
