//! CSS selector parsing and matching against the arena DOM.

use crate::dom::{DOC, Data, Dom, Id};

#[derive(Debug, Clone)]
enum Simple {
    Any,
    Tag(String),
    Id(String),
    Class(String),
    Attr { name: String, op: u8, value: String, fold: bool },
    Is(Vec<Complex>),
    Not(Vec<Complex>),
    Has(Vec<Complex>),
    /// `an+b`, counted from the end when `last`, among same-tag siblings when `of_type`.
    Nth { a: i32, b: i32, last: bool, of_type: bool },
    Root,
    Empty,
    Checked,
    Disabled(bool),
    Scope,
    Never,
}

/// Compounds left to right, each with the combinator that precedes it.
type Complex = Vec<(char, Vec<Simple>)>;

#[derive(Debug, Clone)]
pub struct Selector(Vec<Complex>);

/// Something an element must have for a selector to match it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Key {
    Id(String),
    Class(String),
    Tag(String),
    Any,
}

struct Parser<'a> {
    s: &'a [char],
    i: usize,
}

impl Parser<'_> {
    fn peek(&self) -> Option<char> {
        self.s.get(self.i).copied()
    }
    fn eat(&mut self, c: char) -> bool {
        let hit = self.peek() == Some(c);
        self.i += hit as usize;
        hit
    }
    fn ws(&mut self) -> bool {
        let start = self.i;
        while self.peek().is_some_and(char::is_whitespace) {
            self.i += 1;
        }
        self.i > start
    }

    fn ident(&mut self) -> Result<String, String> {
        let mut out = String::new();
        while let Some(c) = self.peek() {
            if c == '\\' {
                self.i += 1;
                let mut hex = String::new();
                while hex.len() < 6 && self.peek().is_some_and(|c| c.is_ascii_hexdigit()) {
                    hex.push(self.s[self.i]);
                    self.i += 1;
                }
                if !hex.is_empty() {
                    if self.peek() == Some(' ') {
                        self.i += 1;
                    }
                    out.push(u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32).unwrap_or('\u{fffd}'));
                } else if let Some(c) = self.peek() {
                    out.push(c);
                    self.i += 1;
                }
            } else if c.is_alphanumeric() || c == '-' || c == '_' || !c.is_ascii() {
                out.push(c);
                self.i += 1;
            } else {
                break;
            }
        }
        if out.is_empty() { Err(format!("expected a name at position {}", self.i)) } else { Ok(out) }
    }

    fn list(&mut self, nested: bool) -> Result<Vec<Complex>, String> {
        let mut out = vec![];
        loop {
            out.push(self.complex(nested)?);
            if !self.eat(',') {
                break;
            }
        }
        Ok(out)
    }

    fn complex(&mut self, nested: bool) -> Result<Complex, String> {
        let mut out: Complex = vec![];
        let mut comb = ' ';
        self.ws();
        if let Some(c @ ('>' | '+' | '~')) = self.peek().filter(|_| nested) {
            comb = c;
            self.i += 1;
            self.ws();
        }
        loop {
            out.push((comb, self.compound()?));
            let spaced = self.ws();
            match self.peek() {
                None | Some(',') | Some(')') => return Ok(out),
                Some(c @ ('>' | '+' | '~')) => {
                    comb = c;
                    self.i += 1;
                    self.ws();
                }
                Some(_) if spaced => comb = ' ',
                Some(c) => return Err(format!("unexpected '{c}'")),
            }
        }
    }

    fn compound(&mut self) -> Result<Vec<Simple>, String> {
        let mut out = vec![];
        loop {
            match self.peek() {
                Some('*') => {
                    self.i += 1;
                    out.push(Simple::Any);
                }
                Some('#') => {
                    self.i += 1;
                    out.push(Simple::Id(self.ident()?));
                }
                Some('.') => {
                    self.i += 1;
                    out.push(Simple::Class(self.ident()?));
                }
                Some('[') => {
                    self.i += 1;
                    out.push(self.attr()?);
                }
                Some(':') => {
                    self.i += 1;
                    if self.eat(':') {
                        self.ident()?;
                        out.push(Simple::Never);
                    } else {
                        out.push(self.pseudo()?);
                    }
                }
                Some(c) if out.is_empty() && (c.is_alphanumeric() || matches!(c, '_' | '-' | '\\') || !c.is_ascii()) => {
                    out.push(Simple::Tag(self.ident()?));
                }
                _ if out.is_empty() => return Err(format!("expected a selector at position {}", self.i)),
                _ => return Ok(out),
            }
        }
    }

    fn attr(&mut self) -> Result<Simple, String> {
        self.ws();
        let name = self.ident()?;
        self.ws();
        let mut op = 0;
        let (mut value, mut fold) = (String::new(), false);
        if self.peek() != Some(']') {
            let c = self.peek().ok_or("unclosed attribute selector")?;
            self.i += 1;
            op = c as u8;
            if c != '=' && (!"~|^$*".contains(c) || !self.eat('=')) {
                return Err("bad attribute operator".into());
            }
            self.ws();
            match self.peek() {
                Some(q @ ('"' | '\'')) => {
                    self.i += 1;
                    loop {
                        let c = self.peek().ok_or("unclosed string")?;
                        self.i += 1;
                        if c == q {
                            break;
                        }
                        if c == '\\' {
                            value.extend(self.peek());
                            self.i += 1;
                        } else {
                            value.push(c);
                        }
                    }
                }
                _ => value = self.ident()?,
            }
            self.ws();
            if self.peek().is_some_and(|c| c.eq_ignore_ascii_case(&'i')) {
                fold = true;
                self.i += 1;
                self.ws();
            }
        }
        if !self.eat(']') {
            return Err("unclosed attribute selector".into());
        }
        Ok(Simple::Attr { name, op, value, fold })
    }

    fn pseudo(&mut self) -> Result<Simple, String> {
        let name = self.ident()?.to_ascii_lowercase();
        let nth = |a, b, last, of_type| Simple::Nth { a, b, last, of_type };
        let of_type = name.ends_with("of-type");
        if self.eat('(') {
            let out = match name.as_str() {
                "is" | "where" | "matches" => Simple::Is(self.list(false)?),
                "not" => Simple::Not(self.list(false)?),
                "has" => Simple::Has(self.list(true)?),
                "nth-child" | "nth-last-child" | "nth-of-type" | "nth-last-of-type" => {
                    let start = self.i;
                    while self.peek().is_some_and(|c| c != ')') {
                        self.i += 1;
                    }
                    let arg: String = self.s[start..self.i].iter().filter(|c| !c.is_whitespace()).collect();
                    let (a, b) = an_plus_b(&arg.to_lowercase()).ok_or("bad nth expression")?;
                    nth(a, b, name.contains("last"), of_type)
                }
                _ => return Err(format!("unsupported pseudo-class :{name}()")),
            };
            self.ws();
            if !self.eat(')') {
                return Err("unclosed parenthesis".into());
            }
            return Ok(out);
        }
        Ok(match name.as_str() {
            "first-child" | "first-of-type" => nth(0, 1, false, of_type),
            "last-child" | "last-of-type" => nth(0, 1, true, of_type),
            "only-child" | "only-of-type" => {
                let c = |last| vec![(' ', vec![nth(0, 1, last, of_type)])];
                Simple::Not(vec![vec![(' ', vec![Simple::Not(vec![c(false)])])], vec![(' ', vec![Simple::Not(vec![c(true)])])]])
            }
            "root" => Simple::Root,
            "scope" => Simple::Scope,
            "empty" => Simple::Empty,
            "checked" => Simple::Checked,
            "disabled" => Simple::Disabled(true),
            "enabled" => Simple::Disabled(false),
            "link" | "any-link" => Simple::Attr { name: "href".into(), op: 0, value: String::new(), fold: false },
            "defined" => Simple::Any,
            // Valid, but there is no pointer, focus ring or history to match against.
            "hover" | "active" | "focus" | "focus-visible" | "focus-within" | "visited" | "target" | "invalid"
            | "valid" | "autofill" | "-webkit-autofill" | "modal" | "fullscreen" | "popover-open" => Simple::Never,
            _ => return Err(format!("unsupported pseudo-class :{name}")),
        })
    }
}

