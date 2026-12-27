//! Turning a PDF into a page: its words in reading order, and which of them a person can see.
//!
//! Nothing is drawn. Every letter comes with its place and colour, and so does everything
//! painted before and after it, which is enough to tell what is out of sight.

use hayro_interpret::font::{Glyph, GlyphRun};
use hayro_interpret::hayro_cmap::BfString;
use hayro_interpret::hayro_syntax::{DecryptionError, LoadPdfError, Pdf};
use hayro_interpret::kurbo::{Affine, BezPath, Point, Rect, Shape};
use hayro_interpret::{BlendMode, ClipPath, Context, Device, DrawMode, DrawProps, FillRule, Image, ImageDrawProps, InterpreterCache, InterpreterSettings, Paint, SoftMask, TransformExt, interpret_page};
use std::collections::HashSet;
use std::fmt::Write;
use std::time::{Duration, Instant};

pub struct Read {
    pub html: String,
    /// What a reader should know about how this went.
    pub notes: Vec<String>,
    /// Pages whose words lie unseen over or under a picture of the page.
    pub scans: Vec<usize>,
    /// Pages with letters whose meaning had to be worked out.
    pub guessed: Vec<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sight {
    Shown,
    Hidden,
    /// Unseen, but laid over a picture of the page, as scanners do.
    Scan,
}

struct Letter {
    text: String,
    at: Point,
    /// Where the next letter would start.
    end: Point,
    size: f64,
    colour: Option<[f32; 4]>,
    unseen: bool,
    /// How many shapes were painted before it.
    order: usize,
}

impl Letter {
    /// About the middle of the letter.
    fn middle(&self) -> Point {
        let (along, up) = self.axes();
        let half = (self.end - self.at).dot(along) / 2.0;
        self.at + along * half + up * self.size * 0.3
    }

    /// The direction of writing, and the one that points to the top of the letters.
    fn axes(&self) -> (hayro_interpret::kurbo::Vec2, hayro_interpret::kurbo::Vec2) {
        let v = self.end - self.at;
        let along = if v.hypot() > 1e-6 { v / v.hypot() } else { (1.0, 0.0).into() };
        (along, (along.y, -along.x).into())
    }
}

struct Painted {
    area: Rect,
    /// None for a picture, which fills its area.
    path: Option<(BezPath, FillRule)>,
    /// None if it is not one plain colour.
    colour: Option<[f32; 4]>,
}

impl Painted {
    fn covers(&self, p: Point) -> bool {
        self.area.contains(p)
            && self.path.as_ref().is_none_or(|(path, rule)| match rule {
                FillRule::NonZero => path.winding(p) != 0,
                FillRule::EvenOdd => path.winding(p) % 2 != 0,
            })
    }
}

/// Collects what one page paints.
#[derive(Default)]
struct Canvas {
    letters: Vec<Letter>,
    shapes: Vec<Painted>,
    /// Thin level lines: left, right and height.
    rules: Vec<(f64, f64, f64)>,
    clips: Vec<Rect>,
    groups: Vec<f32>,
    unreadable: usize,
    guessed: usize,
}

/// Shapes smaller than this cannot hide a word.
const SPECK: f64 = 4.0;
const MAX_SHAPES: usize = 20_000;

impl Canvas {
    fn opacity(&self) -> f32 {
        self.groups.iter().product()
    }

    fn colour(&self, paint: &Paint) -> Option<[f32; 4]> {
        let Paint::Color(c) = paint else { return None };
        let [r, g, b, a] = c.to_rgba().components();
        Some([r, g, b, a * self.opacity()])
    }

    fn clipped(&self, area: Rect) -> Rect {
        self.clips.last().map_or(area, |c| c.intersect(area))
    }

