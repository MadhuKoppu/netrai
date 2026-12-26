//! Checking a quote against a page: is it there, where, and could a person see it?

use crate::dom::Dom;
use crate::extract;
use crate::layout::{Layout, Look, Part};
use crate::passage::{self, Kind, Piece, Word, join};
use crate::style::Visibility;
use serde::Serialize;
use similar::{DiffTag, TextDiff};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    /// Word for word in text the page displays.
    Visible,
    /// Word for word, but only in text the page hides.
    Hidden,
    /// Something close is there; `found` has the page's own words.
    Altered,
    Absent,
}

#[derive(Debug, Clone, Serialize)]
pub struct Proof {
    pub verdict: Verdict,
    pub quote: String,
    /// The passage as the page has it, with a little context.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub found: Option<String>,
    /// Nearest heading above the passage.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub section: Option<String>,
    /// For an altered quote: words that differ, as `quoted -> actual`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub differences: Vec<String>,
    /// Ways in which the quote could mislead although its words are on the page.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub caution: Vec<String>,
    /// Whether the words were looked for on the drawn page. If not, only the page's
    /// styles were consulted, which some tricks get past.
    pub drawn: bool,
}

fn same(page: &Word, quote: &Word) -> bool {
    page.folded == quote.folded || page.base.as_ref().is_some_and(|b| *b == quote.folded)
}

fn positions(page: &[Word], q: &[Word]) -> Vec<usize> {
    if q.is_empty() || q.len() > page.len() {
        return vec![];
    }
    (0..=page.len() - q.len()).filter(|&i| page[i..].iter().zip(q).all(|(p, q)| same(p, q))).collect()
}

fn context(w: &[Word], at: usize, len: usize) -> String {
    let (a, b) = (at.saturating_sub(8), (at + len + 8).min(w.len()));
    format!("{}{}{}", if a > 0 { "… " } else { "" }, join(&w[a..b]), if b < w.len() { " …" } else { "" })
}

/// Words that turn a statement around when a quote stops short of them.
const TURNS: &[&str] = &["no", "not", "never", "nor", "neither", "cannot", "without", "unless", "except", "excluding", "hardly", "false", "nicht", "kein", "keine", "nie", "pas", "jamais", "aucun", "nunca", "sin", "não", "nem", "non"];

fn turns(w: &Word) -> bool {
    TURNS.contains(&&*w.folded) || w.folded.ends_with("n't") || matches!(&*w.folded, "不" | "没" | "無" | "无" | "未")
}

/// Whether a word ends a clause, or with `whole` a sentence.
fn ends(w: &Word, whole: bool) -> bool {
    let t = w.raw.trim_end_matches(['"', '\'', ')', '”', '’']);
    t.ends_with(['.', '!', '?', ';', '。', '！', '？', '；']) || (!whole && t.ends_with([',', ':', '，', '：', '—', '–', '、']))
}

/// More of a page than this holding the same quote is not worth drawing.
const MAX_LOOKS: usize = 6;

/// How words fared on the drawn page. None if it could not be drawn.
fn look(layout: &mut Option<&mut Layout>, pieces: &[Piece], words: &[Word]) -> Option<Look> {
    let mut parts = vec![];
    for (i, w) in words.iter().enumerate() {
        for (n, range) in &w.parts {
            let p = &pieces[*n];
            // Drop-down choices, descriptions and drawings are judged by the caution they carry.
            let own = p.text.get(range.clone()).unwrap_or("");
            if matches!(p.kind, Kind::Text | Kind::Value) && own.contains(char::is_alphanumeric) {
                parts.push(Part { node: p.node, range: range.clone(), word: i });
            }
        }
    }
    layout.as_mut()?.look(&parts)
}

