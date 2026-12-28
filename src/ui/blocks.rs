//! The main screen's blocks. Each one fills to its current level like a tank, and
//! the recent past shows as a fainter shape. Drawn in half characters.
use super::app::{App, Hit, Lead};
use super::graph;
use super::theme::Tones;
use crate::model::*;
use crate::util::{bytes, clock, rate, shorten};
use ratatui::buffer::{Buffer, Cell};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};

/// From here on, memory and disks count as nearly full.
pub const FULL: f32 = 90.0;

type Glyph = [&'static str; 10];

const DIGITS: [Glyph; 10] = [
    [".######.", "########", "##....##", "##....##", "##....##", "##....##", "##....##", "##....##", "########", ".######."],
    ["...##...", "..###...", ".####...", "...##...", "...##...", "...##...", "...##...", "...##...", ".######.", ".######."],
    [".######.", "########", "##....##", "......##", ".....###", "...####.", ".####...", "###.....", "########", "########"],
    [".######.", "########", "##....##", "......##", "..#####.", "..#####.", "......##", "##....##", "########", ".######."],
    ["##....##", "##....##", "##....##", "##....##", "########", "########", "......##", "......##", "......##", "......##"],
    ["########", "########", "##......", "##......", "#######.", "########", "......##", "##....##", "########", ".######."],
    [".######.", "########", "##......", "##......", "#######.", "########", "##....##", "##....##", "########", ".######."],
    ["########", "########", "......##", ".....###", ".....##.", "....###.", "....##..", "...###..", "...##...", "...##..."],
    [".######.", "########", "##....##", "##....##", ".######.", ".######.", "##....##", "##....##", "########", ".######."],
    [".######.", "########", "##....##", "##....##", "########", ".#######", "......##", "......##", "########", ".######."],
];
/// Narrow shapes for 100, so it takes no more room than two digits.
const NARROW: [Glyph; 2] = [
    ["..##", ".###", "####", "..##", "..##", "..##", "..##", "..##", "..##", "..##"],
    [".####.", "######", "##..##", "##..##", "##..##", "##..##", "##..##", "##..##", "######", ".####."],
];
const UNKNOWN: Glyph = ["........", "........", "........", "........", "########", "########", "........", "........", "........", "........"];

fn halves(c: &Cell) -> (Color, Color) {
    match c.symbol() {
        "▀" => (c.fg, c.bg),
        "▄" => (c.bg, c.fg),
        _ => (c.bg, c.bg),
    }
}

/// Paints half a character. `y2` counts halves from the top of the screen.
fn px(buf: &mut Buffer, x: u16, y2: u16, color: Color) {
    let Some(c) = buf.cell_mut((x, y2 / 2)) else { return };
    let (mut a, mut b) = halves(c);
    if y2.is_multiple_of(2) { a = color } else { b = color }
    // The terminal's own background can't be used as a text colour, so it must be the back half.
    let (s, f, g) = if a == b { (" ", Color::Reset, a) } else if a == Color::Reset { ("▄", b, a) } else { ("▀", a, b) };
    c.set_symbol(s).set_fg(f).set_bg(g);
}

struct Tank {
    bottom: u16,
    level: u16,
    tones: Tones,
}

impl Tank {
    /// Text colour for a half character at this height.
    fn at(&self, y2: u16) -> Color {
        if self.bottom * 2 - 1 - y2 < self.level { self.tones.inside } else { self.tones.outside }
    }
    fn on(&self, back: Color) -> Color {
        if back == self.tones.fill || back == self.tones.dip { self.tones.inside } else { self.tones.outside }
    }
    /// Text on the tank, coloured by what is behind each letter.
    fn put(&self, buf: &mut Buffer, x: u16, y: u16, w: u16, s: &str, bold: bool) {
        let m = if bold { Modifier::BOLD } else { Modifier::empty() };
        let (end, _) = buf.set_stringn(x, y, s, w as usize, Style::new().add_modifier(m));
        for x in x..end {
            let back = buf[(x, y)].bg;
            buf[(x, y)].set_fg(self.on(back));
        }
    }
    /// The same, ending before `x`.
    fn right(&self, buf: &mut Buffer, x: u16, y: u16, w: u16, s: &str, bold: bool) {
        let n = (s.chars().count() as u16).min(w);
        self.put(buf, x - n, y, n, s, bold);
    }
}

/// Fills `r` to `v` percent. On rows that hold text, edges move to a whole row, so no
/// letter ends up with a box behind it.
fn tank(buf: &mut Buffer, r: Rect, v: f32, past: &[Option<f32>], tones: Tones, text: &[u16]) -> Tank {
    let h = r.height;
    let level = |p: f32| {
        let exact = p.clamp(0.0, 100.0) / 100.0 * (h * 2) as f32;
        let n = exact.round() as u16;
        if n % 2 == 1 && text.contains(&(h - 1 - n / 2)) { (exact / 2.0).round() as u16 * 2 } else { n }
    };
    let now = level(v);
    for i in 0..r.width {
        let then = past.get(i as usize).copied().flatten().map_or(now, level);
        for j in 0..h * 2 {
            let c = match (j < now, j < then) {
                (true, true) => tones.fill,
                (true, false) => tones.dip,
                (false, true) => tones.past,
                (false, false) => tones.empty,
            };
            px(buf, r.x + i, r.bottom() * 2 - 1 - j, c);
        }
    }
    Tank { bottom: r.bottom(), level: now, tones }
}

/// A large number, `k` times normal size. Returns where it ends.
fn number(buf: &mut Buffer, mut x: u16, y: u16, k: u16, v: Option<f32>, t: &Tank) -> u16 {
    let glyphs: Vec<&Glyph> = match v.map(|v| v.round().clamp(0.0, 100.0) as usize) {
        None => vec![&UNKNOWN],
        Some(100) => vec![&NARROW[0], &NARROW[1], &NARROW[1]],
        Some(v) if v > 9 => vec![&DIGITS[v / 10], &DIGITS[v % 10]],
        Some(v) => vec![&DIGITS[v]],
    };
    for g in glyphs {
        for (row, line) in g.iter().enumerate() {
            for (col, _) in line.bytes().enumerate().filter(|(_, b)| *b == b'#') {
                for (a, b) in (0..k).flat_map(|a| (0..k).map(move |b| (a, b))) {
                    let y2 = y * 2 + row as u16 * k + b;
                    px(buf, x + col as u16 * k + a, y2, t.at(y2));
                }
            }
        }
        x += (g[0].len() as u16 + 1) * k;
    }
    x
}

/// Memory of a card, shown as a slim tank beside its block.
struct Side {
    percent: f32,
    used: String,
    total: String,
}

struct Part {
    lead: Lead,
    /// The key that makes it the big block.
    no: usize,
    name: String,
    short: String,
    value: Option<f32>,
    fill: Color,
    /// Nearly full, so it stays bright even when small.
    hot: bool,
    /// Takes the place of the time span, e.g. when a card has slowed down.
    note: Option<String>,
    side: Option<Side>,
    brief: Vec<String>,
    facts: Vec<(String, String)>,
}

/// `22.6 of 24.0 GB`, without repeating the unit.
pub fn of(used: u64, total: u64) -> String {
    let (a, b) = (bytes(used), bytes(total).replace(".0 ", " "));
    match (a.split_once(' '), b.split_once(' ')) {
        (Some((n, u)), Some((_, v))) if u == v => format!("{n} of {b}"),
        _ => format!("{a} of {b}"),
    }
}

/// `of 24` below `22.6 GB`. The unit is only given when it differs.
fn of_total(used: u64, total: u64) -> String {
    let (a, b) = (bytes(used), bytes(total).replace(".0 ", " "));
    match (a.split_once(' '), b.split_once(' ')) {
        (Some((_, u)), Some((n, v))) if u == v => format!("of {n}"),
        _ => format!("of {b}"),
    }
}

/// The part of a card's name that tells it apart: `4090`, `A4000`, `H100`.
fn model(name: &str) -> &str {
    name.split([' ', '-']).find(|w| w.bytes().any(|b| b.is_ascii_digit())).unwrap_or(name)
}

/// `GeForce RTX 4090` is known as `RTX 4090`; a code name in brackets says little here.
pub fn card_name(g: &Gpu) -> String {
    let n = g.name.split(" (").next().unwrap_or_default();
    let n = n.trim_start_matches("NVIDIA ").trim_start_matches("GeForce ");
    n.strip_prefix("Radeon RX").map_or(n.to_string(), |r| format!("RX{r}"))
}

fn thousands(n: u32) -> String {
    if n >= 1000 { format!("{},{:03}", n / 1000, n % 1000) } else { n.to_string() }
}

pub fn fill_of(app: &App, lead: Lead) -> Color {
    let f = app.theme.fill;
    match lead {
        Lead::Cpu => f.cpu,
        Lead::Mem => f.mem,
        Lead::Gpu(i) => f.gpus[i % f.gpus.len()],
        Lead::Disk => f.disk,
    }
}

fn part(app: &App, s: &Snapshot, lead: Lead, no: usize) -> Part {
    let fact = |k: &str, v: Option<String>| v.map(|v| (k.to_string(), v));
    let degrees = |c: Option<f32>| c.map(|c| app.degrees(c));
    let mut p = Part { lead, no, name: String::new(), short: String::new(), value: lead.reading(s), fill: fill_of(app, lead), hot: false, note: None, side: None, brief: Vec::new(), facts: Vec::new() };
    match lead {
        Lead::Cpu => {
            let c = &s.cpu;
            p.name = "Processor".into();
            p.short = "CPU".into();
            p.brief = degrees(c.temp_c).into_iter().chain([format!("load {:.2}", c.load[0])]).collect();
            p.facts = [
                fact("Temperature", degrees(c.temp_c)),
                fact("Speed", (c.freq_mhz > 0).then(|| format!("{:.1} GHz", c.freq_mhz as f32 / 1000.0))),
                fact("Power", c.power_w.map(|w| format!("{w:.0} W"))),
                fact("Load", Some(format!("{:.2}  {:.2}  {:.2}", c.load[0], c.load[1], c.load[2]))),
                fact("Threads", (!c.cores.is_empty()).then(|| c.cores.len().to_string())),
            ].into_iter().flatten().collect();
        }
        Lead::Mem => {
            let m = &s.mem;
            p.name = "Memory".into();
            p.short = "Mem".into();
            p.hot = m.percent() >= FULL;
            p.brief = vec![bytes(m.used), format!("of {}", bytes(m.total))];
            p.facts = [fact("In use", Some(of(m.used, m.total))), fact("Available", Some(bytes(m.available))), fact("Swap", (m.swap_total > 0).then(|| of(m.swap_used, m.swap_total)))].into_iter().flatten().collect();
        }
        Lead::Gpu(i) => {
            let Some(g) = s.gpus.get(i) else { return p };
            p.name = card_name(g);
            p.short = if g.mem_total.is_some() || p.name.starts_with("Apple") { model(&p.name).into() } else { "GPU".into() };
            p.note = g.throttle.as_ref().map(|t| format!("slowed: {t}"));
            let shared = g.mem_used.filter(|_| g.mem_total.is_none());
            p.brief = [degrees(g.temp_c), shared.map(bytes), shared.map(|_| "shared".into())].into_iter().flatten().take(2).collect();
            p.facts = [
                fact("Temperature", degrees(g.temp_c)),
                fact("Memory", shared.map(|m| format!("{}, shared", bytes(m)))),
                fact("Power", g.power_w.map(|w| g.power_limit_w.map_or(format!("{w:.0} W"), |l| format!("{w:.0} of {l:.0} W")))),
                fact("Clock", g.clock_mhz.filter(|c| *c > 0).map(|c| format!("{} MHz", thousands(c)))),
                fact("Fan", g.fan_percent.map(|f| format!("{f:.0}%"))),
                fact("Video", g.decode_percent.filter(|_| g.fan_percent.is_none()).map(|v| format!("{v:.0}%"))),
            ].into_iter().flatten().collect();
            if let (Some(u), Some(t), Some(percent)) = (g.mem_used, g.mem_total, g.mem_percent()) {
                p.side = Some(Side { percent, used: bytes(u), total: of_total(u, t) });
            }
        }
        Lead::Disk => {
            let Some(d) = s.fullest() else { return p };
            p.name = format!("Disk {}", d.mount);
            p.short = "Disk".into();
            p.hot = d.percent() >= FULL;
            let free = d.total.saturating_sub(d.used);
            p.brief = vec![bytes(free), "free".into()];
            let (r, w) = s.disks.iter().fold((0, 0), |a, d| (a.0 + d.read_bps, a.1 + d.write_bps));
            p.facts = vec![("Free".into(), of(free, d.total)), ("Reading".into(), rate(r)), ("Writing".into(), rate(w))];
            p.facts.extend(s.disks.iter().filter(|o| o.mount != d.mount).take(2).map(|o| (o.mount.to_string(), format!("{:.0}% full", o.percent()))));
        }
    }
    if p.hot {
        p.fill = app.theme.fill.bad;
    }
    p
}

/// Which blocks to show, at most `max`. Extra cards go first; the big block always stays.
fn parts(app: &App, max: usize) -> Vec<Part> {
    let blank = app.shown.is_blank();
    let s = if blank { app.live.clone() } else { app.shown.clone() };
    let big = app.lead();
    let mut order: Vec<(usize, Lead)> = app.order().into_iter().enumerate().collect();
    while order.len() > max.max(1) {
        let extra = order.iter().rposition(|(_, l)| matches!(l, Lead::Gpu(_)) && *l != big).or_else(|| order.iter().rposition(|(_, l)| *l != big));
        order.remove(extra.unwrap_or(0));
    }
    let mut v: Vec<Part> = order.into_iter().map(|(i, l)| part(app, &s, l, i + 1)).collect();
    if blank {
        // Names are still right, but there are no figures for this moment.
        for p in &mut v {
            *p = Part { lead: p.lead, no: p.no, name: std::mem::take(&mut p.name), short: std::mem::take(&mut p.short), value: None, fill: fill_of(app, p.lead), hot: false, note: None, side: None, brief: Vec::new(), facts: Vec::new() };
        }
    }
    v
}

fn side(buf: &mut Buffer, r: Rect, app: &App, p: &Part, strong: bool) {
    let Some(m) = &p.side else { return };
    let tones = if m.percent >= FULL { app.theme.tones(app.theme.fill.bad, true) } else { app.theme.tones(p.fill, strong) };
    let percent = format!("{:.0}%", m.percent);
    let lines: Vec<(u16, &str, bool)> = if strong { vec![(6, "memory", false), (5, &percent, true), (3, &m.used, false), (2, &m.total, false)] } else { vec![(3, "mem", false), (2, &percent, true)] };
    let rows: Vec<u16> = lines.iter().map(|l| r.height - l.0).collect();
    let t = tank(buf, r, m.percent, &[], tones, &rows);
    for (up, s, bold) in lines {
        let n = (s.chars().count() as u16).min(r.width);
        t.put(buf, r.x + (r.width - n).div_ceil(2), r.bottom() - up, n, s, bold);
    }
}

/// A block with a large number at its foot.
fn block(buf: &mut Buffer, full: Rect, app: &mut App, p: &Part, big: bool) {
    app.hits.push((full, Hit::Block(p.lead)));
    let mut r = full;
    let side_w = if full.height >= 19 { 9 } else if full.height > 10 { 7 } else { 6 };
    if p.side.is_some() {
        r.width -= side_w + 1;
    }
    let (w, h) = (r.width, r.height);
    let k = if h >= 19 && w >= 62 { 2 } else { 1 };
    let margin = if k == 2 { 3 } else { 2 };
    let tall = 5 * k;
    // Facts go beside the number when there is room, otherwise one goes below it.
    let beside = w >= 18 * k + margin + 23 && (big || w >= 60);
    let foot = !beside && h >= 11;
    let top = h - tall - if foot { 3 } else if h >= 11 { 2 } else { 1 };
    let last = h - if k == 2 { 3 } else { 2 };
    let facts = if beside { &p.facts[..p.facts.len().min((last as usize).saturating_sub(4) / 2 + 1)] } else { &[] };
    let first = last + 2 - 2 * facts.len() as u16;
    let brief: Vec<(u16, &String)> = if beside { Vec::new() } else { p.brief.iter().enumerate().map(|(i, b)| (top + if p.brief.len() > 1 { 2 } else { 4 } + 2 * i as u16, b)).collect() };
    let cores = p.lead == Lead::Cpu && k == 2 && top >= 8 && !app.shown.cpu.cores.is_empty();

    let mut text = vec![1, top];
    text.extend(brief.iter().map(|b| b.0));
    text.extend((0..facts.len() as u16).map(|i| first + 2 * i));
    if cores {
        text.extend([3, 5, 6]);
    }
    if foot {
        text.push(h - 2);
    }
    let (past, span) = app.recent(w as usize, |s| p.lead.reading(s));
    let t = tank(buf, r, p.value.unwrap_or(0.0), &past, app.theme.tones(p.fill, big || p.hot), &text);

    let (x, right, inner) = (r.x + margin, r.right() - 2, w - margin - 2);
    let mut label = p.no.to_string();
    if big {
        let when = p.note.clone().unwrap_or_else(|| match app.view {
            Some(_) => format!("up to {}", clock(app.shown.ts, "%H:%M")),
            None if span < 90_000 => format!("last {} seconds", span / 1000),
            None => format!("last {} minutes", (span + 30_000) / 60_000),
        });
        let long = format!("{when}   {label}");
        if p.name.chars().count() + long.chars().count() + 2 <= inner as usize {
            label = long;
        }
    }
    let n = (label.chars().count() as u16).min(inner);
    t.right(buf, right, r.y + 1, n, &label, false);
    let name_w = inner.saturating_sub(n + 1);
    t.put(buf, x, r.y + 1, name_w, &shorten(&p.name, name_w as usize), true);

    let end = number(buf, x, r.y + top, k, p.value, &t);
    if p.value.is_some() {
        t.put(buf, end, r.y + top, right.saturating_sub(end), "%", true);
    }
    let room = right.saturating_sub(end + 1);
    for (row, s) in &brief {
        t.right(buf, right, r.y + row, room, s, false);
    }
    let col = room.min(23);
    let fact = |buf: &mut Buffer, x: u16, y: u16, w: u16, (k, v): &(String, String)| {
        let n = (v.chars().count() as u16).min(w);
        t.right(buf, x + w, y, n, v, true);
        let left = w.saturating_sub(n + 1);
        t.put(buf, x, y, left, &shorten(k, left as usize), false);
    };
    for (i, f) in facts.iter().enumerate() {
        fact(buf, right - col, r.y + first + 2 * i as u16, col, f);
    }
    if foot {
        // The first fact is usually beside the number already.
        let i = if p.lead == Lead::Mem { 2 } else { 1 };
        if let Some(f) = p.facts.get(i).or(p.facts.last()) {
            fact(buf, x, r.bottom() - 2, inner, f);
        }
    }
    if cores {
        t.put(buf, x, r.y + 3, inner, "each thread", false);
        threads(buf, Rect { x, y: r.y + 5, width: inner, height: 2 }, &app.shown.cpu.cores, &t);
    }
    if p.side.is_some() {
        side(buf, Rect { x: r.right() + 1, width: side_w, ..full }, app, p, k == 2);
    }
}

/// One bar per thread. With more threads than room, each bar is the busiest of a few.
fn threads(buf: &mut Buffer, r: Rect, cores: &[f32], t: &Tank) {
    let gap = if cores.len() * 2 <= r.width as usize + 1 { 2 } else { 1 };
    let each = cores.len().div_ceil(r.width as usize / gap).max(1);
    for (i, c) in cores.chunks(each).enumerate() {
        let v = c.iter().copied().fold(0.0, f32::max);
        let eighths = ((v / 100.0 * (r.height * 8) as f32).round() as u16).max(1);
        for up in 0..r.height {
            let e = eighths.saturating_sub(up * 8).min(8);
            if e > 0 {
                t.put(buf, r.x + (i * gap) as u16, r.bottom() - 1 - up, 1, graph::BARS[e as usize], false);
            }
        }
    }
}

/// A small tile: name, percent and one more line.
fn tile(buf: &mut Buffer, full: Rect, app: &mut App, p: &Part, strong: bool) {
    app.hits.push((full, Hit::Block(p.lead)));
    let mut r = full;
    let beside = p.side.is_some() && full.width >= 16;
    if beside {
        r.width -= 6;
    }
    let (w, h) = (r.width, r.height);
    let first = h - 3 - u16::from(h > 3);
    let (past, _) = app.recent(w as usize, |s| p.lead.reading(s));
    let t = tank(buf, r, p.value.unwrap_or(0.0), &past, app.theme.tones(p.fill, strong || p.hot), &[first, first + 1, first + 2]);
    let inner = w.saturating_sub(2);
    let (x, y) = (r.x + 1, r.y + first);
    let no = p.no.to_string();
    let name_w = inner.saturating_sub(no.len() as u16 + 1);
    t.right(buf, r.right() - 1, y, 2, &no, false);
    let name = if p.name.chars().count() as u16 <= name_w { &p.name } else { &p.short };
    t.put(buf, x, y, name_w, &shorten(name, name_w as usize), true);
    t.put(buf, x, y + 1, inner, &p.value.map_or("–".into(), |v| format!("{v:.0}%")), true);
    // As much as fits: everything, or only the first figure.
    let sep = if p.lead == Lead::Cpu { "  " } else { " " };
    let line = match &p.side {
        Some(m) if !beside => format!("{:.0}% mem", m.percent),
        _ => {
            let all = p.brief.join(sep);
            if all.chars().count() as u16 <= inner { all } else { p.brief.first().cloned().unwrap_or_default() }
        }
    };
    t.put(buf, x, y + 2, w - 1, &line, false);
    if beside {
        side(buf, Rect { x: r.right() + 1, width: 5, ..full }, app, p, false);
    }
}

/// Splits `n` cells into `k` parts with `gap` between them; earlier parts get the spare cells.
fn split(n: u16, k: u16, gap: u16) -> Vec<(u16, u16)> {
    let free = n.saturating_sub(gap * (k - 1));
    let mut at = 0;
    (0..k).map(|i| {
        let len = free / k + u16::from(i < free % k);
        let r = (at, len);
        at += len + gap;
        r
    }).collect()
}

/// One big block on the left and the others beside it.
pub fn draw(buf: &mut Buffer, a: Rect, app: &mut App, lead_w: u16) {
    let v = parts(app, 13);
    let big = app.lead();
    let Some(lead) = v.iter().find(|p| p.lead == big) else { return };
    let rest: Vec<&Part> = v.iter().filter(|p| p.lead != big).collect();
    let lead_w = if rest.is_empty() { a.width } else { lead_w };
    block(buf, Rect { width: lead_w, ..a }, app, lead, true);
    if rest.is_empty() {
        return;
    }
    let area = Rect { x: a.x + lead_w + 1, width: a.width - lead_w - 1, ..a };
    let rows_for = |cols: usize| rest.len().div_ceil(cols) as u16;
    let mut cols = if rest.len() <= 2 { 1 } else { 2 };
    while rows_for(cols) * 4 > a.height + 1 && cols < 4 {
        cols += 1;
    }
    let rows = rows_for(cols);
    let gap = u16::from(rows * 4 <= a.height + 1);
    let mut heights = split(a.height, rows, gap);
    // Spare rows go to the lower tiles, nearest the list.
    let lens: Vec<u16> = heights.iter().rev().map(|h| h.1).collect();
    let mut at = 0;
    for (h, len) in heights.iter_mut().zip(lens) {
        *h = (at, len);
        at += len + gap;
    }
    for ((y, h), row) in heights.into_iter().zip(rest.chunks(cols)) {
        if h < 3 {
            break;
        }
        for ((x, w), p) in split(area.width, row.len() as u16, 1).into_iter().zip(row) {
            let r = Rect { x: area.x + x, y: a.y + y, width: w, height: h };
            if h >= 9 && w >= 32 { block(buf, r, app, p, false) } else { tile(buf, r, app, p, false) }
        }
    }
}

/// Every block as a tile in one row, for small windows.
pub fn strip(buf: &mut Buffer, a: Rect, app: &mut App) {
    let v = parts(app, (a.width as usize + 1) / 10);
    let big = app.lead();
    for ((x, w), p) in split(a.width, v.len() as u16, 1).into_iter().zip(&v) {
        tile(buf, Rect { x: a.x + x, width: w, ..a }, app, p, p.lead == big);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hundred_is_no_wider_than_two_digits() {
        let r = Rect::new(0, 0, 60, 10);
        let t = Tank { bottom: 10, level: 20, tones: super::super::theme::pick("dark").tones(Color::Red, true) };
        let mut b = Buffer::empty(r);
        let two = number(&mut b, 0, 0, 2, Some(88.0), &t);
        let hundred = number(&mut b, 0, 0, 2, Some(100.0), &t);
        assert!(hundred <= two + 2, "{hundred} {two}");
    }

    #[test]
    fn fills_from_the_bottom() {
        let r = Rect::new(0, 0, 4, 10);
        let mut b = Buffer::empty(r);
        let tones = super::super::theme::pick("dark").tones(Color::Rgb(200, 100, 0), true);
        let t = tank(&mut b, r, 45.0, &[], tones, &[]);
        // 45% of 20 halves is 9, so the fifth row from the bottom is split.
        assert_eq!((b[(0, 9)].bg, b[(0, 0)].bg), (tones.fill, tones.empty));
        assert_eq!((b[(0, 5)].symbol(), b[(0, 5)].bg), ("▀", tones.fill));
        assert_eq!((t.at(19), t.at(0)), (tones.inside, tones.outside));
        // With text on that row the edge moves off it.
        tank(&mut b, r, 45.0, &[], tones, &[5]);
        assert_eq!(b[(0, 5)].symbol(), " ");
    }

    #[test]
    fn names_and_amounts_are_short() {
        let g = |n: &str| card_name(&Gpu { name: n.into(), ..Default::default() });
        assert_eq!([g("GeForce RTX 4090"), g("Radeon RX 7900 XTX"), g("Intel Graphics (Arrow Lake-P)"), g("RTX A4000")], ["RTX 4090", "RX 7900 XTX", "Intel Graphics", "RTX A4000"]);
        assert_eq!(of(59 << 30, 128 << 30), "59.0 of 128 GB");
        assert_eq!(of(200 << 20, 8 << 30), "200 MB of 8 GB");
        assert_eq!(thousands(2228), "2,228");
        assert_eq!((of_total(23 << 30, 24 << 30), of_total(300 << 20, 8 << 30)), ("of 24".into(), "of 8 GB".into()));
        assert_eq!(["RTX A4000", "H100 PCIe", "A100-SXM4-80GB", "Apple M4 Max", "TITAN V"].map(model), ["A4000", "H100", "A100", "M4", "TITAN V"]);
    }

    #[test]
    fn splits_without_losing_cells() {
        assert_eq!(split(36, 2, 1), [(0, 18), (19, 17)]);
        assert_eq!(split(71, 1, 1), [(0, 71)]);
    }
}
