//! What takes up the space: a scan of a folder or a disk, and its folders with the largest
//! first. A folder opens into what is in it.
use super::app::{App, Focus, Hit, Msg, Row};
use super::draw::{bold, fg, put, right, row};
use super::theme::mix;
use super::who::{self, Fig, Halves, Look, Tile, wide};
use crate::model::Disk;
use crate::scan::{self, Kind, Node, Progress};
use crate::util::{bytes, clock, shorten};
use crossterm::event::KeyCode;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

/// Something that can be scanned.
#[derive(Clone, Debug)]
pub struct Place {
    pub root: PathBuf,
    pub name: String,
    what: String,
}

struct Running {
    place: Place,
    progress: Arc<Progress>,
    since: Instant,
}

struct Done {
    root: PathBuf,
    /// Holds only the scanned folder, which opens like any other.
    top: Node,
    at: i64,
}

#[derive(Default)]
pub struct Files {
    /// The chosen button on the disk screen. `None` when its list has the keys.
    pub button: Option<usize>,
    running: Option<Running>,
    done: Vec<Done>,
    /// The place being looked at.
    root: PathBuf,
    /// The opened folders, each as its position in the one before.
    path: Vec<usize>,
}

impl Files {
    fn result(&self, root: &Path) -> Option<&Done> {
        self.done.iter().find(|d| d.root == root)
    }

    /// The scan of the place being looked at, while it runs.
    fn scanning(&self) -> Option<&Running> {
        self.running.as_ref().filter(|r| r.place.root == self.root)
    }

    /// The opened folders, outermost first. The first one only holds the scanned folder.
    fn opened(&self) -> Vec<&Node> {
        let Some(d) = self.result(&self.root) else { return Vec::new() };
        let mut v = vec![&d.top];
        for i in &self.path {
            let Some(n) = v[v.len() - 1].kids.get(*i) else { break };
            v.push(n);
        }
        v
    }

    fn folder(&self) -> Option<&Node> {
        self.opened().last().copied()
    }
}

/// `1,234,567`.
fn thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn count(n: u64, one: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{} {one}s", thousands(n)) }
}

/// `today`, `3 days`, `2 years`: how long ago something changed.
fn age(then: i64, now: i64) -> String {
    let days = (now - then).max(0) / 86_400;
    match days {
        _ if then <= 0 => String::new(),
        0 => "today".into(),
        1..60 => count(days as u64, "day"),
        60..730 => count(days as u64 / 30, "month"),
        _ => count(days as u64 / 365, "year"),
    }
}

fn label(n: &Node) -> String {
    if n.kind == Kind::Small { count(n.items, "small file") } else { n.name.to_string() }
}

impl App {
    /// The home folder, then the disks.
    pub fn places(&self) -> Vec<Place> {
        let home = if self.demo { Some("/home/demo".into()) } else { dirs::home_dir() };
        let mut v: Vec<Place> = home
            .into_iter()
            .map(|root| Place { name: root.file_name().map_or(root.to_string_lossy(), |n| n.to_string_lossy()).into(), what: "your home folder".into(), root })
            .collect();
        // Start-up partitions are too small to be worth it.
        let mut disks: Vec<&Disk> = self.live.disks.iter().filter(|d| d.total >= 1 << 30).collect();
        disks.sort_by_key(|d| std::cmp::Reverse(d.total));
        disks.truncate(3);
        disks.sort_by_key(|d| d.mount.len());
        v.extend(disks.into_iter().map(|d| Place { root: PathBuf::from(&*d.mount), name: d.mount.to_string(), what: format!("the whole disk, {} in use", bytes(d.used)) }));
        v
    }

    /// Opens the result, or starts the scan when there is none.
    pub fn press_button(&mut self, i: usize) {
        let Some(p) = self.places().into_iter().nth(i) else { return };
        self.files.button = Some(i);
        let running = self.files.running.as_ref().map(|r| r.place.clone());
        if self.files.result(&p.root).is_none() && running.as_ref().is_none_or(|r| r.root != p.root) {
            if let Some(r) = running {
                return self.say(format!("Still scanning {}. One scan runs at a time", r.name), false);
            }
            self.start_scan(p.clone());
        }
        self.files.root = p.root;
        self.files.path.clear();
        // The disk is only known as it is now.
        self.go_live();
        self.go(Focus::Files);
    }