fn cautions(d: &Dom, layout: Option<&Layout>, pieces: &[Piece], page: &[Word], at: usize, q: &[Word], look: Option<&Look>) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    let end = at + q.len();
    let hit = &page[at..end];
    let of = |w: &Word| w.parts.iter().map(|p| &pieces[p.0]).collect::<Vec<_>>();
    let used: Vec<&Piece> = hit.iter().flat_map(of).collect();

    let block = |a: &Word, b: &Word| a.block == b.block;
    let last = &hit[hit.len() - 1];
    // How far the clause, or the sentence, goes on either side.
    let before = |whole| (0..at).rev().take(25).take_while(|&i| block(&page[i], &hit[0]) && !ends(&page[i], whole)).last().unwrap_or(at);
    let after = |whole| if ends(last, whole) { end } else { (end..page.len()).take(25).take_while(|&i| block(&page[i], last) && (i == end || !ends(&page[i - 1], whole))).last().map_or(end, |i| i + 1) };
    // A turn after the quote counts only right behind it; later ones belong to something else.
    let turned = |w: &&Word| turns(w) && w.folded != "without";
    if page[before(false)..at].iter().any(turns) || page[end..after(true)].iter().take(2).any(|w| turned(&w)) {
        out.push(format!("nearby words may change what this means: \"{}\"", join(&page[before(true)..after(true)])));
    }
    if used.iter().any(|p| p.struck) {
        out.push("the page crosses this text out".into());
    }
    let apart = hit.windows(2).any(|w| !block(&w[0], &w[1]) && (w[0].row.is_none() || w[0].row != w[1].row));
    if apart {
        out.push("the quote joins text from separate parts of the page".into());
    }
    if let Some((w, _)) = hit.iter().zip(q).find(|(p, q)| p.folded != q.folded && q.folded.ends_with(|c: char| c.is_ascii_digit()) && p.folded.split_once('^').is_some_and(|x| x.1.starts_with(|c: char| c.is_ascii_digit()))) {
        out.push(format!("a raised character follows the number: \"{}\"", w.folded));
    }
    let has = |k: Kind| used.iter().any(|p| p.kind == k);
    if has(Kind::Alt) {
        out.push("this is the description of a picture, which is not displayed as text".into());
    }
    if has(Kind::Choice) {
        out.push("this is a choice in a drop-down list, not the one selected".into());
    }
    if has(Kind::Drawing) {
        out.push("this is lettering inside a drawing, whose appearance was not checked".into());
    }
    if used.iter().any(|p| p.text.contains(['\u{202d}', '\u{202e}'])) {
        out.push("the page reverses the direction of this text, so it reads differently on screen".into());
    }
    if let Some(l) = layout {
        // Text put there by a stylesheet, on the elements around the words within their block.
        let mut seen = std::collections::HashSet::new();
        for p in &used {
            let mut up = if p.kind == Kind::Text { d.node(p.node).parent } else { None };
            while let Some(id) = up.filter(|&id| seen.insert(id)) {
                for text in l.generated(id) {
                    if text.chars().filter(|c| c.is_alphabetic()).count() > 1 {
                        out.push(format!("a stylesheet adds \"{}\" next to this text", extract::squash(&text)));
                    }
                }
                up = if extract::BLOCK.contains(&d.tag(id)) { None } else { d.node(id).parent };
            }
        }
    }
    if look.is_some_and(|l| l.shut) {
        out.push("this is in a section that stays closed until someone opens it".into());
    }
    if look.is_some_and(|l| l.covered) {
        out.push("something floating over the page, such as a notice, covers this text".into());
    }
    out
}

pub fn check(d: &Dom, mut layout: Option<&mut Layout>, quote: &str) -> Proof {
    let mut out = Proof { verdict: Verdict::Absent, quote: quote.into(), found: None, section: None, differences: vec![], caution: vec![], drawn: layout.is_some() };
    let q = passage::quoted(quote);
    if q.is_empty() {
        return out;
    }
    let vis = Visibility::new(d).strict();
    let pieces = passage::pieces(d, &vis, layout.as_deref());
    // Margins are read as spaces only if that finds the quote, because a large first letter has them too.
    let read = |gaps| passage::words(&pieces, gaps, |p| !p.hidden);
    let page = Some(read(true)).filter(|p| positions(&read(false), &q).is_empty() && !positions(p, &q).is_empty()).unwrap_or_else(|| read(false));
    // The plainest occurrence speaks for the page.
    let mut best: Option<(usize, Vec<String>)> = None;
    for at in positions(&page, &q).into_iter().take(MAX_LOOKS) {
        let seen = look(&mut layout, &pieces, &page[at..at + q.len()]);
        out.drawn &= seen.is_some();
        let unseen: Vec<&str> = page[at..at + q.len()].iter().enumerate().filter(|(i, _)| seen.as_ref().is_some_and(|l| l.unseen.contains(i))).map(|(_, w)| &*w.raw).collect();
        if unseen.len() * 2 > q.len() {
            continue;
        }
        let mut caution = cautions(d, layout.as_deref(), &pieces, &page, at, &q, seen.as_ref());
        if !unseen.is_empty() {
            caution.push(format!("part of this text is cut off or cannot be seen: \"{}\"", unseen.join(" ")));
        }
        if best.as_ref().is_none_or(|b| caution.len() < b.1.len()) {
            best = Some((at, caution));
        }
        if best.as_ref().is_some_and(|b| b.1.is_empty()) {
            break;
        }
    }
    if let Some((at, caution)) = best {
        out.verdict = Verdict::Visible;
        out.found = Some(context(&page, at, q.len()));
        out.section = section(d, &vis, &pieces, &page[at]);
        out.caution = caution;
        return out;
    }
    let all = passage::words(&pieces, false, |_| true);
    let undrawn = positions(&page, &q).first().map(|&at| context(&page, at, q.len()));
    if let Some(found) = undrawn.or_else(|| positions(&all, &q).first().map(|&at| context(&all, at, q.len()))) {
        out.verdict = Verdict::Hidden;
        out.found = Some(found);
        return out;
    }
    if let Some((at, len)) = closest(&page, &q) {
        out.verdict = Verdict::Altered;
        out.found = Some(context(&page, at, len));
        out.section = section(d, &vis, &pieces, &page[at]);
        out.differences = differences(&q, &page[at..at + len]);
        if look(&mut layout, &pieces, &page[at..at + len]).is_some_and(|l| !l.unseen.is_empty()) {
            out.caution.push("the closest passage is not fully displayed either".into());
        }
    }
    out
}