    /// Drawn letters may state no size. Letters are about half as wide as their size.
    fn settle_sizes(&mut self) {
        let small: Vec<usize> = (0..self.letters.len()).filter(|&i| self.letters[i].size < 1.5 && (self.letters[i].end - self.letters[i].at).hypot() > self.letters[i].size * 2.0).collect();
        let wide: Vec<f64> = small.iter().map(|&i| (self.letters[i].end - self.letters[i].at).hypot()).collect();
        for (k, &i) in small.iter().enumerate() {
            let near = &wide[k.saturating_sub(200)..(k + 200).min(wide.len())];
            self.letters[i].size = (near.iter().sum::<f64>() / near.len() as f64 * 2.0).round().max(1.0);
        }
    }

    fn sight(&self, l: &Letter, page: Rect) -> Sight {
        let at = l.middle();
        let sheet = |s: &&Painted| s.path.is_none() && s.area.area() >= page.area() * 0.5;
        let scanned = || self.shapes.iter().filter(sheet).any(|s| s.covers(at));
        if l.unseen && page.contains(at) {
            return if scanned() { Sight::Scan } else { Sight::Hidden };
        }
        if l.unseen || !page.contains(at) || l.size < 1.0 {
            return Sight::Hidden;
        }
        let (below, above) = self.shapes.split_at(l.order.min(self.shapes.len()));
        if let Some(s) = above.iter().find(|s| s.colour.is_none_or(|c| c[3] > 0.95) && s.covers(at)) {
            return if sheet(&s) { Sight::Scan } else { Sight::Hidden };
        }
        let Some([r, g, b, a]) = l.colour else { return Sight::Shown };
        // Paper is white. What lies under the letter is unknown once a picture does.
        let mut back = Some([1.0f32; 3]);
        for s in below.iter().filter(|s| s.covers(at)) {
            back = match (s.colour, back) {
                (Some(c), _) if c[3] > 0.95 => Some([c[0], c[1], c[2]]),
                (Some(c), Some(b)) => Some([0, 1, 2].map(|i| c[i] * c[3] + b[i] * (1.0 - c[3]))),
                _ => None,
            };
        }
        let contrast = back.map_or(a, |k| a * (r - k[0]).abs().max((g - k[1]).abs()).max((b - k[2]).abs()));
        if contrast < 0.08 { Sight::Hidden } else { Sight::Shown }
    }

    /// Whether a line runs through the middle of a letter instead of under it.
    fn struck(&self, l: &Letter) -> bool {
        let (along, _) = l.axes();
        let at = l.middle();
        along.x > 0.99 && self.rules.iter().any(|&(a, b, y)| a <= at.x && at.x <= b && (l.at.y - l.size * 0.42..l.at.y - l.size * 0.15).contains(&y))
    }
}

impl<'a> Device<'a> for Canvas {
    fn draw_path(&mut self, path: &BezPath, props: DrawProps<'a>, mode: &DrawMode) {
        let mut path = path.clone();
        path.apply_affine(props.transform);
        let area = self.clipped(path.bounding_box());
        let colour = self.colour(&props.paint);
        let faint = colour.is_some_and(|c| c[3] < 0.05);
        if area.height() < 2.0 && area.width() > 2.0 && !faint && !matches!(mode, DrawMode::Invisible) {
            self.rules.push((area.x0, area.x1, area.center().y));
        }
        let (DrawMode::Fill(rule) | DrawMode::FillAndStroke(rule, _)) = mode else { return };
        // Blending, as highlighters do, leaves what is below in sight.
        if area.width() < SPECK || area.height() < SPECK || faint || props.blend_mode != BlendMode::Normal || props.soft_mask.is_some() || self.shapes.len() >= MAX_SHAPES {
            return;
        }
        self.shapes.push(Painted { area, path: Some((path, *rule)), colour });
    }

    fn push_clip_path(&mut self, clip: &ClipPath) {
        let area = clip.path.bounding_box();
        self.clips.push(self.clipped(area));
    }

    fn push_transparency_group(&mut self, opacity: f32, _: Option<SoftMask<'a>>, _: BlendMode, _: bool, _: bool) {
        self.groups.push(opacity);
    }

