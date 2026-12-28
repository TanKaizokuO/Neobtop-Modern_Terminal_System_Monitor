//! Who uses the memory, the processor or the GPU: a map of blocks as large as their share,
//! and a list saying where most of it is. An app opens into its parts on the same screen.
use super::app::{App, Focus, Hit, Row};
use super::draw::{bold, fg, put, right, row, since, summary};
use super::theme::mix;
use super::{blocks, graph, tour};
use crate::model::*;
use crate::pieces::{self, Piece};
use crate::util::{bytes, clock};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use std::collections::HashMap;
use std::sync::Arc;

/// Lists up to this long show the parts below each app.
const BOTH_LEVELS: usize = 22;
/// Smaller changes of memory are noise.
const NOISE: i64 = 20 << 20;
/// How far back to compare, in minutes.
pub const SPANS: [(i64, &str); 5] = [(15, "15 minutes"), (60, "an hour"), (6 * 60, "6 hours"), (24 * 60, "a day"), (7 * 24 * 60, "a week")];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fig {
    Mem,
    Cpu,
    Vram,
    Gpu,
}

impl Fig {
    pub fn of(self, p: &Piece) -> f64 {
        match self {
            Fig::Mem => p.mem as f64,
            Fig::Cpu => p.cpu as f64,
            Fig::Vram => p.vram as f64,
            Fig::Gpu => p.gpu as f64,
        }
    }

    pub fn text(self, v: f64) -> String {
        match self {
            Fig::Mem | Fig::Vram => bytes(v as u64),
            Fig::Cpu | Fig::Gpu => format!("{v:.1}%"),
        }
    }

    /// The least that is worth a line.
    fn least(self) -> f64 {
        match self {
            Fig::Mem | Fig::Vram => (1 << 20) as f64,
            Fig::Cpu => 0.04,
            Fig::Gpu => 0.5,
        }
    }

    fn verb(self) -> &'static str {
        if matches!(self, Fig::Mem | Fig::Vram) { "hold" } else { "use" }
    }
}

#[derive(Clone, Debug)]
pub struct Line {
    pub key: String,
    /// The way to it from the top of the tree.
    at: Vec<usize>,
    /// 1 for a part shown below its app.
    level: u8,
    value: f64,
}

/// The reading that growth is measured from.
#[derive(Clone, Debug)]
pub struct Then {
    pub snap: Arc<Snapshot>,
    /// False when nothing was recorded that far back, and this is the closest there is.
    pub exact: bool,
}

#[derive(Default)]
pub struct Who {
    /// Keys of the opened pieces, outermost first.
    pub path: Vec<String>,
    /// Where the innermost of them is in the tree.
    at: Vec<usize>,
    pub grew: bool,
    /// Minutes to compare with.
    pub span: i64,
    pub tree: Vec<Piece>,
    pub lines: Vec<Line>,
    pub then: Option<Then>,
    calm: HashMap<String, f64>,
    calm_at: i64,
}

impl Who {
    fn get(&self, at: &[usize]) -> Option<&Piece> {
        let (first, rest) = at.split_first()?;
        rest.iter().try_fold(self.tree.get(*first)?, |p, i| p.kids.get(*i))
    }

    pub fn piece(&self, line: usize) -> Option<&Piece> {
        self.get(&self.lines.get(line)?.at)
    }

    /// Everything opened on the way to a line, outermost first.
    pub fn above(&self, line: usize) -> Vec<&Piece> {
        let at = self.lines.get(line).map_or(&[][..], |l| &l.at);
        (1..at.len()).filter_map(|n| self.get(&at[..n])).collect()
    }

    /// Where the opened piece is in the tree. Forgets levels that have ended.
    fn opened(&mut self) -> Vec<usize> {
        let mut at = Vec::new();
        for (n, key) in self.path.iter().enumerate() {
            let kids = if n == 0 { &self.tree } else { self.get(&at).map_or(&self.tree, |p| &p.kids) };
            match kids.iter().position(|p| p.key == *key && !p.kids.is_empty()) {
                Some(i) => at.push(i),
                None => break,
            }
        }
        self.path.truncate(at.len());
        at
    }
}

/// Leaves out what has ended. An app with one part left has no parts worth opening.
fn running(p: &mut Piece) -> bool {
    p.kids.retain_mut(running);
    if p.kids.len() == 1 {
        p.kids = std::mem::take(&mut p.kids[0].kids);
    }
    p.system || !p.at.is_empty()
}

pub fn is_view(f: Focus) -> bool {
    matches!(f, Focus::Memory | Focus::Cpu | Focus::Gpu)
}

/// `+1.2 GB`, `−300 MB`, or nothing for a change too small to matter.
pub fn signed(v: i64) -> Option<String> {
    (v.abs() >= NOISE).then(|| format!("{}{}", if v > 0 { "+" } else { "−" }, bytes(v.unsigned_abs())))
}

/// What the memory no program accounts for is, largest first: `3.4 GB graphics and shared,
/// 1.1 GB compressed swap, 884 MB kernel`. `None` where the system doesn't say.
fn held_by_system(m: &Mem, rest: u64) -> Option<String> {
    let left = rest.checked_sub(m.swap_held + m.kernel).filter(|_| m.kernel > 0)?;
    let mut v = [(left, "graphics and shared"), (m.swap_held, "compressed swap"), (m.kernel, "kernel")];
    v.sort_by_key(|x| std::cmp::Reverse(x.0));
    Some(v.iter().filter(|x| x.0 >= 50 << 20).map(|(n, what)| format!("{} {what}", bytes(*n))).collect::<Vec<_>>().join(", ")).filter(|s| !s.is_empty())
}