fn an_plus_b(s: &str) -> Option<(i32, i32)> {
    match s {
        "odd" => return Some((2, 1)),
        "even" => return Some((2, 0)),
        _ => {}
    }
    match s.split_once('n') {
        None => Some((0, s.parse().ok()?)),
        Some((a, b)) => {
            let a = match a {
                "" | "+" => 1,
                "-" => -1,
                a => a.parse().ok()?,
            };
            Some((a, if b.is_empty() { 0 } else { b.parse().ok()? }))
        }
    }
}

impl Selector {
    pub fn parse(s: &str) -> Result<Selector, String> {
        let chars: Vec<char> = s.chars().collect();
        let mut p = Parser { s: &chars, i: 0 };
        let list = p.list(false).map_err(|e| format!("'{s}' is not a valid selector: {e}"))?;
        if p.i != chars.len() {
            return Err(format!("'{s}' is not a valid selector"));
        }
        Ok(Selector(list))
    }

    pub fn matches(&self, d: &Dom, id: Id, scope: Id) -> bool {
        any(d, id, &self.0, scope)
    }

    /// The most telling requirement, for filing rules by.
    pub fn key(&self) -> Key {
        let [one] = self.0.as_slice() else { return Key::Any };
        let last = one.last().map_or(&[][..], |c| &c.1);
        let id = last.iter().find_map(|s| if let Simple::Id(v) = s { Some(Key::Id(v.clone())) } else { None });
        let class = || last.iter().find_map(|s| if let Simple::Class(v) = s { Some(Key::Class(v.clone())) } else { None });
        let tag = || last.iter().find_map(|s| if let Simple::Tag(v) = s { Some(Key::Tag(v.to_ascii_lowercase())) } else { None });
        id.or_else(class).or_else(tag).unwrap_or(Key::Any)
    }