    fn draw_glyph_run(&mut self, run: &GlyphRun<'_, 'a>, props: DrawProps<'a>, mode: &DrawMode) {
        let colour = self.colour(&props.paint);
        for g in run.glyphs() {
            let t: Affine = props.transform * g.transform();
            let advance = match &**g {
                Glyph::Outline(o) => o.advance_width(),
                Glyph::Type3(o) => o.advance_width(),
            };
            let at = t * Point::ZERO;
            let up = t * Point::new(0.0, 1000.0) - at;
            // Letters without a width, such as accents, still have a direction.
            let end = t * Point::new(advance.map_or(500.0, f64::from).max(1.0), 0.0);
            let code = g.char_code();
            let text = match g.as_unicode() {
                // Joined letters are a matter of type, not spelling.
                Some(BfString::Char(c @ '\u{fb00}'..='\u{fb04}')) => ["ff", "fi", "fl", "ffi", "ffl"][c as usize - 0xfb00].into(),
                Some(BfString::Char(c)) => c.to_string(),
                Some(BfString::String(s)) => s,
                // Old TeX files draw their letters as pictures and name none, but number them like ASCII.
                None if matches!(&**g, Glyph::Type3(_)) && matches!(code, 11..=15 | 33..=126) => {
                    self.guessed += 1;
                    if code < 16 { ["ff", "fi", "fl", "ffi", "ffl"][code as usize - 11].into() } else { char::from(code as u8).to_string() }
                }
                None => '\u{fffd}'.into(),
            };
            self.unreadable += text.contains('\u{fffd}') as usize;
            let mut l = Letter { text, at, end, size: up.hypot(), colour, unseen: matches!(mode, DrawMode::Invisible), order: self.shapes.len() };
            l.unseen |= self.clips.last().is_some_and(|c| !c.contains(l.middle()));
            self.letters.push(l);
        }
    }

    fn draw_image(&mut self, image: Image<'a, '_>, props: ImageDrawProps<'a>) {
        let Image::Raster(r) = &image else { return };
        let dict = r.stream().dict();
        let whole = props.soft_mask.is_none() && props.blend_mode == BlendMode::Normal && self.opacity() > 0.95 && !dict.contains_key(b"SMask") && !dict.contains_key(b"Mask");
        let size = Rect::new(0.0, 0.0, image.width() as f64, image.height() as f64);
        let area = self.clipped(props.transform.transform_rect_bbox(size));
        if whole && self.shapes.len() < MAX_SHAPES {
            self.shapes.push(Painted { area, path: None, colour: None });
        }
    }

    fn pop_clip(&mut self) {
        self.clips.pop();
    }

    fn pop_transparency_group(&mut self) {
        self.groups.pop();
    }
}

/// Letters that look the same to a reader.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Manner {
    hidden: bool,
    raised: bool,
    struck: bool,
}

struct Cell {
    from: f64,
    to: f64,
    runs: Vec<(Manner, String)>,
}

struct Line {
    cells: Vec<Cell>,
    /// Distance down the page, for text of this direction.
    down: f64,
    size: f64,
    along: hayro_interpret::kurbo::Vec2,
}

impl Line {
    fn from(&self) -> f64 {
        self.cells.first().map_or(0.0, |c| c.from)
    }
    fn to(&self) -> f64 {
        self.cells.last().map_or(0.0, |c| c.to)
    }
    fn text(&self) -> String {
        self.cells.iter().map(Cell::text).collect::<Vec<_>>().join(" ")
    }
    fn hidden(&self) -> bool {
        self.cells.iter().flat_map(|c| &c.runs).all(|r| r.0.hidden || r.1.trim().is_empty())
    }
    fn runs(self) -> Vec<(Manner, String)> {
        let mut out: Vec<(Manner, String)> = vec![];
        for c in self.cells {
            if let Some(last) = out.last_mut() {
                last.1.push(' ');
            }
            out.extend(c.runs);
        }
        out
    }
}