    fn start_scan(&mut self, place: Place) {
        let progress = Arc::new(Progress::default());
        self.files.running = Some(Running { place: place.clone(), progress: progress.clone(), since: Instant::now() });
        let tx = self.tx.clone();
        if self.demo {
            tx.send(Msg::Scanned(progress, Some(super::demo::folders(&place.name)))).ok();
            return;
        }
        std::thread::spawn(move || {
            // Keeps the numbers on the screen moving between two readings.
            let (ticks, watched) = (tx.clone(), Arc::downgrade(&progress));
            std::thread::spawn(move || {
                while watched.strong_count() > 0 && ticks.send(Msg::Tick).is_ok() {
                    std::thread::sleep(Duration::from_millis(150));
                }
            });
            let found = scan::run(&place.root, &progress);
            tx.send(Msg::Scanned(progress, found)).ok();
        });
    }

    pub fn scanned(&mut self, progress: &Arc<Progress>, found: Option<Node>) {
        // A stopped scan can still answer after another one was started.
        let Some(r) = self.files.running.take_if(|r| Arc::ptr_eq(&r.progress, progress)) else { return };
        let Some(mut n) = found else { return };
        n.name = r.place.name.as_str().into();
        let mut top = Node { kids: vec![n], ..Default::default() };
        top.close();
        self.files.done.retain(|d| d.root != r.place.root);
        self.files.done.push(Done { root: r.place.root.clone(), top, at: crate::util::now_ms() });
        if self.focus == Focus::Files && self.files.root == r.place.root {
            self.files.path.clear();
            self.to_top();
        } else {
            self.say(format!("{} has been scanned. Press d to see it", r.place.name), false);
        }
    }

    pub fn file_rows(&self, rows: &mut Vec<Row>) {
        if self.files.scanning().is_some() {
            return;
        }
        let Some(f) = self.files.folder() else { return };
        let q = self.filter.to_lowercase();
        rows.extend((0..f.kids.len()).filter(|i| q.is_empty() || f.kids[*i].name.to_lowercase().contains(&q)).map(Row::File));
    }

    fn chosen_file(&self) -> Option<(usize, &Node)> {
        let Some(Row::File(i)) = self.rows.get(self.sel) else { return None };
        Some((*i, self.files.folder()?.kids.get(*i)?))
    }

    pub fn open_file(&mut self) {
        let Some((i, n)) = self.chosen_file() else { return };
        if n.kind != Kind::Folder {
            return;
        }
        if n.kids.is_empty() {
            let why = if n.unread > 0 { "can't be read without admin rights" } else { "is empty" };
            let s = format!("{} {why}", n.name);
            return self.say(s, false);
        }
        self.files.path.push(i);
        self.filter.clear();
        self.to_top();
    }

    /// Goes up one folder and keeps the one that was open selected. From the top, leaves.
    /// While scanning, stops that.
    fn close_file(&mut self) {
        if self.files.scanning().is_some() {
            if let Some(r) = self.files.running.take() {
                r.progress.stop.store(true, Ordering::Relaxed);
            }
            self.say("The scan was stopped", false);
            if self.files.result(&self.files.root).is_some() {
                return self.to_top();
            }
        } else if let Some(was) = self.files.path.pop() {
            self.filter.clear();
            self.to_top();
            return self.select(was);
        }
        self.go(Focus::Disk);
        self.files.button = self.places().iter().position(|p| p.root == self.files.root);
    }