    pub fn all(&self, d: &Dom, root: Id) -> Vec<Id> {
        d.descendants(root).into_iter().filter(|&n| self.matches(d, n, root)).collect()
    }

    pub fn first(&self, d: &Dom, root: Id) -> Option<Id> {
        d.descendants(root).into_iter().find(|&n| self.matches(d, n, root))
    }
}

fn any(d: &Dom, id: Id, list: &[Complex], scope: Id) -> bool {
    d.el(id).is_some() && list.iter().any(|c| complex(d, id, c, scope))
}

fn parent_el(d: &Dom, id: Id) -> Option<Id> {
    d.node(id).parent.filter(|&p| d.el(p).is_some())
}

fn prev_el(d: &Dom, id: Id) -> Option<Id> {
    let list = &d.node(d.node(id).parent?).children;
    let at = list.iter().position(|&c| c == id)?;
    list[..at].iter().rev().copied().find(|&c| d.el(c).is_some())
}

/// Match right to left, backtracking over ancestors and earlier siblings.
fn complex(d: &Dom, id: Id, c: &[(char, Vec<Simple>)], scope: Id) -> bool {
    let Some(((comb, last), rest)) = c.split_last() else { return true };
    if !last.iter().all(|s| simple(d, id, s, scope)) {
        return false;
    }
    if rest.is_empty() {
        return true;
    }
    let step = if matches!(comb, ' ' | '>') { parent_el } else { prev_el };
    let mut cur = step(d, id);
    while let Some(n) = cur {
        if complex(d, n, rest, scope) {
            return true;
        }
        if matches!(comb, '>' | '+') {
            return false;
        }
        cur = step(d, n);
    }
    false
}

fn has(d: &Dom, id: Id, c: &Complex) -> bool {
    let candidates = match c[0].0 {
        '+' | '~' => match d.node(id).parent {
            Some(p) => d.descendants(p),
            None => return false,
        },
        _ => d.descendants(id),
    };
    let mut anchored: Complex = vec![(' ', vec![Simple::Scope])];
    anchored.extend(c.iter().cloned());
    candidates.into_iter().any(|n| any(d, n, std::slice::from_ref(&anchored), id))
}