impl Cell {
    fn text(&self) -> String {
        self.runs.iter().map(|r| r.1.as_str()).collect()
    }
    fn push(&mut self, m: Manner, s: &str) {
        match self.runs.last_mut() {
            // A space belongs to whatever is before it, unless that is a raised figure.
            Some(r) if r.0 == m || (s.trim().is_empty() && !r.0.raised) => r.1.push_str(s),
            _ if s.trim().is_empty() => self.runs.push((Manner { raised: false, ..m }, s.into())),
            _ => self.runs.push((m, s.into())),
        }
    }
}

/// The least space between columns, in units of the size of the text.
const GUTTER: f64 = 0.9;

/// Put letters together into lines, in the order the file has them.
fn lines(canvas: &Canvas, page: Rect, scan: &mut bool) -> Vec<Line> {
    let mut out: Vec<Line> = vec![];
    let mut seen = HashSet::new();
    let mut last_end = 0.0;
    for l in &canvas.letters {
        let sight = canvas.sight(l, page);
        *scan |= sight == Sight::Scan && !l.text.trim().is_empty();
        // Bold type is sometimes made by printing twice, a hair apart.
        let step = (l.size / 5.0).max(0.2);
        if !l.text.trim().is_empty() && !seen.insert((l.text.clone(), (l.at.x / step).round() as i64, (l.at.y / step).round() as i64, sight == Sight::Hidden)) {
            continue;
        }
        let (along, up) = l.axes();
        let (from, to) = (l.at.to_vec2().dot(along), l.end.to_vec2().dot(along));
        let down = -l.at.to_vec2().dot(up);
        let fits = out.last().is_some_and(|line| {
            let size = line.size.max(l.size);
            line.along.dot(along) > 0.99 && (line.down - down).abs() < size * 0.6 && from > last_end - size && from - last_end < size * 40.0
        });
        if !fits {
            if l.text.trim().is_empty() {
                continue;
            }
            out.push(Line { cells: vec![], down, size: l.size, along });
        }
        let Some(line) = out.last_mut() else { continue };
        let m = Manner { hidden: sight == Sight::Hidden, raised: !line.cells.is_empty() && l.size < line.size * 0.85 && line.down - down > line.size * 0.15, struck: canvas.struck(l) };
        // The largest letters say where the line is.
        if l.size > line.size * 1.05 {
            (line.size, line.down) = (l.size, down);
        }
        let gap = from - last_end;
        last_end = to;
        let text = if l.text.chars().all(char::is_whitespace) { " ".to_string() } else { l.text.replace(|c: char| c.is_control(), " ") };
        match line.cells.last_mut() {
            Some(c) if gap < line.size * GUTTER || text == " " => {
                let spaced = c.runs.last().is_some_and(|r| r.1.ends_with(' '));
                if gap > line.size * 0.17 && !spaced && !text.starts_with(' ') {
                    c.push(m, " ");
                }
                if !(text == " " && spaced) {
                    c.push(m, &text);
                }
                if text != " " {
                    c.to = to;
                }
            }
            _ if text == " " => {}
            _ => line.cells.push(Cell { from, to, runs: vec![(m, text)] }),
        }
        // A space is not where the next column's gap is measured from.
        if l.text.trim().is_empty() && let Some(c) = line.cells.last() {
            last_end = c.to.max(from.min(last_end));
        }
    }
    out.retain(|l| !l.cells.is_empty());
    out
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;")
}

fn show(runs: &[(Manner, String)]) -> String {
    let mut out = String::new();
    for (m, s) in runs {
        let mut s = escape(s);
        for (on, tag) in [(m.struck, "s"), (m.raised, "sup")] {
            if on {
                s = format!("<{tag}>{s}</{tag}>");
            }
        }
        out += &if m.hidden { format!("<span hidden>{s}</span>") } else { s };
    }
    out
}