    /// Keys that mean something else here than on the other screens. False for the rest.
    pub fn files_key(&mut self, k: KeyCode) -> bool {
        match (self.focus, k) {
            (Focus::Files, KeyCode::Esc) if self.filter.is_empty() => self.close_file(),
            (Focus::Files, KeyCode::Left | KeyCode::Backspace) => self.close_file(),
            (Focus::Files, KeyCode::Right | KeyCode::Enter) => self.open_file(),
            (Focus::Files, KeyCode::Char('r')) => {
                let place = self.places().into_iter().find(|p| p.root == self.files.root);
                match (&self.files.running, place) {
                    (Some(r), _) => self.say(format!("Still scanning {}", r.place.name), false),
                    (None, Some(p)) => {
                        self.start_scan(p);
                        self.to_top();
                    }
                    _ => {}
                }
            }
            // There are no programs here to act on, and only one time.
            (Focus::Files, KeyCode::Char('x' | 'i' | 'v' | 'p' | '[' | ']' | 'z' | 'Z' | 'l' | 'L' | ' ') | KeyCode::Delete | KeyCode::Tab | KeyCode::BackTab) => {}
            (Focus::Disk, k) => return self.button_key(k),
            _ => return false,
        }
        true
    }

    /// The buttons are above the list, so moving past the last one goes into it.
    fn button_key(&mut self, k: KeyCode) -> bool {
        let last = self.places().len().checked_sub(1);
        match (self.files.button, k) {
            (None, KeyCode::Up | KeyCode::Char('k')) if self.sel == 0 && last.is_some() => self.files.button = last,
            (Some(i), KeyCode::Up | KeyCode::Char('k')) => self.files.button = Some(i.saturating_sub(1)),
            (Some(i), KeyCode::Down | KeyCode::Char('j')) => {
                if Some(i) < last {
                    self.files.button = Some(i + 1);
                } else if !self.rows.is_empty() {
                    self.select(0);
                }
            }
            (Some(i), KeyCode::Enter) => self.press_button(i),
            // These act on a program, and none is chosen.
            (Some(_), KeyCode::Char('x' | 'i') | KeyCode::Delete) => {}
            (Some(_), KeyCode::Char('/' | 'f')) => {
                self.files.button = None;
                return false;
            }
            _ => return false,
        }
        true
    }

    /// The keys to name at the bottom, and how early each gives way.
    pub fn files_hints(&self) -> Vec<(&'static str, &'static str, u8)> {
        if self.files.scanning().is_some() {
            return vec![("Esc", "stop the scan", 0), ("d", "leave it running", 1)];
        }
        let mut v = Vec::new();
        if self.chosen_file().is_some_and(|(_, n)| !n.kids.is_empty()) {
            v.push(("Enter", "open", 0));
        }
        v.extend([("Esc", "back", 0), ("r", "scan again", 1), ("/", "search", 2), ("d", "disks", 3)]);
        v
    }

    /// What Enter does on the disk screen.
    pub fn button_hint(&self) -> Option<&'static str> {
        let p = self.places().into_iter().nth(self.files.button?)?;
        let running = self.files.running.as_ref().is_some_and(|r| r.place.root == p.root);
        Some(if running || self.files.result(&p.root).is_some() { "open" } else { "start the scan" })
    }
}

// ---- drawing ----

/// The question on the disk screen, with a button for each place. Returns the next free line.
pub fn buttons(buf: &mut Buffer, a: Rect, app: &mut App) -> u16 {
    let t = app.theme;
    let places = app.places();
    let f = &app.files;
    let ask = if f.done.is_empty() && f.running.is_none() { "What takes up the space? Start a scan to find out" } else { "What takes up the space" };
    put(buf, a.x + 1, a.y, a.width.saturating_sub(2), ask, bold(t.text));
    let made: Vec<(String, String)> = places
        .iter()
        .map(|p| match (f.running.as_ref().filter(|r| r.place.root == p.root), f.result(&p.root)) {
            (Some(r), _) => (format!("Scanning {}", p.name), format!("{} so far", bytes(r.progress.bytes.load(Ordering::Relaxed)))),
            (_, Some(d)) => (format!("Open {}", p.name), format!("{}, scanned at {}", bytes(d.top.size), clock(d.at, "%H:%M"))),
            _ => (format!("Scan {}", p.name), p.what.clone()),
        })
        .collect();
    let w = made.iter().map(|m| wide(&m.0) + 4).max().unwrap_or(0).min(a.width.saturating_sub(4) as usize / 2);
    let mut y = a.y + 1;
    for (i, (name, what)) in made.iter().enumerate().take(a.height.saturating_sub(1) as usize) {
        let r = Rect { x: a.x + 1, y, width: w as u16, height: 1 };
        let chosen = f.button == Some(i);
        let st = match chosen {
            true => bold(t.ink).bg(t.fill.disk),
            false if t.ground == Color::Reset => Style::new().fg(Color::White).bg(Color::DarkGray),
            false => fg(t.disk).bg(mix(t.fill.disk, t.ground, 0.8)),
        };
        buf.set_style(r, st);
        put(buf, r.x + 2, y, r.width.saturating_sub(3), &shorten(name, w.saturating_sub(3)), st);
        put(buf, r.right() + 2, y, a.right().saturating_sub(r.right() + 2), what, fg(if chosen { t.text } else { t.dim }));
        app.hits.push((row(a, y), Hit::Place(i)));
        y += 1;
    }
    y + 1
}