fn count(n: usize, one: &str) -> String {
    if n == 1 { format!("one {one}") } else { format!("{n} {one}{}", if one.ends_with('s') { "es" } else { "s" }) }
}

/// Where most of it is, in one sentence. The first that fits is used.
pub fn why(p: &Piece, fig: Fig, procs: &[Proc], width: usize) -> String {
    if p.system {
        let long = match fig {
            _ if p.what.is_some() => p.what.as_deref().unwrap_or_default(),
            Fig::Mem => "the kernel, and files shared by several programs",
            Fig::Cpu => "the kernel, and programs too short-lived to list",
            _ => "the driver, and programs hidden from you",
        };
        return if long.chars().count() <= width { long.into() } else { long.split(',').next().unwrap_or(long).into() };
    }
    let fits = |v: Vec<String>| v.iter().find(|s| s.chars().count() <= width).or(v.last()).cloned().unwrap_or_default();
    if p.kids.is_empty() {
        let what = match &p.what {
            Some(w) if !w.is_empty() => w.clone(),
            Some(_) => String::new(),
            None => summary(p.at.iter().filter_map(|i| procs.get(*i)).map(|q| (&*q.label, q.mem)), width),
        };
        return if what.is_empty() { count(p.at.len(), "process") } else { what };
    }
    let mut leaves = p.leaves();
    let sum = |v: &[&Piece]| v.iter().map(|l| fig.of(l)).sum::<f64>();
    let (own, helpers): (Vec<&Piece>, Vec<&Piece>) = leaves.iter().partition(|l| l.own);
    if !own.is_empty() && sum(&helpers) >= fig.least() * 20.0 {
        let n: usize = helpers.iter().map(|h| h.at.len()).sum();
        let helped = format!("{} in {}", fig.text(sum(&helpers)), if n == 1 { "one helper".into() } else { format!("{n} helpers") });
        let sessions = p.kids.iter().filter(|k| k.what.as_deref() == Some("session")).count();
        let itself = format!("{} itself, {helped}", fig.text(sum(&own)));
        return fits(vec![if sessions > 1 { format!("{sessions} sessions: {itself}") } else { itself.clone() }, itself, helped]);
    }
    let pages: Vec<&Piece> = leaves.iter().filter(|l| &*l.name == "web page").copied().collect();
    if pages.len() > 1 && sum(&pages) > fig.of(p) * 0.5 {
        return format!("{} web pages {} {}", pages.len(), fig.verb(), fig.text(sum(&pages)));
    }
    leaves.sort_by(|a, b| fig.of(b).total_cmp(&fig.of(a)));
    let top = format!("{}, {}", leaves[0].name, fig.text(fig.of(leaves[0])));
    fits(vec![format!("biggest piece is {top}"), top])
}

impl App {
    pub fn fig(&self) -> Fig {
        match self.focus {
            Focus::Cpu => Fig::Cpu,
            // Some systems only say how busy each program keeps the GPU.
            Focus::Gpu if self.shown.procs.iter().all(|p| p.vram == 0) && self.shown.gpus.iter().all(|g| g.mem_total.is_none()) => Fig::Gpu,
            Focus::Gpu => Fig::Vram,
            _ => Fig::Mem,
        }
    }

    /// Finds the reading from `back` minutes before the one shown.
    pub fn earlier(&mut self, back: i64) -> Option<Then> {
        let minute = self.shown.ts / 60_000;
        if let Some((.., t)) = self.found.iter().find(|(b, m, _)| (*b, *m) == (back, minute)) {
            return t.clone();
        }
        let target = self.shown.ts - back * 60_000;
        // Anything closer than this isn't worth comparing with.
        let latest = self.shown.ts - 30_000;
        let near = |s: &Arc<Snapshot>| (s.ts - target).abs() < 180_000;
        let ring = || {
            let at_or_before = self.ring.iter().rev().find(|s| s.ts <= target);
            at_or_before.or(self.ring.front().filter(|s| s.ts < latest)).cloned()
        };
        let snap = if self.demo {
            Some(Arc::new(super::demo::snapshot(target).for_history()))
        } else if let Some(s) = ring().filter(near) {
            Some(s)
        } else {
            // The first minute recorded since then, which may be later when nothing was on.
            let from = self.minutes.iter().find(|m| m.ts + 60_000 > target && m.ts < latest).map(|m| m.ts.max(target));
            let saved = from.and_then(|t| self.reader.as_mut()?.at(t, 90_000));
            saved.or_else(ring)
        };
        let t = snap.filter(|s| !s.is_blank() && s.ts < latest).map(|snap| Then { exact: near(&snap), snap });
        self.found.retain(|(b, m, _)| *m == minute && *b != back);
        self.found.push((back, minute, t.clone()));
        t
    }