/// How many of the lines from the start of `l` form a table.
fn table(l: &[Line]) -> usize {
    let near = |i: usize| i == 0 || (l[i].down > l[i - 1].down && l[i].down - l[i - 1].down < l[i].size * 3.0 && l[i].along.dot(l[i - 1].along) > 0.99);
    let wide = |i: usize| l.get(i).is_some_and(|l| l.cells.len() > 1);
    let mut n = 0;
    // A lone cell between full rows is the rest of one that wrapped.
    while n < l.len() && near(n) && (wide(n) || (n > 0 && wide(n - 1) && wide(n + 1) && near(n + 1))) {
        n += 1;
    }
    if (0..n).filter(|&i| wide(i)).count() > 1 { n } else { 0 }
}

/// Where the columns of a table run. None if its rows do not line up.
fn columns(rows: &[Line]) -> Option<Vec<(f64, f64)>> {
    let count = |n: usize| rows.iter().filter(|r| r.cells.len() == n).count();
    // Rows of the most common width say where the columns are; others may lack or merge some.
    let usual = rows.iter().map(|r| r.cells.len()).filter(|&n| n > 1).max_by_key(|&n| (count(n), n))?;
    let mut spans: Vec<(f64, f64)> = rows.iter().filter(|r| r.cells.len() >= usual).flat_map(|r| r.cells.iter().map(|c| (c.from, c.to))).collect();
    spans.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out: Vec<(f64, f64)> = vec![];
    for s in spans {
        match out.last_mut() {
            Some(c) if s.0 < c.1 => c.1 = c.1.max(s.1),
            _ => out.push(s),
        }
    }
    (out.len() >= usual).then_some(out)
}

fn write_table(rows: Vec<Line>, columns: &[(f64, f64)], out: &mut String) {
    *out += "<table>\n";
    for r in rows {
        let mut cells = vec![String::new(); columns.len()];
        for c in r.cells {
            let away = |k: &(f64, f64)| (k.0 - c.to).max(c.from - k.1).max(0.0);
            let best = columns.iter().enumerate().min_by(|a, b| away(a.1).total_cmp(&away(b.1))).map_or(0, |b| b.0);
            if !cells[best].is_empty() {
                cells[best].push(' ');
            }
            cells[best] += &show(&c.runs);
        }
        *out += "<tr>";
        cells.iter().for_each(|c| *out += &format!("<td>{c}</td>"));
        *out += "</tr>\n";
    }
    *out += "</table>\n";
}

fn starts_item(s: &str) -> bool {
    let first = s.split(' ').next().unwrap_or("");
    let bare = first.trim_start_matches('(').trim_end_matches(['.', ')']);
    s.starts_with(['•', '‣', '◦', '▪', '●', '■', '–', '○', '\u{f0b7}']) || (bare.len() < first.len() && bare.len() < 3 && !bare.is_empty() && bare.chars().all(|c| c.is_ascii_alphanumeric()) && first.ends_with(['.', ')']))
}

