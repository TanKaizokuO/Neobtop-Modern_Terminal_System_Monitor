//! Windows over the screen: the menu with its search, the settings, and one program in detail.
use super::app::{App, Focus, Hit, Lead, ListMode, Popup, Row, Target};
use super::draw::{bold, fg, put, right, row, since, summary};
use super::graph::BARS;
use super::theme::{self, mix};
use super::who::{self, Fig};
use crate::alerts::Notifier;
use crate::collect::inspect::{self, Facts, Reach};
use crate::config::{self, Config};
use crate::identity::{self, Role};
use crate::model::*;
use crate::pieces;
use crate::util::{bytes, rate, shorten};
use crossterm::event::{KeyCode, KeyEvent};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::widgets::{Block, BorderType, Clear, Widget};
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::Ordering;

// ---- the window itself ----

/// Fades what is behind and clears a window in the middle. Gives back the room inside.
pub fn open(buf: &mut Buffer, area: Rect, app: &mut App, w: u16, h: u16, title: &str) -> Rect {
    let t = app.theme;
    let (w, h) = (w.min(area.width - 2), h.min(area.height - 1));
    let r = Rect { x: area.x + (area.width - w) / 2, y: area.y + (area.height - h) / 2, width: w, height: h };
    let plain = t.ground == Color::Reset;
    if !plain {
        for c in &mut buf.content {
            (c.fg, c.bg) = (mix(c.fg, t.ground, 0.62), mix(c.bg, t.ground, 0.62));
        }
    }
    Clear.render(r, buf);
    buf.set_style(r, Style::new().bg(t.panel).fg(t.text));
    if plain {
        Block::bordered().border_type(BorderType::Rounded).border_style(fg(t.dim)).render(r, buf);
    } else {
        put(buf, r.x, r.y, r.width, &"▀".repeat(r.width as usize), fg(mix(t.mem, t.panel, 0.25)));
    }
    let inside = Rect { x: r.x + 3, y: r.y + 1, width: r.width.saturating_sub(6), height: r.height.saturating_sub(2) };
    put(buf, inside.x, inside.y, inside.width, title, bold(t.text));
    // Only the window can be clicked while it is open.
    app.hits = vec![(r, Hit::Window)];
    inside
}

fn keys(buf: &mut Buffer, a: Rect, app: &App, list: &[(&str, &str)]) {
    let mut x = a.x;
    for (k, l) in list {
        let n = k.chars().count() as u16;
        put(buf, x, a.y, a.right().saturating_sub(x), k, bold(app.theme.text));
        put(buf, x + n + 1, a.y, a.right().saturating_sub(x + n + 1), l, fg(app.theme.dim));
        x += n + l.chars().count() as u16 + 4;
    }
}

/// Says how many lines are further down.
fn below(buf: &mut Buffer, a: Rect, app: &App, n: usize) {
    if n > 0 {
        put(buf, a.x, a.y, a.width, &format!("and {n} more"), fg(app.theme.dim));
    }
}

/// Marks the chosen line.
pub fn mark(buf: &mut Buffer, a: Rect, app: &App) -> Color {
    let t = app.theme;
    let line = Rect { x: a.x - 1, width: a.width + 2, ..a };
    if t.ground == Color::Reset {
        buf.set_style(line, Style::new().bg(t.select).fg(Color::White));
        return Color::White;
    }
    buf.set_style(line, Style::new().bg(mix(t.mem, t.panel, if matches!(t.ground, Color::Rgb(r, ..) if r > 128) { 0.78 } else { 0.66 })));
    mix(t.text, t.dim, 0.3)
}

// ---- menu ----

#[derive(Clone, Debug)]
pub enum Go {
    View(Focus),
    Grew,
    Press(char),
    Processes,
    Settings,
    Keys,
    Tour,
    /// An app in the memory view.
    App(String),
}

pub struct Entry {
    pub name: String,
    pub what: String,
    pub key: &'static str,
    pub go: Go,
}