    /// Works out the pieces and the lines of the list.
    pub fn who_rows(&mut self, rows: &mut Vec<Row>) {
        let snap = self.shown.clone();
        let fig = self.fig();
        let grew = self.who.grew && self.focus == Focus::Memory;
        self.who.then = if self.focus == Focus::Memory { self.earlier(if grew { self.who.span } else { 60 }) } else { None };
        let then = self.who.then.as_ref().map(|t| t.snap.clone());
        let mut tree = pieces::tree(&snap, then.as_deref(), self.cfg.memory.helpers != "alone");
        let all: f64 = tree.iter().map(|p| fig.of(p)).sum();
        if !self.filter.is_empty() {
            tree.retain(|p| p.at.iter().any(|i| self.matches(&snap.procs[*i])));
        } else {
            let used = match fig {
                Fig::Mem => snap.mem.used as f64,
                Fig::Cpu => snap.cpu.percent as f64,
                Fig::Vram => snap.gpus.iter().filter_map(|g| g.mem_used).sum::<u64>() as f64,
                Fig::Gpu => 0.0,
            };
            let rest = used - all;
            if rest > fig.least() * 50.0 || (fig == Fig::Cpu && rest > 0.3) {
                let mut p = Piece { key: "\0system".into(), name: "system".into(), system: true, ..Default::default() };
                match fig {
                    Fig::Mem => {
                        p.mem = rest as u64;
                        p.what = held_by_system(&snap.mem, p.mem);
                    }
                    Fig::Vram => p.vram = rest as u64,
                    _ => p.cpu = rest as f32,
                }
                tree.push(p);
            }
        }
        if !grew {
            tree.retain_mut(running);
        }
        let w = &mut self.who;
        w.tree = tree;
        // Processor use jumps about, so the order follows a few seconds of it.
        if fig == Fig::Cpu && w.calm_at != snap.ts {
            let old = std::mem::take(&mut w.calm);
            let mut todo: Vec<&Piece> = w.tree.iter().collect();
            while let Some(p) = todo.pop() {
                let v = p.cpu as f64;
                w.calm.insert(p.key.clone(), old.get(&p.key).map_or(v, |o| o * 0.8 + v * 0.2));
                todo.extend(&p.kids);
            }
            w.calm_at = snap.ts;
        }
        w.at = w.opened();
        let at = w.at.clone();
        let calm = |p: &Piece| if fig == Fig::Cpu { w.calm.get(&p.key).copied().unwrap_or(p.cpu as f64) } else { fig.of(p) };
        let ranked = |at: &[usize], kids: &[Piece], level: u8| {
            let mut v: Vec<(f64, bool, Line)> = kids
                .iter()
                .enumerate()
                .filter(|(_, p)| if grew { !p.system && p.change.abs() >= NOISE } else { fig.of(p) >= fig.least() })
                .map(|(i, p)| {
                    let value = if grew { p.change as f64 } else { fig.of(p) };
                    (if grew { value } else { calm(p) }, p.system, Line { key: p.key.clone(), at: [at, &[i]].concat(), level, value })
                })
                .collect();
            v.sort_by(|a, b| a.1.cmp(&b.1).then(b.0.total_cmp(&a.0)).then(a.2.key.cmp(&b.2.key)));
            v.into_iter().map(|x| x.2).collect::<Vec<_>>()
        };
        let kids = |at: &[usize]| w.get(at).map_or(&w.tree[..], |p| &p.kids);
        let top = ranked(&at, kids(&at), 0);
        let both: Vec<Line> = top.iter().flat_map(|l| [vec![l.clone()], w.get(&l.at).map(|p| ranked(&l.at, &p.kids, 1)).unwrap_or_default()].concat()).collect();
        let shown = both.iter().filter(|l| w.get(&l.at).is_none_or(|p| !p.system)).count();
        let lines = if shown <= BOTH_LEVELS { both } else { top };
        rows.extend((0..lines.len()).map(Row::Piece));
        w.lines = lines;
    }

    /// Opens the selected piece, or says more about it when it has no parts.
    pub fn open_piece(&mut self) {
        let Some(p) = self.who.piece(self.sel) else { return };
        if p.system {
            return;
        }
        if p.kids.is_empty() {
            return self.open_details(false);
        }
        let path = self.who.above(self.sel).iter().map(|a| a.key.clone()).chain([p.key.clone()]).collect();
        self.who.path = path;
        self.filter.clear();
        self.to_top();
    }

    /// Goes up one level and keeps what was open selected. False at the top.
    pub fn close_piece(&mut self) -> bool {
        let Some(k) = self.who.path.pop() else { return false };
        self.to_top();
        self.select_piece(&k);
        true
    }

    pub fn select_piece(&mut self, key: &str) {
        if let Some(i) = self.who.lines.iter().position(|l| l.key == key) {
            self.select(i);
        }
    }

    /// Shows what grew, or goes back from it.
    pub fn toggle_grew(&mut self) {
        if self.focus != Focus::Memory {
            self.go(Focus::Memory);
        }
        self.who.grew = !self.who.grew;
        self.who.span = self.cfg.memory.compare_minutes as i64;
        self.to_top();
    }

    pub fn next_span(&mut self) {
        let i = SPANS.iter().position(|s| s.0 > self.who.span).unwrap_or(0);
        self.who.span = SPANS[i].0;
        self.to_top();
    }
}

fn span_name(minutes: i64) -> String {
    SPANS.iter().find(|s| s.0 == minutes).map_or(format!("{minutes} minutes"), |s| s.1.into())
}

// ---- drawing ----

/// A picture in half characters: two colours above each other in every cell.
pub struct Halves {
    w: usize,
    v: Vec<Color>,
}

impl Halves {
    pub fn new(w: u16, rows: u16) -> Halves {
        Halves { w: w as usize, v: vec![Color::Reset; w as usize * rows as usize * 2] }
    }

    pub fn set(&mut self, x: usize, y: usize, c: Color) {
        if x < self.w
            && let Some(p) = self.v.get_mut(y * self.w + x) {
                *p = c;
            }
    }