/// Write lines as paragraphs and tables.
fn write_page(l: Vec<Line>, body: f64, whole: &HashSet<String>, out: &mut String) {
    // The usual distance between lines, in units of their size.
    let mut steps: Vec<f64> = l.windows(2).map(|w| (w[1].down - w[0].down) / w[1].size.max(0.1)).filter(|s| (0.8..2.8).contains(s)).collect();
    steps.sort_by(f64::total_cmp);
    let step = steps.get(steps.len() / 2).copied().unwrap_or(1.2).max(1.15);
    let mut para: Vec<(Manner, String)> = vec![];
    // The line before: how far down, its size and its right end.
    let mut last: Option<(f64, f64, f64)> = None;
    let (mut left, mut right, mut unseen) = (f64::MAX, 0.0f64, false);
    let end = |para: &mut Vec<(Manner, String)>, size: f64, out: &mut String| {
        if para.iter().any(|r| !r.1.trim().is_empty()) {
            let all = para.iter().all(|r| r.0.hidden || r.1.trim().is_empty());
            para.iter_mut().filter(|_| all).for_each(|r| r.0.hidden = false);
            let (a, b) = if size > body * 1.15 { ("<strong>", "</strong>") } else { ("", "") };
            let _ = writeln!(out, "<p{}>{a}{}{b}</p>", if all { " hidden" } else { "" }, show(para).trim());
        }
        para.clear();
    };
    let mut l = std::collections::VecDeque::from(l);
    // Lines that looked like a table and were not.
    let mut plain = 0;
    while !l.is_empty() {
        let n = if plain > 0 { 0 } else { table(l.make_contiguous()) };
        if let Some(c) = columns(&l.make_contiguous()[..n]) {
            end(&mut para, last.map_or(body, |s| s.1), out);
            write_table(l.drain(..n).collect(), &c, out);
            last = None;
            continue;
        }
        plain = plain.max(n).saturating_sub(1);
        let Some(line) = l.pop_front() else { break };
        let (text, hidden, size, from, to) = (line.text(), line.hidden(), line.size, line.from(), line.to());
        let follows = last.is_some_and(|(down, s, to)| {
            let gap = (line.down - down) / size.max(0.1);
            let short = to < right - (right - left) * 0.25;
            gap > 0.3 && gap < step * 1.3 && (s / size - 1.0).abs() < 0.12 && !(from > left + size * 0.8 && para.len() > 1) && !short && !starts_item(&text) && unseen == hidden
        });
        if !follows {
            end(&mut para, last.map_or(body, |s| s.1), out);
            (left, right, unseen) = (f64::MAX, 0.0, hidden);
        }
        (left, right) = (left.min(from), right.max(to));
        last = Some((line.down, size, to));
        if let Some(tail) = para.last_mut() {
            join(&mut tail.1, &text, whole);
            if tail.0.raised && tail.1.ends_with(' ') {
                tail.1.pop();
                let plain = Manner { raised: false, ..tail.0 };
                para.push((plain, " ".into()));
            }
        }
        para.extend(line.runs());
    }
    end(&mut para, last.map_or(body, |s| s.1), out);
}

/// Get the end of a line ready for the next: a space, unless a word was split between them.
fn join(tail: &mut String, next: &str, whole: &HashSet<String>) {
    let end = tail.trim_end().len();
    tail.truncate(end);
    let word = tail.rsplit(|c: char| !(c.is_alphabetic() || c == '-')).next().unwrap_or("").to_string();
    if tail.ends_with('-') && word.len() > 1 && next.starts_with(char::is_lowercase) {
        let rest = next.split(|c: char| !(c.is_alphabetic() || c == '-')).next().unwrap_or("");
        // Some words keep their hyphen: see how the document writes this one elsewhere.
        if !whole.contains(&format!("{word}{rest}").to_lowercase()) {
            tail.pop();
        }
    } else {
        tail.push(' ');
    }
}

fn title(raw: &[u8]) -> String {
    let wide = |f: fn([u8; 2]) -> u16| String::from_utf16_lossy(&raw[2..].as_chunks::<2>().0.iter().map(|c| f(*c)).collect::<Vec<_>>());
    match raw {
        [0xfe, 0xff, ..] => wide(u16::from_be_bytes),
        [0xff, 0xfe, ..] => wide(u16::from_le_bytes),
        _ => String::from_utf8(raw.to_vec()).unwrap_or_else(|_| raw.iter().map(|&b| b as char).collect()),
    }
}

fn numbers(n: &[usize]) -> String {
    let mut s = n.iter().take(8).map(|n| n.to_string()).collect::<Vec<_>>().join(", ");
    if n.len() > 8 {
        let _ = write!(s, " and {} more", n.len() - 8);
    }
    s
}

/// Read a PDF. Stops between pages once `limit` has passed, and says so.
pub fn read(bytes: &[u8], url: &str, limit: Duration) -> Result<Read, String> {
    // Files are strange in ways no parser foresees, and one must not end the program.
    std::panic::catch_unwind(|| convert(bytes, url, limit)).unwrap_or_else(|_| Err(format!("{url} is a PDF that could not be read")))
}