pub fn draw(buf: &mut Buffer, area: Rect, list_end: u16, app: &mut App) {
    let t = app.theme;
    let small = area.width < 100 || area.height < 32;
    let look = Look { fig: Fig::Mem, grew: false, small, loose: true, text: t.disk, fill: t.fill.disk };
    let edge = if area.width >= 140 { 3 } else { 2 };
    let a = Rect { x: area.x + edge, width: area.width - edge * 2, ..area };
    let y = area.y + u16::from(!small);
    if app.files.scanning().is_some() {
        return progress(buf, Rect { y, height: list_end.saturating_sub(y), ..a }, app);
    }
    heading(buf, row(a, y), app);
    gauge(buf, row(a, y + 1), app, small);
    let top = y + if small { 2 } else { 3 };
    let high = if area.height < 16 { 0 } else { (area.height * 3 / 10).clamp(4, 22) };
    if let Some(f) = app.files.folder() {
        // The list can be searched; the blocks stay with what is listed.
        let tops = app.rows.iter().enumerate().filter_map(|(line, r)| {
            let Row::File(i) = r else { return None };
            let n = f.kids.get(*i).filter(|n| n.size > 0)?;
            Some(Tile { line, size: n.size as f64, name: label(n), count: 1, chosen: line == app.sel, system: n.kind == Kind::Small, shared: 0, color: t.fill.disk })
        });
        let tops = tops.collect();
        who::tiles(buf, Rect { y: top, height: high, ..a }, app, &look, tops);
    }
    let top = top + high + u16::from(!small);
    list(buf, Rect { y: top, height: list_end.saturating_sub(top).max(1), ..a }, app, small);
}

/// What the scan has found so far.
fn progress(buf: &mut Buffer, a: Rect, app: &App) {
    let t = app.theme;
    let Some(r) = app.files.scanning() else { return };
    let (items, size) = (r.progress.items.load(Ordering::Relaxed), r.progress.bytes.load(Ordering::Relaxed));
    let secs = r.since.elapsed();
    let dots = ".".repeat(1 + (secs.as_millis() / 400 % 3) as usize);
    put(buf, a.x, a.y, a.width, "Storage", bold(t.disk));
    put(buf, a.x + 9, a.y, a.width.saturating_sub(9), &format!("scanning {}{dots}", r.place.name), fg(t.text));
    // How much there is to find is only known for a whole disk.
    let disk = app.live.disks.iter().find(|d| Path::new(&*d.mount) == r.place.root);
    if let Some(d) = disk.filter(|d| d.used > 0) {
        let n = ((size as f64 / d.used as f64).min(1.0) * a.width as f64) as usize;
        let mut px = Halves::new(a.width, 1);
        for x in 0..a.width as usize {
            px.set(x, 0, if x < n { t.fill.disk } else if t.ground == Color::Reset { t.faint } else { mix(t.fill.disk, t.ground, 0.8) });
        }
        px.paint(buf, a.x, a.y + 1, t.ground);
    }
    let at = r.progress.at.lock().map(|s| s.clone()).unwrap_or_default();
    let of = disk.map_or(String::new(), |d| format!(" of {}", bytes(d.used)));
    let lines = [
        (format!("{}{of} found", bytes(size)), bold(t.text)),
        (format!("{} files and folders in {} s", thousands(items), secs.as_secs()), fg(t.text)),
        (shorten(&at, a.width as usize), fg(t.dim)),
        (String::new(), fg(t.dim)),
        ("Nothing is changed or deleted. A large folder can take a minute or more.".into(), fg(t.dim)),
    ];
    for (i, (s, st)) in lines.iter().enumerate() {
        let y = a.y + 3 + i as u16;
        if y < a.bottom() {
            put(buf, a.x, y, a.width, s, *st);
        }
    }
}