    pub fn paint(&self, buf: &mut Buffer, x: u16, y: u16, ground: Color) {
        for (i, pair) in self.v.chunks(self.w * 2).enumerate() {
            for c in 0..self.w {
                let of = |v: Color| if v == Color::Reset { ground } else { v };
                let (a, b) = (of(pair[c]), of(pair[self.w + c]));
                let (s, st) = match (a, b) {
                    (a, b) if a == b => (" ", Style::new().bg(a)),
                    (Color::Reset, b) => ("▄", Style::new().fg(b)),
                    (a, b) => ("▀", Style::new().fg(a).bg(b)),
                };
                buf.set_string(x + c as u16, y + i as u16, s, st);
            }
        }
    }
}

/// Cuts a rectangle into parts of the given sizes, each as close to a square as it gets.
fn cut(sizes: &[f64], mut w: f64, mut h: f64) -> Vec<[f64; 4]> {
    let (mut x, mut y) = (0.0, 0.0);
    let scale = w * h / sizes.iter().sum::<f64>().max(f64::MIN_POSITIVE);
    let area: Vec<f64> = sizes.iter().map(|s| s * scale).collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < area.len() {
        let side = w.min(h).max(0.001);
        let worst = |v: &[f64]| {
            let sum: f64 = v.iter().sum();
            v.iter().map(|b| (side * side * b / (sum * sum)).max(sum * sum / (side * side * b))).fold(0.0, f64::max)
        };
        let mut end = i + 1;
        while end < area.len() && worst(&area[i..end + 1]) <= worst(&area[i..end]) {
            end += 1;
        }
        let sum: f64 = area[i..end].iter().sum();
        let mut along = 0.0;
        for a in &area[i..end] {
            if w >= h {
                let cw = sum / h;
                out.push([x, y + along, cw, a / cw]);
                along += a / cw;
            } else {
                let ch = sum / w;
                out.push([x + along, y, a / ch, ch]);
                along += a / ch;
            }
        }
        if w >= h {
            x += sum / h;
            w -= sum / h;
        } else {
            y += sum / w;
            h -= sum / w;
        }
        i = end;
    }
    out
}

pub struct Tile {
    pub line: usize,
    pub size: f64,
    pub name: String,
    pub count: usize,
    pub chosen: bool,
    pub system: bool,
    /// How many apps share it, when it stands for more than one.
    pub shared: usize,
    pub color: Color,
}

/// One tile's place: columns, half rows, and the room for text.
struct Place {
    x: (usize, usize),
    y: (usize, usize),
    text_y: usize,
    rows: usize,
    width: usize,
}

fn place(t: [f64; 4], w: usize, rows: usize) -> Place {
    let r = |v: f64| v.round() as usize;
    let (x0, x1, y0, y1) = (r(t[0]), r(t[0] + t[2]), r(t[1] / ASPECT), r((t[1] + t[3]) / ASPECT));
    // One cell or half row between blocks, none at the edge.
    let x_end = if x1 >= w { w } else { x1.saturating_sub(1) };
    let y_end = if y1 >= rows * 2 { rows * 2 } else { y1.saturating_sub(1) };
    let text_y = y0.div_ceil(2);
    Place { x: (x0, x_end.max(x0 + 1)), y: (y0, y_end.max(y0 + 1)), text_y, rows: (y_end / 2).saturating_sub(text_y), width: x_end.saturating_sub(x0 + 2) }
}

/// Height of half a character compared with its width.
const ASPECT: f64 = 1.05;

/// Columns on the screen. Some characters take two.
pub fn wide(s: &str) -> usize {
    ratatui::text::Span::raw(s).width()
}

pub struct Look {
    pub fig: Fig,
    pub grew: bool,
    pub small: bool,
    /// Shows blocks too narrow for their whole name as well.
    pub loose: bool,
    pub text: Color,
    pub fill: Color,
}

impl Look {
    fn amount(&self, v: f64) -> String {
        if self.grew { signed(v as i64).unwrap_or("·".into()) } else { self.fig.text(v) }
    }
}

fn map(buf: &mut Buffer, a: Rect, app: &mut App, look: &Look) {
    let t = app.theme;
    let who = &app.who;
    let selected = who.lines.get(app.sel).map(|l| if l.level == 1 { l.at[..l.at.len() - 1].to_vec() } else { l.at.clone() });
    let tops: Vec<Tile> = who
        .lines
        .iter()
        .enumerate()
        .filter(|(_, l)| l.level == 0 && l.value > 0.0)
        .filter_map(|(i, l)| {
            let p = who.get(&l.at)?;
            let color = if look.grew { t.warn } else { p.card.filter(|_| app.focus == Focus::Gpu).map_or(look.fill, |c| t.fill.gpus[c as usize % 4]) };
            Some(Tile { line: i, size: l.value, name: p.name.to_string(), count: if p.system { 1 } else { p.at.len() }, chosen: selected.as_ref() == Some(&l.at), system: p.system, shared: 0, color })
        })
        .collect();
    tiles(buf, a, app, look, tops);
}

/// More blocks than this never fit with their names.
const MOST: usize = 60;