impl App {
    pub fn entries(&self, text: &str) -> Vec<Entry> {
        let e = |name: &str, what: &str, key, go| Entry { name: name.into(), what: what.into(), key, go };
        let mut v = vec![
            e("Memory", "who holds it", "m", Go::View(Focus::Memory)),
            e("Processor", "who uses it", "c", Go::View(Focus::Cpu)),
            e("GPU", "who uses it", "g", Go::View(Focus::Gpu)),
            e("What grew", "memory now and before", "w", Go::Grew),
            e("Network", "traffic of each connection", "n", Go::View(Focus::Network)),
            e("Disks", "free space, and a scan of what fills it", "d", Go::View(Focus::Disk)),
            e("Containers", "start, stop and watch them", "o", Go::View(Focus::Containers)),
            e("Services", "what runs in the background", "s", Go::View(Focus::Services)),
            e("Alerts", "limits, and what passed them", "a", Go::View(Focus::Alerts)),
            e("Search programs", "by name, project, command or user", "/", Go::Press('/')),
            e("Every process", "one line for each, or as a tree", "v", Go::Processes),
            e("Threads", "each one's use, speed and load", "C", Go::View(Focus::Threads)),
            e("Cards", "power, clocks, fan and temperature", "G", Go::View(Focus::Cards)),
            e("Last spike", "jump back to the last busy moment", "[", Go::Press('[')),
        ];
        if self.view.is_some() {
            v.push(e("Back to now", "stop looking back", "L", Go::Press('L')));
        }
        if self.focus != Focus::Overview {
            v.push(e("Main screen", "the blocks and the list", "", Go::View(Focus::Overview)));
        }
        v.extend([e("Settings", "first screen, colours, history, alerts", ",", Go::Settings), e("Tour", "the main keys in six short steps", "", Go::Tour), e("All keys", "", "?", Go::Keys), e("Quit", "", "q", Go::Press('q'))]);
        let q = text.trim().to_lowercase();
        if q.is_empty() {
            return v;
        }
        v.retain(|e| format!("{} {}", e.name, e.what).to_lowercase().contains(&q));
        let s = &self.shown;
        let mut apps = pieces::tree(s, None, self.cfg.memory.helpers != "alone");
        apps.retain(|p| p.name.to_lowercase().contains(&q));
        apps.sort_by_key(|p| std::cmp::Reverse(p.mem));
        v.extend(apps.into_iter().take(12).map(|p| Entry { name: p.name.to_string(), what: format!("{}, {}", bytes(p.mem), who::why(&p, Fig::Mem, &s.procs, 46)), key: "", go: Go::App(p.key) }));
        v
    }

    pub fn open_search(&mut self) {
        self.popup = Some(Popup::Search { text: String::new(), at: 0 });
    }

    pub fn choose(&mut self, go: Go) {
        self.popup = None;
        match go {
            Go::View(f) => self.go(f),
            Go::Grew => {
                self.who.grew = false;
                self.toggle_grew();
            }
            Go::Press(c) => {
                if c == '/' && matches!(self.focus, Focus::Network | Focus::Alerts | Focus::Threads | Focus::Cards) {
                    self.go(Focus::Overview);
                }
                self.on_key(KeyEvent::from(KeyCode::Char(c)));
            }
            Go::Processes => {
                self.go(Focus::Overview);
                self.mode = ListMode::Flat;
                self.to_top();
            }
            Go::Settings => self.popup = Some(Popup::Settings { at: 0 }),
            Go::Keys => self.popup = Some(Popup::Help),
            Go::Tour => self.start_tour(),
            Go::App(key) => {
                self.go(Focus::Memory);
                if self.who.tree.iter().any(|p| p.key == key && !p.kids.is_empty()) {
                    self.who.path = vec![key];
                    self.to_top();
                } else {
                    self.select_piece(&key);
                }
            }
        }
    }

    /// Keys while the menu is open.
    pub fn search_key(&mut self, code: KeyCode, mut text: String, mut at: usize) {
        let n = self.entries(&text).len().max(1);
        match code {
            KeyCode::Esc if text.is_empty() => return,
            KeyCode::Esc => (text, at) = (String::new(), 0),
            KeyCode::Up => at = (at + n - 1) % n,
            KeyCode::Down | KeyCode::Tab => at = (at + 1) % n,
            KeyCode::Enter => {
                if let Some(e) = self.entries(&text).into_iter().nth(at) {
                    return self.choose(e.go);
                }
            }
            KeyCode::Backspace => {
                text.pop();
                at = 0;
            }
            KeyCode::Char(c) if text.chars().count() < 40 => {
                text.push(c);
                at = 0;
            }
            _ => {}
        }
        self.popup = Some(Popup::Search { text, at });
    }
}