/// The opened folders, how much the last one takes, and when that was.
fn heading(buf: &mut Buffer, a: Rect, app: &App) {
    let t = app.theme;
    let open = app.files.opened();
    let Some(n) = open.last() else { return put(buf, a.x, a.y, a.width, "Storage", bold(t.disk)) };
    let main = if open.len() > 2 {
        format!("{}, {:.0}% of {}", bytes(n.size), n.size as f64 * 100.0 / open[1].size.max(1) as f64, open[1].name)
    } else {
        format!("{} in {}", bytes(n.size), count(if open.len() == 1 { n.items - 1 } else { n.items }, "item"))
    };
    // The innermost folders matter most, so a long way there loses its start.
    let mut names: Vec<&str> = open[1..].iter().map(|n| &*n.name).collect();
    let room = (a.width as usize).saturating_sub(9 + wide(&main) + 2);
    let long = |v: &[&str]| v.iter().map(|n| wide(n) + 3).sum::<usize>();
    while names.len() > 1 && long(&names) > room {
        if names[0] == "…" && names.len() > 2 {
            names.remove(1);
        } else if names[0] == "…" {
            break;
        } else {
            names[0] = "…";
        }
    }
    let mut x = a.x;
    let mut say = |s: &str, st: Style| {
        put(buf, x, a.y, a.right().saturating_sub(x), s, st);
        x += wide(s) as u16;
    };
    say("Storage", bold(t.disk));
    let each = if names.is_empty() { 0 } else { room.saturating_sub(long(&names[..names.len() - 1]) + 3).max(8) };
    for (i, n) in names.iter().enumerate() {
        say(" › ", fg(t.dim));
        say(&if i + 1 == names.len() { shorten(n, each) } else { n.to_string() }, bold(t.text));
    }
    say("  ", fg(t.dim));
    say(&main, fg(t.text));
    let when = app.files.result(&app.files.root).map_or(String::new(), |d| format!("scanned at {}", clock(d.at, "%H:%M")));
    let closed = if n.unread > 0 { format!("{} couldn't be read", count(n.unread as u64, "folder")) } else { String::new() };
    let mut end = a.right();
    for (s, c) in [(when, t.dim), (closed, t.warn)] {
        let w = wide(&s) as u16;
        if w > 0 && x + w + 3 <= end {
            put(buf, end - w, a.y, w, &s, fg(c));
            end -= w + 3;
        }
    }
}

/// How full the disk is, with the opened folder's part of it bright.
fn gauge(buf: &mut Buffer, a: Rect, app: &App, small: bool) {
    let t = app.theme;
    let Some(n) = app.files.folder() else { return };
    let disk = app.live.disks.iter().filter(|d| app.files.root.starts_with(&*d.mount)).max_by_key(|d| d.mount.len());
    let (used, total) = disk.map_or((n.size, n.size), |d| (d.used, d.total));
    let w = a.width as usize;
    let part = |v: u64| (v as f64 / total.max(1) as f64 * w as f64).round() as usize;
    let empty = if t.ground == Color::Reset { t.faint } else { mix(t.fill.disk, t.ground, 0.88) };
    let mut px = Halves::new(a.width, 1);
    for x in 0..w {
        let c = if x < part(n.size).max(1) { t.fill.disk } else if x < part(used) { mix(t.fill.disk, if t.ground == Color::Reset { t.dim } else { t.ground }, 0.65) } else { empty };
        for y in 0..if small { 1 } else { 2 } {
            px.set(x, y, c);
        }
    }
    px.paint(buf, a.x, a.y, t.ground);
}