/// Draws blocks as large as their share, the largest first.
pub fn tiles(buf: &mut Buffer, a: Rect, app: &mut App, look: &Look, mut tops: Vec<Tile>) {
    let t = app.theme;
    tops.sort_by(|a, b| b.size.total_cmp(&a.size));
    if tops.is_empty() || a.height == 0 {
        return;
    }
    let (w, rows) = (a.width as usize, a.height as usize);
    let cells = |tiles: &[Tile]| cut(&tiles.iter().map(|b| b.size).collect::<Vec<_>>(), w as f64, rows as f64 * 2.0 * ASPECT);
    let named = |b: &Tile, p: &Place| {
        let size = look.amount(b.size);
        match p.rows {
            0 => false,
            _ if look.loose => p.width >= 4,
            // A narrow block for the rest can say "+4" instead.
            _ if b.shared > 0 && p.width > 2 && p.width < wide(&b.name) => true,
            1 => wide(&b.name) + 1 + wide(&size) <= p.width,
            _ => wide(&b.name).max(wide(&size)) <= p.width,
        }
    };
    // As many blocks as can each carry their name; the others share one.
    let mut tiles = Vec::new();
    for n in (1..=tops.len().min(MOST)).rev() {
        let few = &tops[n..];
        if few.len() == 1 {
            continue;
        }
        tiles = tops[..n].iter().map(|b| Tile { name: b.name.clone(), ..*b }).collect();
        tiles.sort_by_key(|b| b.system);
        if !few.is_empty() {
            let name = if few.iter().any(|b| b.system) { "the rest".into() } else { format!("{} smaller", few.len()) };
            let color = if app.focus == Focus::Gpu { t.dim } else { few[0].color };
            tiles.push(Tile { line: few[0].line, size: few.iter().map(|b| b.size).sum(), name, count: 1, chosen: few.iter().any(|b| b.chosen), system: false, shared: few.len(), color });
        }
        if cells(&tiles).iter().zip(&tiles).all(|(c, b)| named(b, &place(*c, w, rows))) {
            break;
        }
    }
    let plain = t.ground == Color::Reset;
    let light = matches!(t.ground, Color::Rgb(r, ..) if r > 128);
    let mut px = Halves::new(a.width, a.height);
    let mut words = Vec::new();
    for (i, (c, b)) in cells(&tiles).into_iter().zip(&tiles).enumerate() {
        let p = place(c, w, rows);
        let (bg, ink) = match b {
            // The light theme's amber is dark.
            b if b.chosen => (b.color, if look.grew && light { Color::Rgb(255, 255, 255) } else { t.ink }),
            _ if plain => (Color::DarkGray, Color::White),
            b if b.system => (mix(t.dim, t.ground, 0.8), t.dim),
            _ => (mix(b.color, t.ground, (0.42 + i as f32 * 0.07).min(0.8)), mix(b.color, if light { Color::Rgb(0, 0, 0) } else { Color::Rgb(255, 255, 255) }, if light { 0.72 } else { 0.6 })),
        };
        for y in p.y.0..p.y.1 {
            for x in p.x.0..p.x.1 {
                px.set(x, y, bg);
            }
        }
        let y = p.y.0 / 2;
        app.hits.push((Rect { x: a.x + p.x.0 as u16, y: a.y + y as u16, width: (p.x.1 - p.x.0) as u16, height: (p.y.1.div_ceil(2) - y).max(1) as u16 }.intersection(a), Hit::Row(b.line)));
        if p.rows == 0 || p.width < 3 {
            continue;
        }
        let size = look.amount(b.size);
        let counted = format!("{} ×{}", b.name, b.count);
        let name = if b.count > 1 && wide(&counted) <= p.width { counted } else if wide(&b.name) <= p.width { b.name.clone() } else if b.shared > 0 { format!("+{}", b.shared) } else { b.name.chars().take(p.width - 1).chain(['…']).collect() };
        let (x, y) = (a.x + p.x.0 as u16 + 1, a.y + p.text_y as u16);
        let style = Style::new().fg(ink).bg(bg);
        if p.rows == 1 {
            let both = format!("{} {size}", b.name);
            words.push((x, y, p.width, if wide(&both) <= p.width { both } else { name }, style.add_modifier(Modifier::BOLD)));
        } else {
            let y = y + u16::from(p.rows > 3);
            words.push((x, y, p.width, name, style.add_modifier(Modifier::BOLD)));
            if wide(&size) <= p.width {
                words.push((x, y + 1, p.width, size, style));
            }
        }
    }
    px.paint(buf, a.x, a.y, t.ground);
    for (x, y, w, s, st) in words {
        buf.set_stringn(x, y, s, w, st);
    }
}