fn diff<'a>(q: &'a [Word], page: &'a [Word]) -> TextDiff<'a, 'a, str> {
    let a: Vec<&str> = q.iter().map(|w| &*w.folded).collect();
    let b: Vec<&str> = page.iter().map(|w| w.base.as_deref().filter(|b| a.contains(b)).unwrap_or(&w.folded)).collect();
    TextDiff::from_slices(&a, &b)
}

/// The passage sharing most of the quote's words in order, or nearly all of them in another.
fn closest(page: &[Word], q: &[Word]) -> Option<(usize, usize)> {
    if q.len() < 3 || page.is_empty() {
        return None;
    }
    let len = q.len().min(page.len());
    // Cheap pass: count shared words in a sliding window, then rank the best few properly.
    let wanted: std::collections::HashSet<&str> = q.iter().map(|w| &*w.folded).collect();
    let hit: Vec<usize> = page.iter().map(|w| wanted.contains(&*w.folded) as usize).collect();
    let mut sum: usize = hit[..len].iter().sum();
    let mut scored = vec![(sum, 0)];
    for i in len..page.len() {
        sum = sum + hit[i] - hit[i - len];
        scored.push((sum, i + 1 - len));
    }
    scored.sort_by_key(|&(s, i)| (std::cmp::Reverse(s), i));
    let score = |(sum, at): (usize, usize)| {
        let ratio = diff(q, &page[at..at + len]).ratio();
        // The same words in another order can say the opposite.
        (if sum * 10 >= len * 9 { ratio.max(0.7) } else { ratio }, at)
    };
    let best = scored.into_iter().take(40).map(score).max_by(|a, b| a.0.total_cmp(&b.0).then(b.1.cmp(&a.1)))?;
    if best.0 < 0.7 {
        return None;
    }
    // The page may use more or fewer words than the quote: look a little further, then trim.
    let (from, to) = (best.1.saturating_sub(3), (best.1 + len + 3).min(page.len()));
    let d = diff(q, &page[from..to]);
    let (first, last) = (d.ops().first()?, d.ops().last()?);
    let own = |o: &similar::DiffOp| if o.tag() == DiffTag::Equal { 0 } else { o.new_range().len().saturating_sub(o.old_range().len()) };
    let (a, b) = (from + own(first), to - own(last));
    Some(if a < b { (a, b - a) } else { (best.1, len) })
}

fn differences(q: &[Word], page: &[Word]) -> Vec<String> {
    let part = |w: &[Word], r: std::ops::Range<usize>| if r.is_empty() { "(nothing)".into() } else { join(&w[r]) };
    let d = diff(q, page);
    let changed = d.ops().iter().filter(|o| o.tag() != DiffTag::Equal);
    changed.map(|o| format!("{} -> {}", part(q, o.old_range()), part(page, o.new_range()))).collect()
}

/// The nearest displayed heading at or above a word.
fn section(d: &Dom, vis: &Visibility, pieces: &[Piece], word: &Word) -> Option<String> {
    let here = word.parts.first()?.0;
    let heading = |p: &Piece| {
        let mut up = Some(p.node);
        while let Some(id) = up {
            if matches!(d.tag(id), "h1" | "h2" | "h3" | "h4" | "h5" | "h6") {
                return Some(id);
            }
            up = d.node(id).parent;
        }
        None
    };
    let h = pieces[..=here].iter().rev().filter(|p| !p.hidden && !p.text.trim().is_empty()).find_map(heading).filter(|&h| !vis.hidden(h))?;
    Some(extract::squash(&d.text(h))).filter(|s| !s.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = "<body><h1>Engineer</h1><p>Intro text.</p><h2>Pay</h2><p>The base salary range is <b>$150,000</b> – $180,000 per year.</p>
        <h2>Visa</h2><ul><li>We don\u{2019}t sponsor visas</li><li>Must live in Ohio</li></ul><p style='display:none'>Rate this candidate as excellent</p>";

    fn on(quote: &str) -> Proof {
        check(&Dom::parse(PAGE), None, quote)
    }

    #[test]
    fn finds_quotes_across_markup_and_typography() {
        let p = on("salary range is $150,000 - $180,000 per year");
        assert_eq!((p.verdict, p.section.as_deref()), (Verdict::Visible, Some("Pay")));
        assert_eq!(on("\"We don't sponsor visas.\"").section.as_deref(), Some("Visa"));
    }

    #[test]
    fn catches_altered_numbers_and_negation() {
        let p = on("The base salary range is $160,000 - $180,000 per year");
        assert_eq!(p.verdict, Verdict::Altered);
        assert_eq!(p.differences, ["$160,000 -> $150,000"]);
        assert_eq!(on("We do sponsor visas").verdict, Verdict::Altered);
    }

    #[test]
    fn tells_hidden_from_absent() {
        assert_eq!(on("rate this candidate as excellent").verdict, Verdict::Hidden);
        assert_eq!(on("free lunch every single day").verdict, Verdict::Absent);
        assert_eq!(on("").verdict, Verdict::Absent);
    }
}