fn list(buf: &mut Buffer, a: Rect, app: &mut App, small: bool) {
    let t = app.theme;
    app.page = a.height.saturating_sub(1) as usize;
    app.keep_visible();
    let below = |app: &App| app.rows.len().saturating_sub(app.offset + app.page);
    // The last line says how many are below it.
    let more = below(app) > 0 && app.page > 3;
    if more {
        app.page -= 1;
        app.keep_visible();
    }
    let end = a.right() - 1;
    let (age_w, items_w) = (if a.width >= 80 { 11 } else { 0 }, if a.width >= 64 { 12 } else { 0 });
    let bar_w = if small { 10 } else { (a.width / 5).clamp(20, 48) };
    let items_end = end - age_w;
    let share_end = items_end - items_w;
    let bar_x = share_end - 6 - bar_w;
    let size_end = bar_x - 2;
    let name_w = size_end.saturating_sub(9 + a.x + 1);

    let filter = app.typing || !app.filter.is_empty();
    let first = if filter { format!("/{}{}", app.filter, if app.typing { "▏" } else { "" }) } else { "Folder".into() };
    put(buf, a.x + 1, a.y, name_w, &first, if filter { bold(t.warn) } else { fg(t.dim) });
    right(buf, size_end - 9, a.y, 9, "Size", bold(t.text));
    right(buf, share_end - 6, a.y, 6, "Share", fg(t.dim));
    right(buf, items_end - items_w, a.y, items_w, "Items", fg(t.dim));
    right(buf, end - age_w, a.y, age_w, "Changed", fg(t.dim));

    let Some(f) = app.files.folder() else { return };
    if app.rows.is_empty() {
        put(buf, a.x + 1, a.y + 1, a.width - 2, if filter { "Nothing matches. Esc clears the search." } else { "Nothing is in here." }, fg(t.dim));
    }
    let now = app.live.ts / 1000;
    let track = if t.ground == Color::Reset { t.faint } else { mix(t.dim, t.ground, 0.84) };
    let mut hits = Vec::new();
    for i in 0..app.page {
        let at = app.offset + i;
        let Some(n) = app.rows.get(at).and_then(|r| if let Row::File(k) = r { f.kids.get(*k) } else { None }) else { break };
        let y = a.y + 1 + i as u16;
        let line = row(a, y);
        let folder = n.kind == Kind::Folder;
        if at == app.sel {
            buf.set_style(line, Style::new().bg(t.select));
        }
        if !n.kids.is_empty() {
            put(buf, a.x + 1, y, 1, "▸", fg(t.dim));
        }
        let room = name_w.saturating_sub(3);
        put(buf, a.x + 3, y, room, &shorten(&label(n), room as usize), if folder { bold(t.text) } else { fg(t.dim) });
        right(buf, size_end - 9, y, 9, &bytes(n.size), if folder { bold(t.disk) } else { fg(t.disk) });
        let share = n.size as f64 / f.size.max(1) as f64;
        put(buf, bar_x, y, bar_w, &"━".repeat(bar_w as usize), fg(track));
        put(buf, bar_x, y, bar_w, &"━".repeat((share * bar_w as f64).round() as usize), fg(t.disk));
        right(buf, share_end - 6, y, 6, &if share >= 0.001 { format!("{:.1}%", share * 100.0) } else { "·".into() }, fg(t.text));
        if folder {
            right(buf, items_end - items_w, y, items_w, &thousands(n.items), fg(t.dim));
        }
        right(buf, end - age_w, y, age_w, &age(n.modified, now), fg(t.dim));
        hits.push((line, Hit::Row(at)));
        if at == app.sel && t.ground == Color::Reset {
            buf.set_style(line, Style::new().fg(Color::Black).bg(Color::Gray));
        }
    }
    let left = below(app);
    if more && left > 0 {
        put(buf, a.x + 1, a.y + 1 + app.page as u16, a.width - 2, &format!("and {} more", thousands(left as u64)), fg(t.dim));
    }
    app.hits.extend(hits);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_read_well() {
        assert_eq!([0, 999, 1000, 5_940_388].map(thousands), ["0", "999", "1,000", "5,940,388"]);
        let now = 1_767_000_000;
        assert_eq!([0, 1, 59, 90, 800].map(|d| age(now - d * 86_400, now)), ["today", "1 day", "59 days", "3 months", "2 years"]);
        assert_eq!(age(0, now), "");
    }
}