fn convert(bytes: &[u8], url: &str, limit: Duration) -> Result<Read, String> {
    let start = Instant::now();
    let pdf = Pdf::new(bytes.to_vec()).map_err(|e| match e {
        LoadPdfError::Decryption(DecryptionError::PasswordProtected) => format!("{url} is a PDF that needs a password"),
        _ => format!("{url} is a PDF that could not be read"),
    })?;
    let total = pdf.pages().len();
    let cache = InterpreterCache::new();
    let (mut pages, mut scans, mut blank, mut garbled, mut guessed) = (vec![], vec![], vec![], vec![], vec![]);
    for (i, page) in pdf.pages().iter().enumerate() {
        if i > 0 && start.elapsed() > limit {
            break;
        }
        let (w, h) = page.render_dimensions();
        let area = Rect::new(0.0, 0.0, w as f64, h as f64);
        let mut canvas = Canvas::default();
        let mut context = Context::new(page.initial_transform(true).to_kurbo(), area, &cache, pdf.xref(), InterpreterSettings::default());
        interpret_page(page, &mut context, &mut canvas);
        canvas.settle_sizes();
        let mut scan = false;
        let l = lines(&canvas, area, &mut scan);
        if scan {
            scans.push(i + 1);
        }
        if l.iter().all(Line::hidden) && canvas.shapes.iter().any(|s| s.path.is_none()) {
            blank.push(i + 1);
        }
        if canvas.unreadable * 10 > canvas.letters.len() {
            garbled.push(i + 1);
        }
        if canvas.guessed > 0 {
            guessed.push(i + 1);
        }
        pages.push(l);
    }
    // The size most of the text has, and the words written with a hyphen.
    let mut sizes = std::collections::HashMap::new();
    let mut whole = HashSet::new();
    for l in pages.iter().flatten() {
        let t = l.text();
        *sizes.entry((l.size * 4.0).round() as i64).or_insert(0) += t.len();
        whole.extend(t.split(|c: char| !(c.is_alphabetic() || c == '-')).filter(|w| w.trim_matches('-').contains('-')).map(str::to_lowercase));
    }
    let body = sizes.into_iter().max_by_key(|s| s.1).map_or(10.0, |s| s.0 as f64 / 4.0);
    let name = pdf.metadata().title.as_ref().map(|t| title(t)).filter(|t| !t.trim().is_empty());
    let name = name.unwrap_or_else(|| url.split(['?', '#']).next().and_then(|u| u.rsplit('/').next()).unwrap_or("PDF").into());
    let read = pages.len();
    let mut html = format!("<!doctype html><html><head><title>{}</title></head><body>\n", escape(name.trim()));
    for (i, l) in pages.into_iter().enumerate() {
        let _ = writeln!(html, "<section><h2>Page {}</h2>", i + 1);
        write_page(l, body, &whole, &mut html);
        html += "</section>\n";
    }
    html += "</body></html>";
    let mut notes = vec![];
    if read < total {
        notes.push(format!("only the first {read} of {total} pages of this PDF were read in time"));
    }
    if !scans.is_empty() {
        notes.push(format!("scanned pages: {}. Their text is a machine's reading of a picture, and may differ from what the picture shows", numbers(&scans)));
    }
    if !blank.is_empty() {
        notes.push(format!("pages that are only a picture, whose lettering was not read: {}", numbers(&blank)));
    }
    if !garbled.is_empty() {
        notes.push(format!("pages with letters that the file does not name, shown as \u{fffd}: {}", numbers(&garbled)));
    }
    if !guessed.is_empty() {
        notes.push(format!("pages with letters that the file does not name, read from their numbers, so check anything that matters: {}", numbers(&guessed)));
    }
    Ok(Read { html, notes, scans, guessed })
}