pub fn search(buf: &mut Buffer, area: Rect, app: &mut App, text: &str, at: usize) {
    let t = app.theme;
    let small = area.width < 100 || area.height < 32;
    let list = app.entries(text);
    let a = open(buf, area, app, if small { 70 } else { 78 }, if small { 21 } else { 26 }, "What do you want to see or do?");
    let field = Rect { x: a.x - 1, width: a.width + 2, ..row(a, a.y + 2) };
    buf.set_style(field, Style::new().bg(if t.ground == Color::Reset { t.panel } else { mix(t.dim, t.panel, 0.88) }));
    put(buf, a.x, a.y + 2, a.width, text, bold(t.text));
    let x = a.x + text.chars().count() as u16;
    put(buf, x, a.y + 2, a.right().saturating_sub(x), "▏", fg(t.mem));
    if text.is_empty() {
        put(buf, x + 1, a.y + 2, a.width.saturating_sub(1), "type to search, for example \"grew\" or \"firefox\"", fg(t.dim));
    }
    let room = a.height.saturating_sub(6) as usize;
    let off = (at + 2).saturating_sub(room).min(list.len().saturating_sub(room));
    for (i, e) in list.iter().enumerate().skip(off).take(room) {
        let r = row(a, a.y + 4 + (i - off) as u16);
        let dim = if i == at { mark(buf, r, app) } else { t.dim };
        put(buf, a.x, r.y, 18, &shorten(&e.name, 18), bold(t.text));
        let w = a.width.saturating_sub(23);
        put(buf, a.x + 20, r.y, w, &shorten(&e.what, w as usize), fg(dim));
        right(buf, a.x, r.y, a.width, e.key, fg(if i == at { t.text } else { dim }));
        app.hits.push((r, Hit::Pick(i)));
    }
    below(buf, row(a, a.bottom() - 2), app, list.len().saturating_sub(off + room));
    if list.is_empty() {
        put(buf, a.x, a.y + 4, a.width, "Nothing matches. Esc clears it.", fg(t.dim));
    }
    keys(buf, row(a, a.bottom() - 1), app, &[("↑ ↓", "choose"), ("Enter", "open"), ("Esc", if text.is_empty() { "close" } else { "clear" })]);
}

// ---- settings ----

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Val {
    S(&'static str),
    I(i64),
    B(bool),
}
use Val::{B, I, S};

pub struct Opt {
    /// The heading it comes below, on the first of each.
    group: &'static str,
    name: &'static str,
    pub key: &'static str,
    choices: &'static [(&'static str, Val)],
    pub why: &'static str,
}