/// `61.2 of 128 GB in use`, and what this is about at the right end.
fn heading(buf: &mut Buffer, a: Rect, app: &App, look: &Look) {
    let t = app.theme;
    let s = &app.shown;
    let who = &app.who;
    let open: Vec<&Piece> = (1..=who.at.len()).filter_map(|n| who.get(&who.at[..n])).collect();
    let mut x = a.x;
    let mut say = |text: &str, st: Style| {
        put(buf, x, a.y, a.right().saturating_sub(x), text, st);
        x += wide(text) as u16;
    };
    let name = if look.grew { "What grew" } else { match look.fig { Fig::Mem => "Memory", Fig::Cpu => "Processor", Fig::Vram => "GPU memory", Fig::Gpu => "GPU" } };
    say(name, bold(if look.grew { t.warn } else { look.text }));
    for p in &open {
        say(" › ", fg(t.dim));
        say(&p.name, bold(t.text));
    }
    say("  ", fg(t.dim));
    let then = who.then.as_ref();
    let change = match open.last() {
        Some(p) => p.change,
        None => then.map_or(0, |t| s.mem.used as i64 - t.snap.mem.used as i64),
    };
    let since_then = |t: &Then, name: &str| if t.exact { format!("{name} ago") } else { since(t.snap.ts, s.ts) };
    let cards: Vec<&Gpu> = s.gpus.iter().filter(|g| g.mem_total.is_some()).collect();
    let main = if s.is_blank() {
        "nothing was recorded at this time".into()
    } else if look.grew {
        match then {
            Some(t) => format!("{} compared with {}", signed(change).unwrap_or("no change".into()), since_then(t, &span_name(who.span))),
            None => "nothing to compare with yet, because nothing was recorded before".into(),
        }
    } else if let Some(p) = open.last() {
        let v = look.fig.of(p);
        let part = if look.fig == Fig::Mem && !look.small { format!(", {:.0}% of all memory", pct(p.mem, s.mem.total)) } else { String::new() };
        format!("{}{part}", look.fig.text(v))
    } else {
        match look.fig {
            Fig::Mem => format!("{} in use", blocks::of(s.mem.used, s.mem.total)),
            Fig::Cpu => format!("{:.0}% in use", s.cpu.percent),
            _ if s.gpus.is_empty() => "none found, or its driver isn't installed".into(),
            Fig::Vram if cards.is_empty() => format!("{} in use, part of the normal memory", bytes(s.gpus.iter().filter_map(|g| g.mem_used).sum())),
            Fig::Vram => format!("{} in use{}", blocks::of(cards.iter().filter_map(|g| g.mem_used).sum(), cards.iter().filter_map(|g| g.mem_total).sum()), if cards.len() > 1 { format!(" on {} cards", cards.len()) } else { String::new() }),
            Fig::Gpu => s.gpu_max().map_or("use not reported".into(), |p| format!("{p:.0}% in use")),
        }
    };
    say(&main, fg(t.text));
    let mut free = a.right().saturating_sub(x + 2);
    let mut end = |buf: &mut Buffer, text: &str, c: Color| {
        let n = wide(text) as u16;
        if n <= free && n > 0 {
            free -= n;
            put(buf, x + 2 + free, a.y, n, text, fg(c));
            return true;
        }
        false
    };
    if app.view.is_some() {
        end(buf, &format!("at {}", clock(s.ts, if app.live.ts - s.ts > 20 * 3_600_000 { "%a %H:%M" } else { "%H:%M:%S" })), t.warn);
    } else if look.grew {
        end(buf, if look.small { "" } else { "z  compare with another time" }, t.dim);
    } else if look.fig == Fig::Mem {
        if let Some(c) = then {
            let when = if c.exact { "in an hour".into() } else { format!("since {}", since(c.snap.ts, s.ts)) };
            end(buf, &signed(change).map_or(format!("no change {when}"), |c| format!("{c} {when}")), t.dim);
        }
        if open.is_empty() && !look.small && s.mem.swap_total > 0 {
            end(buf, &format!("swap {}     ", blocks::of(s.mem.swap_used, s.mem.swap_total)), t.dim);
        }
    } else if look.fig == Fig::Cpu && open.is_empty() {
        let n = s.cpu.cores.len().min(if look.small { 16 } else { 32 });
        let strip: String = s.cpu.cores[..n].iter().map(|c| graph::BARS[1 + (c / 12.5).clamp(0.0, 7.0) as usize]).collect();
        end(buf, &strip, mix(look.text, t.ground, 0.2));
        if !look.small {
            end(buf, "each thread ", t.dim);
            end(buf, &s.cpu.temp_c.map_or(String::new(), |c| format!("{}     ", app.degrees(c))), t.dim);
        }
    } else if open.is_empty() && !look.small {
        for (i, g) in s.gpus.iter().enumerate().rev() {
            if let (Some(u), Some(total)) = (g.mem_used, g.mem_total)
                && end(buf, &format!("{} {}", blocks::card_name(g), blocks::of(u, total)), t.card(i)) {
                    end(buf, "    ", t.dim);
                }
        }
    }
}

/// How full it is. An opened app's share is bright, what grew is amber.
fn gauge(buf: &mut Buffer, a: Rect, app: &App, look: &Look) {
    let t = app.theme;
    let s = &app.shown;
    let empty = mix(look.fill, t.ground, 0.88);
    let empty = if t.ground == Color::Reset { Color::Reset } else { empty };
    let mut px = Halves::new(a.width, 1);
    let halves = if look.small { 1 } else { 2 };
    let mut bar = |from: usize, to: usize, c: Color| {
        for x in from..to {
            for y in 0..halves {
                px.set(x, y, c);
            }
        }
    };
    let w = a.width as usize;
    let part = |v: f64, w: usize| (v.clamp(0.0, 1.0) * w as f64).round() as usize;
    let opened = app.who.get(&app.who.at);
    let cards: Vec<(usize, &Gpu, u64)> = s.gpus.iter().enumerate().filter_map(|(i, g)| Some((i, g, g.mem_total?))).collect();
    if look.fig == Fig::Vram && opened.is_none() && !cards.is_empty() {
        let total: u64 = cards.iter().map(|c| c.2).sum();
        let (mut from, mut sum) = (0, 0);
        for (n, (i, g, size)) in cards.iter().enumerate() {
            sum += size;
            let next = part(sum as f64 / total as f64, w);
            let end = if n + 1 < cards.len() { next.saturating_sub(1).max(from) } else { w };
            bar(from, end, empty);
            bar(from, from + part(g.mem_percent().unwrap_or(0.0) as f64 / 100.0, end - from), t.fill.gpus[i % 4]);
            from = next;
        }
    } else {
        let (used, total) = match look.fig {
            Fig::Mem => (s.mem.used as f64, s.mem.total as f64),
            Fig::Cpu => (s.cpu.percent as f64, 100.0),
            Fig::Vram if cards.is_empty() => (s.gpus.iter().filter_map(|g| g.mem_used).sum::<u64>() as f64, s.mem.total as f64),
            Fig::Vram => (cards.iter().filter_map(|c| c.1.mem_used).sum::<u64>() as f64, cards.iter().map(|c| c.2).sum::<u64>() as f64),
            Fig::Gpu => (s.gpu_max().unwrap_or(0.0) as f64, 100.0),
        };
        let total = total.max(1.0);
        let full = part(used / total, w);
        bar(0, w, empty);
        match opened {
            Some(p) => {
                bar(0, full, mix(look.fill, t.ground, 0.72));
                bar(0, part(look.fig.of(p) / total, w).max(1), if look.grew { t.warn } else { look.fill });
            }
            None => {
                bar(0, full, look.fill);
                if let Some(then) = app.who.then.as_ref().filter(|_| look.grew) {
                    bar(full - part(used / total - then.snap.mem.used as f64 / total, w).min(full), full, t.warn);
                }
            }
        }
    }
    px.paint(buf, a.x, a.y, t.ground);
}