fn simple(d: &Dom, id: Id, s: &Simple, scope: Id) -> bool {
    match s {
        Simple::Any => true,
        Simple::Never => false,
        Simple::Tag(t) => d.tag(id).eq_ignore_ascii_case(t),
        Simple::Id(v) => d.attr(id, "id") == Some(v),
        Simple::Class(c) => d.attr(id, "class").is_some_and(|v| v.split_ascii_whitespace().any(|x| x == c)),
        Simple::Attr { name, op, value, fold } => {
            let Some(v) = d.attr(id, name).or_else(|| d.attr(id, &name.to_ascii_lowercase())) else { return false };
            let (v, w) = if *fold { (v.to_lowercase(), value.to_lowercase()) } else { (v.into(), value.clone()) };
            match op {
                0 => true,
                b'=' => v == w,
                b'~' => v.split_ascii_whitespace().any(|x| x == w),
                b'|' => v == w || v.strip_prefix(&w).is_some_and(|r| r.starts_with('-')),
                b'^' => !w.is_empty() && v.starts_with(&w),
                b'$' => !w.is_empty() && v.ends_with(&w),
                _ => !w.is_empty() && v.contains(&w),
            }
        }
        Simple::Is(l) => any(d, id, l, scope),
        Simple::Not(l) => !any(d, id, l, scope),
        Simple::Has(l) => l.iter().any(|c| has(d, id, c)),
        Simple::Root => d.node(id).parent == Some(DOC),
        Simple::Scope => id == scope || (scope == DOC && d.node(id).parent == Some(DOC)),
        Simple::Empty => !d.node(id).children.iter().any(|&c| matches!(d.node(c).data, Data::Element(_) | Data::Text(_))),
        Simple::Checked => match d.tag(id) {
            "input" | "option" => d.is_checked(id),
            _ => false,
        },
        Simple::Disabled(want) => {
            matches!(d.tag(id), "button" | "input" | "select" | "textarea" | "option" | "optgroup" | "fieldset")
                && d.attr(id, "disabled").is_some() == *want
        }
        Simple::Nth { a, b, last, of_type } => {
            let Some(p) = d.node(id).parent else { return false };
            let same = |&c: &Id| d.el(c).is_some() && (!of_type || d.tag(c) == d.tag(id));
            let sibs: Vec<Id> = d.node(p).children.iter().copied().filter(same).collect();
            let Some(at) = sibs.iter().position(|&c| c == id) else { return false };
            let n = if *last { sibs.len() - at } else { at + 1 } as i32;
            if *a == 0 { n == *b } else { (n - b) % a == 0 && (n - b) / a >= 0 }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches() {
        let d = Dom::parse(
            r#"<div id=a class="x y"><p>1</p><p data-k="Foo-bar">2</p><span></span></div>
               <ul><li>1<li class=m>2<li>3<li>4</ul><input disabled><input type=text checked>"#,
        );
        let n = |s: &str| Selector::parse(s).unwrap().all(&d, DOC).len();
        for (sel, want) in [
            ("#a.x.y", 1),
            ("div > p", 2),
            ("div p, li", 6),
            ("p + p", 1),
            ("li.m ~ li", 2),
            ("li:nth-child(2n+1)", 2),
            ("li:nth-last-child(1)", 1),
            ("li:not(.m):not(:first-child)", 2),
            ("[data-k^='Foo']", 1),
            ("[data-k|=foo i]", 1),
            ("div:has(> span)", 1),
            ("li:has(+ .m)", 1),
            ("ul:has(> span)", 0),
            (":root", 1),
            ("span:empty", 1),
            ("span:only-of-type", 1),
            ("p:only-of-type", 0),
            ("input:disabled", 1),
            ("input:enabled:checked", 1),
            ("LI", 4),
            (r"#\61", 1),
        ] {
            assert_eq!(n(sel), want, "{sel}");
        }
        for bad in ["", "div >", "a[", "p:nope", "a,,b", "a!"] {
            assert!(Selector::parse(bad).is_err(), "{bad}");
        }
    }
}