const fn opt(group: &'static str, name: &'static str, key: &'static str, choices: &'static [(&'static str, Val)], why: &'static str) -> Opt {
    Opt { group, name, key, choices, why }
}

pub const OPTS: [Opt; 12] = [
    opt("Start", "First screen", "start", &[("Main screen", S("main")), ("Memory", S("memory")), ("What grew", S("grew")), ("Processor", S("processor")), ("GPU", S("gpu"))], "What you see when neotop opens."),
    opt("", "Big block", "big_block", &[("Automatic", S("auto")), ("Processor", S("processor")), ("Memory", S("memory")), ("Disk", S("disk"))], "Automatic is the busiest card with its own memory, or the processor."),
    opt("Look", "Colours", "theme", &[("Automatic", S("auto")), ("Dark", S("dark")), ("Light", S("light")), ("Terminal's own", S("terminal"))], "Automatic is dark, or the terminal's own if it can't show more."),
    opt("", "Temperature", "temperature", &[("°C", S("c")), ("°F", S("f"))], "How temperatures are written. Alert limits stay in °C."),
    opt("", "Update every", "refresh_ms", &[("0.5 s", I(500)), ("1 s", I(1000)), ("2 s", I(2000)), ("5 s", I(5000))], "Slower uses less power."),
    opt("Memory", "Helpers", "memory.helpers", &[("With the app that started them", S("with_app")), ("On their own", S("alone"))], "Whether what an app starts counts as part of it in the three views."),
    opt("", "Compare with", "memory.compare_minutes", &[("15 minutes ago", I(15)), ("An hour ago", I(60)), ("6 hours ago", I(360)), ("A day ago", I(1440))], "What \"What grew\" is measured against at first."),
    opt("History", "Keep for", "history.days", &[("1 day", I(1)), ("7 days", I(7)), ("30 days", I(30))], "Older recordings are deleted. Used from the next start."),
    opt("", "At most", "history.max_mb", &[("100 MB", I(100)), ("300 MB", I(300)), ("1 GB", I(1024))], "Then the oldest hours go. Used from the next start."),
    opt("", "Save full commands", "history.save_commands", &[("Yes", B(true)), ("No", B(false))], "Likely passwords are always hidden. Used from the next start."),
    opt("Safety and alerts", "Read-only", "read_only", &[("Off", B(false)), ("On", B(true))], "On hides everything that can end, pause or change a program."),
    opt("", "Desktop alerts", "alerts.desktop", &[("On", B(true)), ("Off", B(false))], "Shows a message when memory, a GPU or a disk is nearly full."),
];

fn get(c: &Config, key: &str) -> String {
    match key {
        "start" => c.start.clone(),
        "big_block" => c.big_block.clone(),
        "theme" => c.theme.clone(),
        "temperature" => c.temperature.clone(),
        "refresh_ms" => c.refresh_ms.to_string(),
        "memory.helpers" => c.memory.helpers.clone(),
        "memory.compare_minutes" => c.memory.compare_minutes.to_string(),
        "history.days" => c.history.days.to_string(),
        "history.max_mb" => c.history.max_mb.to_string(),
        "history.save_commands" => c.history.save_commands.to_string(),
        "read_only" => c.read_only.to_string(),
        "alerts.desktop" => c.alerts.desktop.to_string(),
        _ => unreachable!("no setting {key}"),
    }
}

fn set(c: &mut Config, key: &str, v: Val) {
    match (key, v) {
        ("start", S(v)) => c.start = v.into(),
        ("big_block", S(v)) => c.big_block = v.into(),
        ("theme", S(v)) => c.theme = v.into(),
        ("temperature", S(v)) => c.temperature = v.into(),
        ("refresh_ms", I(v)) => c.refresh_ms = v as u64,
        ("memory.helpers", S(v)) => c.memory.helpers = v.into(),
        ("memory.compare_minutes", I(v)) => c.memory.compare_minutes = v as u32,
        ("history.days", I(v)) => c.history.days = v as u32,
        ("history.max_mb", I(v)) => c.history.max_mb = v as u64,
        ("history.save_commands", B(v)) => c.history.save_commands = v,
        ("read_only", B(v)) => c.read_only = v,
        ("alerts.desktop", B(v)) => c.alerts.desktop = v,
        _ => unreachable!("no setting {key} = {v:?}"),
    }
}

impl Val {
    fn text(self) -> String {
        match self {
            S(s) => s.into(),
            I(i) => i.to_string(),
            B(b) => b.to_string(),
        }
    }
}

impl App {
    /// Its place among the choices. `None` for a value of the user's own.
    fn choice(&self, o: &Opt) -> Option<usize> {
        let now = get(&self.cfg, o.key);
        o.choices.iter().position(|c| c.1.text() == now)
    }

    pub fn change(&mut self, at: usize, step: isize) {
        let o = &OPTS[at];
        if o.key == "read_only" && self.cfg.locked {
            return self.say("Read-only was chosen when neotop was started", false);
        }
        let n = o.choices.len() as isize;
        let next = match self.choice(o) {
            Some(i) => (i as isize + step).rem_euclid(n) as usize,
            None => {
                // From a number between the choices, go to the nearest one that way.
                let own: i64 = get(&self.cfg, o.key).parse().unwrap_or(0);
                let above = o.choices.iter().position(|c| matches!(c.1, I(v) if v > own)).unwrap_or(0);
                if step > 0 { above } else { (above as isize - 1).rem_euclid(n) as usize }
            }
        };
        let v = o.choices[next].1;
        self.msg = None;
        set(&mut self.cfg, o.key, v);
        match o.key {
            "theme" => self.theme = theme::pick(&self.cfg.theme),
            "refresh_ms" => self.refresh_ms.store(self.cfg.refresh_ms, Ordering::Relaxed),
            "alerts.desktop" => self.notifier = Notifier::new(&self.cfg.alerts),
            _ => self.rebuild(),
        }
        let Some(file) = self.cfg.file.clone() else { return };
        let v = match v {
            S(s) => s.into(),
            I(i) => i.into(),
            B(b) => b.into(),
        };
        if let Err(e) = config::save(&file, o.key, v) {
            self.say(format!("Not saved: {e:#}"), true);
        }
    }

    pub fn settings_key(&mut self, code: KeyCode, at: usize) {
        let n = OPTS.len();
        let at = match code {
            KeyCode::Esc | KeyCode::Char(',' | 'q') => return,
            KeyCode::Up | KeyCode::Char('k') => (at + n - 1) % n,
            KeyCode::Down | KeyCode::Char('j') => (at + 1) % n,
            _ => at,
        };
        self.popup = Some(Popup::Settings { at });
        match code {
            KeyCode::Right | KeyCode::Enter | KeyCode::Char(' ') => self.change(at, 1),
            KeyCode::Left => self.change(at, -1),
            _ => {}
        }
    }
}

pub fn settings(buf: &mut Buffer, area: Rect, app: &mut App, at: usize) {
    let t = app.theme;
    let small = area.width < 100 || area.height < 32;
    let a = open(buf, area, app, if small { 74 } else { 88 }, if small { 23 } else { 25 }, "Settings");
    // Headings take a line of their own.
    let lines: Vec<(Option<usize>, &str)> = OPTS.iter().enumerate().flat_map(|(i, o)| (!o.group.is_empty()).then_some((None, o.group)).into_iter().chain([(Some(i), o.name)])).collect();
    let here = lines.iter().position(|l| l.0 == Some(at)).unwrap_or(0);
    let room = a.height.saturating_sub(6) as usize;
    let off = (here + 2).saturating_sub(room).min(lines.len().saturating_sub(room));
    for (n, (i, name)) in lines.iter().skip(off).take(room).enumerate() {
        let r = row(a, a.y + 2 + n as u16);
        let Some(i) = *i else {
            put(buf, a.x, r.y, a.width, name, bold(t.mem));
            continue;
        };
        let chosen = i == at;
        if chosen {
            mark(buf, r, app);
        }
        let style = if chosen { bold(t.text) } else { fg(t.text) };
        put(buf, a.x + 2, r.y, 22, name, style);
        let o = &OPTS[i];
        let value = match app.choice(o) {
            Some(c) => o.choices[c].0.to_string(),
            None if o.key == "refresh_ms" => format!("{} s", app.cfg.refresh_ms as f32 / 1000.0),
            None => match o.key {
                "history.days" => format!("{} days", get(&app.cfg, o.key)),
                "history.max_mb" => format!("{} MB", get(&app.cfg, o.key)),
                _ => format!("{} minutes ago", get(&app.cfg, o.key)),
            },
        };
        let x = a.x + 26;
        put(buf, x, r.y, a.right().saturating_sub(x), &value, style);
        if chosen {
            put(buf, x - 2, r.y, 1, "‹", style);
            put(buf, x + value.chars().count() as u16 + 1, r.y, 1, "›", style);
        }
        app.hits.push((r, Hit::Pick(i)));
    }
    let said = app.msg.as_ref().filter(|m| m.2.elapsed().as_secs() < 6);
    let why = said.map_or(OPTS[at].why, |m| &m.0);
    if app.cfg.file.is_none() {
        right(buf, a.x, a.y, a.width, "not saved in the demo", fg(t.dim));
    }
    below(buf, row(a, a.bottom() - 4), app, lines.iter().skip(off + room).filter(|l| l.0.is_some()).count());
    put(buf, a.x, a.bottom() - 3, a.width, why, fg(if said.is_some() { t.warn } else { t.dim }));
    keys(buf, row(a, a.bottom() - 1), app, &[("↑ ↓", "choose"), ("← →", "change"), ("Esc", if app.cfg.file.is_none() { "close" } else { "close, saved" })]);
}

// ---- one program ----

/// A program, or several of a kind, and what was found out about it.
#[derive(Clone, Debug)]
pub struct Details {
    pub name: String,
    what: String,
    pub ids: Vec<(u32, u64)>,
    /// Who started it, outermost first.
    chain: String,
    /// The folder and ports take a moment.
    pub facts: Option<Facts>,
    memory: Vec<Option<f32>>,
}

impl App {
    /// What the selected line stands for. Lines that open into parts only count when `whole`.
    fn subject(&self, whole: bool) -> Option<(String, String, Vec<usize>)> {
        let s = &self.shown;
        let label = |i: usize| s.procs.get(i).map(|p| p.label.to_string());
        match self.rows.get(self.sel)? {
            Row::Piece(i) => {
                let p = self.who.piece(*i).filter(|p| (whole || p.kids.is_empty()) && !p.system && !p.at.is_empty())?;
                let up = self.who.above(*i);
                let mut what = match &p.what {
                    Some(w) if !w.is_empty() && w != "itself" && w != "session" => w.clone(),
                    _ if up.is_empty() || !p.kids.is_empty() => who::why(p, Fig::Mem, &s.procs, 46),
                    _ => label(p.at[0]).filter(|l| !l.is_empty() && **l != *p.name).unwrap_or(format!("part of {}", up[0].name)),
                };
                if p.own {
                    what = label(p.at[0]).filter(|l| !l.is_empty()).unwrap_or(what);
                } else if up.len() > 1 {
                    what += &format!(", for {} in {}", up[0].name, up[1].name);
                }
                Some((p.name.to_string(), what, p.at.clone()))
            }
            Row::Group(g, _) => {
                let g = self.groups.get(*g).filter(|g| whole || g.members.len() == 1)?;
                Some((g.app.to_string(), summary(g.members.iter().map(|m| (&*s.procs[*m].label, s.procs[*m].mem)), 60), g.members.clone()))
            }
            Row::Proc { at, .. } => Some((s.procs.get(*at)?.name.to_string(), label(*at)?, vec![*at])),
            _ => None,
        }
    }

    pub fn open_details(&mut self, whole: bool) {
        let Some((name, what, at)) = self.subject(whole) else { return };
        // The list keeps moving behind the window, and the selection stays with this one.
        self.select(self.sel);
        let s = self.shown.clone();
        let procs: Vec<&Proc> = at.iter().map(|i| &s.procs[*i]).collect();
        let pids: HashSet<u32> = procs.iter().map(|p| p.pid).collect();
        // The one that started the others speaks for all.
        let Some(first) = procs.iter().filter(|p| !pids.contains(&p.ppid)).max_by_key(|p| p.mem).or(procs.first()) else { return };
        let mut ids: Vec<(u32, u64)> = procs.iter().map(|p| (p.pid, p.start)).collect();
        ids.sort_by_key(|i| i.0 != first.pid);
        let memory = self.memory_of(&ids, 90);
        let d = Details { name, what, chain: chain(first, &s.procs), facts: self.demo.then(|| super::demo::facts(first)), ids, memory };
        if !self.demo && self.view.is_none() && first.pid > 0 {
            let (tx, id, pids) = (self.tx.clone(), d.ids[0], d.ids.iter().map(|i| i.0).collect::<Vec<_>>());
            // Asking other programs for the ports can take a moment.
            std::thread::spawn(move || tx.send(super::app::Msg::Facts(id, inspect::facts(&pids))).ok());
        }
        self.popup = Some(Popup::Details(Box::new(d)));
    }

    /// Goes to the next program in the list, past the ones that open into parts.
    pub fn next_details(&mut self, step: isize) {
        let (from, n) = (self.sel, self.rows.len() as isize);
        let mut at = from as isize + step;
        while (0..n).contains(&at) {
            self.select(at as usize);
            if self.subject(false).is_some() {
                return self.open_details(false);
            }
            at += step;
        }
        self.select(from);
        self.open_details(true);
    }

    /// Memory of some processes over the last hour, in `n` steps. `None` where nothing is known.
    fn memory_of(&mut self, ids: &[(u32, u64)], n: usize) -> Vec<Option<f32>> {
        let end = self.shown.ts;
        let from = end - 3_600_000;
        let mut seen: Vec<Arc<Snapshot>> = if self.demo {
            (0..n as i64).map(|i| Arc::new(super::demo::snapshot(from + i * 3_600_000 / n as i64))).collect()
        } else {
            let ring_from = self.ring.front().map_or(end, |s| s.ts).min(end);
            let mut v = self.reader.as_mut().map(|r| r.range(from, ring_from)).unwrap_or_default();
            v.extend(self.ring.iter().filter(|s| s.ts >= from && s.ts <= end).cloned());
            v
        };
        seen.push(self.shown.clone());
        let fair = pieces::fair(&self.shown.procs);
        let own = |p: &Proc| p.mem.saturating_sub(p.mem_shared);
        // What they share with others is taken to have stayed the same.
        let shared: u64 = self.shown.procs.iter().zip(fair).filter(|(p, _)| ids.contains(&(p.pid, p.start))).map(|(p, m)| m - own(p)).sum();
        let started = ids.iter().map(|i| i.1 as i64 * 1000).min().unwrap_or(0);
        let mut v = vec![None; n];
        for s in &seen {
            let sum: u64 = s.procs.iter().filter(|p| ids.contains(&(p.pid, p.start))).map(own).sum();
            let i = ((s.ts - from).max(0) as usize * n / 3_600_000).min(n - 1);
            v[i] = if sum > 0 { Some((sum + shared) as f32) } else if s.ts < started { Some(0.0) } else { v[i] };
        }
        // Recordings can be further apart than the steps.
        for i in 1..n {
            if v[i].is_none() && v[i..].iter().take(4).any(|x| x.is_some()) {
                v[i] = v[i - 1];
            }
        }
        v
    }

    pub fn details_key(&mut self, code: KeyCode, d: Box<Details>) {
        match code {
            KeyCode::Up | KeyCode::Char('k') => self.next_details(-1),
            KeyCode::Down | KeyCode::Char('j') => self.next_details(1),
            // Always what the window shows, wherever the list has moved to.
            KeyCode::Char('x') | KeyCode::Delete => {
                let procs: Vec<Proc> = self.shown.procs.iter().filter(|p| d.ids.contains(&(p.pid, p.start))).cloned().collect();
                if procs.is_empty() { self.say("It has already ended", false) } else { self.offer(Target::Procs(d.name, procs)) }
            }
            KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q' | 'i') => {}
            _ => self.popup = Some(Popup::Details(d)),
        }
    }
}

/// `gnome-shell › kitty › zsh`, or the container or service it belongs to.
fn chain(p: &Proc, procs: &[Proc]) -> String {
    if let Some(c) = &p.container {
        return format!("container {c}");
    }
    let mut names: Vec<&str> = Vec::new();
    let mut now = p;
    for _ in 0..64 {
        let Some(up) = procs.iter().find(|q| q.pid == now.ppid && q.pid != now.pid && q.start <= now.start) else { break };
        if up.pid <= 1 {
            break;
        }
        // Scripts in between only pass things on.
        if identity::role(&up.name, &up.cmd) != Role::Between && names.last() != Some(&&*up.app) {
            names.push(&up.app);
        }
        now = up;
    }
    if names.is_empty() {
        let init = if cfg!(target_os = "macos") { "launchd" } else if cfg!(windows) { "Windows" } else { "systemd" };
        return p.service.as_ref().map_or(init.into(), |s| format!("{init}, as {s}"));
    }
    let cut = names.len().saturating_sub(5);
    names.truncate(5);
    names.reverse();
    format!("{}{}", if cut > 0 { "… › " } else { "" }, names.join(" › "))
}

fn ports(f: &Facts) -> String {
    let Some(v) = &f.ports else { return "can't be read without admin rights".into() };
    if v.is_empty() {
        return "none".into();
    }
    let kinds = [(Reach::Network, "open to the network"), (Reach::Machine, "this machine only"), (Reach::Container, "inside its container")];
    let say = |(reach, words): &(Reach, &str)| {
        let mut n: Vec<String> = v.iter().filter(|p| p.1 == *reach).map(|p| p.0.to_string()).collect();
        let last = n.pop()?;
        Some(if n.is_empty() { format!("{last}, {words}") } else { format!("{} and {last}, {words}", n.join(", ")) })
    };
    kinds.iter().filter_map(say).collect::<Vec<_>>().join("; ")
}

pub fn details(buf: &mut Buffer, area: Rect, app: &mut App, d: &Details) {
    let t = app.theme;
    let small = area.width < 100 || area.height < 32;
    let title = if d.ids.len() > 1 { format!("{} ×{}", d.name, d.ids.len()) } else { d.name.clone() };
    let a = open(buf, area, app, if small { 74 } else { 96 }, if small { 21 } else { 24 }, &title);
    let used = title.chars().count() as u16 + 2;
    let what_w = a.width.saturating_sub(used);
    put(buf, a.x + used, a.y, what_w, &shorten(&d.what, what_w as usize), fg(t.dim));

    let s = app.shown.clone();
    let fair = pieces::fair(&s.procs);
    let mine: Vec<(usize, &Proc)> = s.procs.iter().enumerate().filter(|(_, p)| d.ids.contains(&(p.pid, p.start))).collect();
    let mem: u64 = mine.iter().map(|(i, _)| fair[*i]).sum();
    let sum = |f: fn(&Proc) -> u64| mine.iter().map(|(_, p)| f(p)).sum::<u64>();
    let uses = if mine.is_empty() {
        "nothing, it has ended".into()
    } else {
        let mut v = vec![format!("{:.1}% processor", mine.iter().map(|(_, p)| p.cpu).sum::<f32>()), format!("{} memory", bytes(mem))];
        let (vram, io) = (sum(|p| p.vram), sum(|p| p.read_bps + p.write_bps));
        if vram > 0 {
            let card = mine.iter().filter(|(_, p)| p.card.is_some()).max_by_key(|(_, p)| p.vram).and_then(|(_, p)| s.gpus.get(p.card? as usize));
            v.push(format!("{} on {}", bytes(vram), card.map_or("the GPU".into(), super::blocks::card_name)));
        }
        if io >= 1 << 20 {
            v.push(format!("{} disk", rate(io)));
        }
        while v.len() > 2 && v.iter().map(|s| s.chars().count() + 2).sum::<usize>() > a.width as usize - 14 {
            v.pop();
        }
        v.join(", ")
    };
    let first = mine.iter().find(|(_, p)| p.pid == d.ids[0].0).or(mine.first()).map(|(_, p)| *p);
    let start = d.ids.iter().map(|i| i.1).filter(|s| *s > 0).min();
    let wait = |f: fn(&Facts) -> String| match &d.facts {
        Some(x) => f(x),
        None if app.view.is_some() => "not recorded".into(),
        None => "…".into(),
    };
    let more = if d.ids.len() > 1 { format!(" and {} more", d.ids.len() - 1) } else { String::new() };
    let user = first.filter(|p| !p.user.is_empty()).map_or(String::new(), |p| format!(", run by {}", p.user));
    let rows = [
        ("Started by", d.chain.clone()),
        ("Running since", start.map_or("–".into(), |x| since(x as i64 * 1000, s.ts))),
        ("Folder", wait(|f| f.folder.clone().unwrap_or("can't be read".into()))),
        ("Open ports", wait(ports)),
        ("Uses", uses),
        ("Process number", format!("{}{more}{user}", d.ids[0].0)),
    ];
    let value_w = a.width.saturating_sub(16);
    let foot = a.bottom() - 1;
    for (i, (k, v)) in rows.iter().enumerate() {
        let y = a.y + 2 + i as u16;
        if y >= foot {
            break;
        }
        put(buf, a.x, y, 15, k, fg(t.dim));
        put(buf, a.x + 16, y, value_w, &shorten(v, value_w as usize), fg(t.text));
    }
    // A low window has no room for the graph.
    let command = if a.height >= 16 { memory_graph(buf, Rect { y: a.y + 9, height: a.height - 14, ..a }, app, d, mem, !mine.is_empty()) + 1 } else { a.y + 9 };
    if command < foot {
        put(buf, a.x, command, 15, "Command", fg(t.dim));
        put(buf, a.x + 16, command, value_w, &shorten(first.map_or("", |p| &p.cmd), value_w as usize), fg(t.text));
    }
    let act = !app.cfg.read_only && app.view.is_none();
    let list: Vec<(&str, &str)> = act.then_some(("x", "end, pause…")).into_iter().chain([("↑ ↓", "next one"), ("Esc", "back")]).collect();
    keys(buf, row(a, foot), app, &list);
}

/// A title and a bar graph below it, as high as `a`. Gives back the line below.
fn memory_graph(buf: &mut Buffer, a: Rect, app: &App, d: &Details, now: u64, runs: bool) -> u16 {
    let t = app.theme;
    let (y, high) = (a.y, a.height);
    let w = a.width.saturating_sub(10).max(1);
    put(buf, a.x, y, w, "Memory, last hour", bold(t.text));
    let known: Vec<f32> = d.memory.iter().flatten().copied().collect();
    let change = known.first().map(|f| now as i64 - *f as i64).filter(|_| runs);
    let grew = change.and_then(who::signed);
    let c = if change.is_some_and(|c| c > 0) && grew.is_some() { t.warn } else { t.dim };
    right(buf, a.x, y, a.width, grew.as_deref().unwrap_or(if known.len() > 1 { "steady" } else { "" }), fg(c));
    let top = known.iter().copied().fold(0.0, f32::max);
    let back = if t.ground == Color::Reset { t.panel } else { mix(t.dim, t.panel, 0.92) };
    buf.set_style(Rect { x: a.x, y: y + 1, width: w, height: high }, Style::new().bg(back));
    for x in 0..w {
        // The last column is the newest reading.
        let step = |x: u16| x as usize * d.memory.len() / w as usize;
        let Some(v) = d.memory[step(x)..step(x + 1).max(step(x) + 1)].iter().rev().find_map(|v| *v) else { continue };
        let eighths = (v / (top * 1.12).max(1.0) * high as f32 * 8.0).round() as u16;
        for up in 0..high {
            let e = eighths.saturating_sub(up * 8).min(8);
            if e > 0 {
                put(buf, a.x + x, y + high - up, 1, BARS[e as usize], fg(mix(t.mem, t.panel, 0.2)));
            }
        }
    }
    right(buf, a.x, y + 1, a.width, &bytes(top as u64), fg(t.dim));
    if high > 1 {
        right(buf, a.x, y + high, a.width, "0", fg(t.dim));
    }
    y + high + 1
}

/// The block that is large at the start.
pub fn first_lead(cfg: &Config, s: &Snapshot, order: &[Lead]) -> Option<Lead> {
    let l = match cfg.big_block.as_str() {
        "processor" => Lead::Cpu,
        "memory" => Lead::Mem,
        "disk" => Lead::Disk,
        _ => {
            let use_of = |l: &Lead| l.reading(s).unwrap_or(0.0);
            let cards = order.iter().filter(|l| matches!(l, Lead::Gpu(i) if s.gpus[*i].mem_total.is_some()));
            // The first of equals.
            *cards.rev().max_by(|a, b| use_of(a).total_cmp(&use_of(b)))?
        }
    };
    order.contains(&l).then_some(l)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ports_are_told_together() {
        let say = |v: &[(u16, Reach)]| ports(&Facts { folder: None, ports: Some(v.to_vec()) });
        use Reach::*;
        assert_eq!(say(&[]), "none");
        assert_eq!(say(&[(3000, Machine)]), "3000, this machine only");
        assert_eq!(say(&[(3000, Machine), (3001, Machine), (3002, Machine), (80, Network)]), "80, open to the network; 3000, 3001 and 3002, this machine only");
    }
}