fn list(buf: &mut Buffer, a: Rect, app: &mut App, look: &Look) {
    let t = app.theme;
    let s = app.shown.clone();
    let track = mix(t.dim, t.ground, 0.84);
    let track = if t.ground == Color::Reset { t.faint } else { track };
    app.page = a.height.saturating_sub(1) as usize;
    app.keep_visible();
    let left = app.who.lines.len().saturating_sub(app.offset + app.page);
    // The last line says how many are below it.
    let more = left > 0 && app.page > 3;
    if more {
        app.page -= 1;
        app.keep_visible();
    }
    if app.touring() {
        // The tour's card lies over the last lines.
        app.offset = app.offset.max((app.sel + 1).saturating_sub(app.page.saturating_sub(tour::CARD).max(1)));
    }
    let narrow = a.width < 64;
    let name_w: u16 = if look.small { 17 } else { 24 };
    let bar_w = if narrow { 0 } else if look.small { 10 } else { (a.width as u32 * 19 / 100).clamp(20, 48) as u16 };
    let last_w: u16 = if look.small { 8 } else { 11 };
    let value_end = a.x + 1 + name_w + 9;
    let bar_x = value_end + 2;
    let what_x = bar_x + bar_w + if bar_w > 0 { 2 } else { 0 };
    let end = a.right() - 1;
    let what_w = end.saturating_sub(last_w + what_x) as usize;
    let top = app.who.path.is_empty();

    let filter = app.typing || !app.filter.is_empty();
    let first = if filter { format!("/{}{}", app.filter, if app.typing { "▏" } else { "" }) } else if top { "App".into() } else { "Piece".into() };
    put(buf, a.x + 1, a.y, name_w, &first, if filter { bold(t.warn) } else { fg(t.dim) });
    let name = match look.fig { _ if look.grew => "Change", Fig::Mem => "Memory", Fig::Cpu => "Processor", Fig::Vram if look.small => "GPU mem", Fig::Vram => "GPU memory", Fig::Gpu => "GPU" };
    right(buf, value_end - 11, a.y, 11, name, bold(t.text));
    let what = if look.grew { "Before and now" } else if !top { "What it is" } else if look.fig == Fig::Mem || look.fig == Fig::Vram { "What holds it" } else { "Where it goes" };
    put(buf, what_x, a.y, what_w as u16, what, fg(t.dim));
    let last = match look.fig {
        _ if look.grew => if look.small { "".into() } else { "Memory".into() },
        Fig::Mem => match &app.who.then {
            Some(t) if !t.exact => format!("From {}", clock(t.snap.ts, "%H:%M")),
            _ if look.small => "1 hour".into(),
            _ => "Last hour".into(),
        },
        Fig::Vram => "GPU use".into(),
        _ => "Memory".to_string(),
    };
    right(buf, end - last_w, a.y, last_w, &last, fg(t.dim));

    if app.who.lines.is_empty() && !s.is_blank() {
        let why = match look.fig {
            _ if filter => "Nothing matches. Esc clears the search.",
            _ if look.grew && app.who.then.is_none() => "neotop needs a few minutes of recordings to compare with.",
            _ if look.grew => "Nothing grew or shrank by more than 20 MB.",
            Fig::Vram | Fig::Gpu => "No program is using the GPU.",
            _ => "No programs found.",
        };
        put(buf, a.x + 1, a.y + 1, a.width - 2, why, fg(t.dim));
    }
    let largest = app.who.lines.iter().map(|l| l.value.abs()).fold(0.001, f64::max);
    for i in 0..app.page {
        let at = app.offset + i;
        let (Some(l), Some(p)) = (app.who.lines.get(at), app.who.piece(at)) else { break };
        let y = a.y + 1 + i as u16;
        let line = row(a, y);
        if at == app.sel {
            buf.set_style(line, Style::new().bg(t.select));
        }
        let below = l.level == 1;
        let base = if look.grew {
            if l.value > 0.0 { t.warn } else { t.mem }
        } else if p.system {
            t.dim
        } else if app.focus == Focus::Gpu {
            t.card(p.card.unwrap_or(0) as usize)
        } else {
            look.text
        };
        let color = if below { mix(base, t.ground, 0.35) } else { base };
        let strong = |c: Color| if below { fg(c) } else { bold(c) };
        let indent = if below { 4 } else { 2 };
        if !p.kids.is_empty() {
            put(buf, a.x + indent - 1, y, 1, "▸", fg(t.dim));
        }
        let n = p.at.len();
        let counted = if n > 1 { format!("×{n}") } else { String::new() };
        let room = (name_w - indent) as usize - if n > 1 { wide(&counted) + 1 } else { 0 };
        put(buf, a.x + 1 + indent, y, room as u16, &crate::util::shorten(&p.name, room), if p.system { fg(t.dim) } else { strong(if below { mix(t.text, t.ground, 0.25) } else { t.text }) });
        right(buf, a.x + 1, y, name_w, &counted, fg(t.dim));
        right(buf, value_end - 9, y, 9, &look.amount(l.value), if p.system { fg(color) } else { strong(color) });
        if bar_w > 0 {
            put(buf, bar_x, y, bar_w, &"━".repeat(bar_w as usize), fg(track));
            let full = l.value.abs() / largest;
            if look.grew {
                // From the middle: more to the right, less to the left.
                let half = (bar_w - 1) / 2;
                let n = ((full * half as f64).round() as u16).max(1);
                put(buf, if l.value > 0.0 { bar_x + half + 1 } else { bar_x + half - n }, y, n, &"━".repeat(n as usize), fg(color));
                put(buf, bar_x + half, y, 1, "│", fg(t.dim));
            } else {
                let n = ((full * bar_w as f64).round() as usize).max(1);
                put(buf, bar_x, y, bar_w, &"━".repeat(n), fg(if p.system { mix(t.dim, t.ground, 0.4) } else { color }));
            }
        }
        let started = (p.start > 0).then(|| since(p.start as i64 * 1000, s.ts));
        let text = if look.grew {
            let was = (p.mem as i64 - p.change).max(0) as u64;
            match (p.at.is_empty(), p.new) {
                (true, _) => format!("was {}, now closed", bytes(was)),
                (_, true) => format!("new, started at {}", started.unwrap_or_default()),
                _ => format!("was {}, now {}", bytes(was), bytes(p.mem)),
            }
        } else {
            let mut text = why(p, look.fig, &s.procs, what_w);
            if let Some(at) = started.filter(|_| p.kids.is_empty() && (below || !top)) {
                let more = format!(", since {at}");
                if wide(&text) + wide(&more) <= what_w {
                    text += &more;
                }
            }
            text
        };
        put(buf, what_x, y, what_w as u16, &crate::util::shorten(&text, what_w), fg(t.dim));
        let (last, c) = match look.fig {
            _ if look.grew => (if look.small { String::new() } else if p.at.is_empty() { "·".into() } else { bytes(p.mem) }, if below { t.dim } else { t.text }),
            Fig::Mem => signed(p.change).map_or(("·".into(), t.faint), |c| (c, if p.change > 0 { t.warn } else { t.mem })),
            Fig::Vram => if p.gpu >= 0.5 { (format!("{:.0}%", p.gpu), color) } else { ("·".into(), t.faint) },
            _ => if p.system { ("·".into(), t.faint) } else { (bytes(p.mem), t.mem) },
        };
        right(buf, end - last_w, y, last_w, &last, fg(c));
        app.hits.push((line, Hit::Row(at)));
        if at == app.sel && t.ground == Color::Reset {
            buf.set_style(line, Style::new().fg(Color::Black).bg(Color::Gray));
        }
    }
    let left = app.who.lines.len().saturating_sub(app.offset + app.page);
    if more && left > 0 {
        let mut text = format!("and {left} more");
        // The system's part comes last, and can be the largest of all.
        if let Some(p) = app.who.lines.last().and_then(|l| app.who.get(&l.at)).filter(|p| p.system) {
            let short = format!("{text}, system {}", look.amount(look.fig.of(p)));
            let long = format!("{short}: {}", why(p, look.fig, &s.procs, usize::MAX));
            text = if wide(&long) <= a.width as usize - 2 { long } else { short };
        }
        put(buf, a.x + 1, a.y + 1 + app.page as u16, a.width - 2, &text, fg(t.dim));
    }
}

pub fn draw(buf: &mut Buffer, area: Rect, list_end: u16, app: &mut App) {
    let t = app.theme;
    let small = area.width < 100 || area.height < 32;
    let (text, fill) = match app.focus {
        Focus::Cpu => (t.cpu, t.fill.cpu),
        Focus::Gpu => (t.gpu, t.fill.gpus[0]),
        _ => (t.mem, t.fill.mem),
    };
    let look = Look { fig: app.fig(), grew: app.who.grew && app.focus == Focus::Memory, small, loose: false, text, fill };
    let edge = if area.width >= 140 { 3 } else { 2 };
    let a = Rect { x: area.x + edge, width: area.width - edge * 2, ..area };
    let y = area.y + u16::from(!small);
    heading(buf, row(a, y), app, &look);
    gauge(buf, row(a, y + 1), app, &look);
    let top = y + if small { 2 } else { 3 };
    let high = if area.height < 16 { 0 } else if small { (area.height / 4).clamp(3, 9) } else { (area.height / 4).clamp(9, 20) };
    map(buf, Rect { y: top, height: high, ..a }, app, &look);
    let top = top + high + u16::from(!small);
    list(buf, Rect { y: top, height: list_end.saturating_sub(top).max(1), ..a }, app, &look);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_are_as_large_as_their_share() {
        let sizes = [24.0, 18.0, 4.0, 3.0, 3.0, 2.0, 1.0, 0.5];
        let v = cut(&sizes, 140.0, 23.0);
        let all: f64 = sizes.iter().sum();
        for (r, s) in v.iter().zip(sizes) {
            assert!((r[2] * r[3] / (140.0 * 23.0) - s / all).abs() < 1e-6);
            assert!(r[0] > -1e-6 && r[1] > -1e-6 && r[0] + r[2] < 140.001 && r[1] + r[3] < 23.001, "{r:?}");
        }
    }

    #[test]
    fn small_changes_are_not_shown() {
        assert_eq!(signed(5 << 20), None);
        assert_eq!(signed(1 << 30).unwrap(), "+1.0 GB");
        assert_eq!(signed(-(300 << 20)).unwrap(), "−300 MB");
    }
}
