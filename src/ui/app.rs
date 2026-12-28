//! What the screen is showing, and how keys and the mouse change it. No drawing here.
use super::files::Files;
use super::theme::Theme;
use super::tour::Step;
use super::who::{self, Then, Who};
use super::windows::{self, Details};
use crate::actions::{ProcAction, UnitAction};
use crate::alerts::{Engine, Event as Alert, Notifier};
use crate::collect::inspect::Facts;
use crate::config::Config;
use crate::group::{self, Group};
use crate::history::{Minute, Reader};
use crate::model::*;
use crate::scan::{Node, Progress};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::time::Instant;

/// How many readings stay in memory at full detail.
const RING: usize = 900;
/// A pause longer than this counts as not recording.
const GAP_MS: i64 = 15_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Focus {
    Overview,
    Cpu,
    Memory,
    Gpu,
    Network,
    Disk,
    /// A scan of what takes up the space.
    Files,
    Containers,
    Services,
    Alerts,
    /// Each processor thread, and each graphics card, with every figure there is.
    Threads,
    Cards,
}

/// What a block on the main screen shows. One of them is the big one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lead {
    Cpu,
    Mem,
    Gpu(usize),
    Disk,
}

impl Lead {
    pub fn sort(self) -> Sort {
        match self {
            Lead::Cpu => Sort::Cpu,
            Lead::Mem => Sort::Mem,
            Lead::Gpu(_) => Sort::Vram,
            Lead::Disk => Sort::Disk,
        }
    }

    pub fn focus(self) -> Focus {
        match self {
            Lead::Cpu => Focus::Cpu,
            Lead::Mem => Focus::Memory,
            Lead::Gpu(_) => Focus::Gpu,
            Lead::Disk => Focus::Disk,
        }
    }

    /// Its figure in one reading, 0-100.
    pub fn reading(self, s: &Snapshot) -> Option<f32> {
        match self {
            Lead::Cpu => (!s.is_blank()).then_some(s.cpu.percent),
            Lead::Mem => (!s.is_blank()).then(|| s.mem.percent()),
            Lead::Gpu(i) => s.gpus.get(i)?.percent,
            Lead::Disk => s.fullest().map(|d| d.percent()),
        }
    }

    pub fn minute(self, m: &Minute) -> Option<f32> {
        match self {
            Lead::Cpu => Some(m.cpu_max),
            Lead::Mem => Some(m.mem),
            // Older recordings only kept the busiest card.
            Lead::Gpu(_) if m.gpus.is_empty() => m.gpu_max,
            Lead::Gpu(i) => m.gpus.get(i).copied().flatten(),
            Lead::Disk => m.disk,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListMode {
    Apps,
    Flat,
    Tree,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sort {
    Cpu,
    Mem,
    Gpu,
    Vram,
    Disk,
    Name,
    Pid,
}

pub const SORTS: [Sort; 7] = [Sort::Cpu, Sort::Mem, Sort::Gpu, Sort::Vram, Sort::Disk, Sort::Name, Sort::Pid];

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    App(Arc<str>),
    Proc(u32, u64),
    Container(Arc<str>),
    Service(Arc<str>, bool),
    Piece(String),
    File(usize),
}

#[derive(Clone, Debug)]
pub enum Row {
    /// Position in `groups`, and whether it is open.
    Group(usize, bool),
    /// Position in the shown processes, depth, and whether hidden children exist.
    Proc { at: usize, depth: usize, folded: bool },
    Container(usize),
    Service(usize),
    /// Position in the lines of the view that says who uses what.
    Piece(usize),
    /// Position in the opened folder.
    File(usize),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hit {
    Row(usize),
    Sort(Sort),
    Focus(Focus),
    Block(Lead),
    /// A button that starts or opens a scan.
    Place(usize),
    Timeline { from: i64, to: i64, x: u16, w: u16 },
    /// Inside an open window, and one of the lines in it.
    Window,
    Pick(usize),
    /// The next step of the tour, or the way out of it.
    Tour(bool),
}

#[derive(Clone, Debug)]
pub enum Target {
    Procs(String, Vec<Proc>),
    Container(Container),
    Service(Service),
}

#[derive(Clone, Copy, Debug)]
pub enum Action {
    Proc(ProcAction),
    Unit(UnitAction),
}

#[derive(Clone, Debug)]
pub enum Popup {
    Help,
    Details(Box<Details>),
    Search { text: String, at: usize },
    Settings { at: usize },
    Menu { target: Target, items: Vec<(Action, &'static str)>, at: usize },
    Confirm { target: Target, action: Action, name: &'static str },
}

/// Who is saving history.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Recording {
    #[default]
    Off,
    Here,
    /// The background recorder or another window, which then also sends the alerts.
    Elsewhere,
    Failed,
}

pub enum Msg {
    Snapshot(Box<Snapshot>, Recording),
    Input(crossterm::event::Event),
    Done(Result<String, String>),
    /// What was found out about the process that details were asked for.
    Facts((u32, u64), Facts),
    /// A scan has ended. Without a result when it was stopped.
    Scanned(Arc<Progress>, Option<Node>),
    /// Only draws again.
    Tick,
}

/// Timeline lengths, in minutes.
pub const RANGES: [(i64, &str); 5] = [(5, "5 min"), (60, "1 hour"), (6 * 60, "6 hours"), (24 * 60, "1 day"), (7 * 24 * 60, "7 days")];

pub struct App {
    pub cfg: Config,
    pub host: String,
    pub theme: Theme,
    pub ring: VecDeque<Arc<Snapshot>>,
    pub live: Arc<Snapshot>,
    /// Looking at the past when set.
    pub view: Option<i64>,
    pub shown: Arc<Snapshot>,
    /// Readings leading up to `view` when it is older than the ring.
    past: Vec<Arc<Snapshot>>,
    pub reader: Option<Reader>,
    pub minutes: Vec<Minute>,
    pub range: usize,
    pub focus: Focus,
    /// The past can be made up on request instead of read from history.
    pub demo: bool,
    /// The big block, once one was chosen.
    chosen: Option<Lead>,
    pub mode: ListMode,
    pub sort: Sort,
    pub reverse: bool,
    overview_sort: (Sort, bool),
    pub filter: String,
    pub typing: bool,
    pub per_core: bool,
    open: HashSet<Arc<str>>,
    folded: HashSet<(u32, u64)>,
    pub groups: Vec<Group>,
    pub who: Who,
    pub files: Files,
    /// Earlier readings that were looked up, by how many minutes back and from which minute.
    pub found: Vec<(i64, i64, Option<Then>)>,
    pub rows: Vec<Row>,
    pub sel: usize,
    key: Option<Key>,
    pub offset: usize,
    pub page: usize,
    pub popup: Option<Popup>,
    pub tour: Option<Step>,
    pub msg: Option<(String, bool, Instant)>,
    pub engine: Engine,
    pub notifier: Notifier,
    pub events: Vec<Alert>,
    pub activity: HashMap<Arc<str>, VecDeque<f32>>,
    pub hits: Vec<(Rect, Hit)>,
    pub recording: Recording,
    pub quit: bool,
    pub refresh_ms: Arc<AtomicU64>,
    pub tx: Sender<Msg>,
}

impl App {
    pub fn new(cfg: Config, theme: Theme, reader: Option<Reader>, tx: Sender<Msg>) -> Self {
        let minutes = reader.as_ref().map(|r| r.minutes()).unwrap_or_default();
        App {
            engine: Engine::new(&cfg.alerts.rules),
            notifier: Notifier::new(&cfg.alerts),
            refresh_ms: Arc::new(AtomicU64::new(cfg.refresh_ms)),
            cfg,
            host: sysinfo::System::host_name().unwrap_or_default(),
            theme,
            ring: VecDeque::new(),
            live: Arc::default(),
            view: None,
            shown: Arc::default(),
            past: Vec::new(),
            reader,
            minutes,
            range: 1,
            focus: Focus::Overview,
            demo: false,
            chosen: None,
            mode: ListMode::Apps,
            sort: Sort::Mem,
            reverse: false,
            overview_sort: (Sort::Mem, false),
            filter: String::new(),
            typing: false,
            per_core: false,
            open: HashSet::new(),
            folded: HashSet::new(),
            groups: Vec::new(),
            who: Who::default(),
            files: Files::default(),
            found: Vec::new(),
            rows: Vec::new(),
            sel: 0,
            key: None,
            offset: 0,
            page: 10,
            popup: None,
            tour: None,
            msg: None,
            events: Vec::new(),
            activity: HashMap::new(),
            hits: Vec::new(),
            recording: Recording::Off,
            quit: false,
            tx,
        }
    }

    pub fn handle(&mut self, m: Msg) {
        match m {
            Msg::Snapshot(s, recording) => {
                self.recording = recording;
                self.take(*s);
            }
            Msg::Input(crossterm::event::Event::Key(k)) if k.kind != crossterm::event::KeyEventKind::Release => self.on_key(k),
            Msg::Input(crossterm::event::Event::Mouse(m)) => self.on_mouse(m),
            Msg::Input(_) | Msg::Tick => {}
            Msg::Scanned(p, n) => self.scanned(&p, n),
            Msg::Done(Ok(s)) => self.say(s, false),
            Msg::Done(Err(s)) => self.say(s, true),
            Msg::Facts(id, f) => {
                if let Some(Popup::Details(d)) = &mut self.popup
                    && d.ids[0] == id {
                        d.facts = Some(f);
                    }
            }
        }
    }

    /// Opens the screen chosen in the settings.
    pub fn begin(&mut self) {
        match self.cfg.start.as_str() {
            "memory" => self.go(Focus::Memory),
            "grew" => self.toggle_grew(),
            "processor" => self.go(Focus::Cpu),
            "gpu" => self.go(Focus::Gpu),
            _ => {}
        }
    }

    pub fn degrees(&self, c: f32) -> String {
        if self.cfg.temperature == "f" { format!("{:.0}°F", c * 1.8 + 32.0) } else { format!("{c:.0}°C") }
    }

    pub fn say(&mut self, s: impl Into<String>, bad: bool) {
        self.msg = Some((s.into(), bad, Instant::now()));
    }

    /// Starts with what was already being recorded, so graphs aren't empty at first.
    pub fn preload(&mut self, now: i64) {
        let Some(r) = &mut self.reader else { return };
        let mut next = now;
        let mut recent = VecDeque::new();
        // Stop at the first gap, because graphs show readings side by side.
        for s in r.range(now - RING as i64 * 1000, now).into_iter().rev() {
            if next - s.ts > GAP_MS {
                break;
            }
            next = s.ts;
            recent.push_front(s);
        }
        self.ring = recent;
    }

    pub fn take(&mut self, s: Snapshot) {
        for e in self.engine.check(&s) {
            self.say(format!("{}: {}", e.rule, e.text), e.firing);
            if self.recording != Recording::Elsewhere {
                self.notifier.send(e.clone());
            }
            self.events.insert(0, e);
            self.events.truncate(200);
        }
        let mut seen = HashSet::new();
        for g in group::by_app(&s.procs) {
            let a = self.activity.entry(g.app.clone()).or_default();
            a.push_back(g.cpu);
            if a.len() > 16 {
                a.pop_front();
            }
            seen.insert(g.app);
        }
        self.activity.retain(|k, _| seen.contains(k));

        // The timeline's newest minute is still filling up.
        let m = Minute::of(&s);
        match self.minutes.last_mut() {
            Some(l) if l.ts / 60_000 == m.ts / 60_000 => l.raise(&m),
            _ => self.minutes.push(m),
        }
        self.ring.push_back(Arc::new(s.for_history()));
        if self.ring.len() > RING {
            self.ring.pop_front();
        }
        let first = self.live.ts == 0;
        self.live = Arc::new(s);
        if self.view.is_none() {
            self.shown = self.live.clone();
            if first {
                // The list starts out sorted by the big block, once it is known which that is.
                self.chosen = windows::first_lead(&self.cfg, &self.shown, &self.order());
                self.sort = self.lead().sort();
                self.overview_sort = (self.sort, false);
            }
            self.rebuild();
        }
    }

    /// The blocks in the order of their keys. A card with its own memory comes first;
    /// a built-in one comes after the processor.
    pub fn order(&self) -> Vec<Lead> {
        // The blocks stay where they are at a time without a recording.
        let s = if self.shown.is_blank() { &self.live } else { &self.shown };
        let (own, shared): (Vec<usize>, Vec<usize>) = (0..s.gpus.len()).partition(|i| s.gpus[*i].mem_total.is_some());
        let mut v: Vec<Lead> = own.into_iter().chain(shared).map(Lead::Gpu).collect();
        let main_card = v.first().is_some_and(|l| matches!(l, Lead::Gpu(i) if s.gpus[*i].mem_total.is_some()));
        v.insert(main_card as usize, Lead::Cpu);
        v.push(Lead::Mem);
        if !s.disks.is_empty() {
            v.push(Lead::Disk);
        }
        v
    }

    pub fn lead(&self) -> Lead {
        let order = self.order();
        self.chosen.filter(|l| order.contains(l)).unwrap_or(order[0])
    }

    pub fn set_lead(&mut self, l: Lead) {
        if self.focus != Focus::Overview {
            self.set_focus(Focus::Overview);
        }
        self.chosen = Some(l);
        self.sort = l.sort();
        self.reverse = false;
        self.to_top();
    }

    /// Selects the first line.
    pub fn to_top(&mut self) {
        self.key = None;
        self.sel = 0;
        self.offset = 0;
        self.rebuild();
    }

    /// Recent readings in `n` columns of a few seconds each, newest last, and the time they
    /// cover. Columns follow the clock, so they keep their values as new readings arrive.
    pub fn recent(&self, n: usize, f: impl Fn(&Snapshot) -> Option<f32>) -> (Vec<Option<f32>>, i64) {
        let end = self.shown.ts;
        let (each, from): (i64, Vec<&Arc<Snapshot>>) = if self.past.is_empty() { (3000, self.ring.iter().rev().collect()) } else { (5000, self.past.iter().rev().collect()) };
        let mut sums = vec![(0.0, 0); n];
        let mut oldest = end;
        for s in from.into_iter().filter(|s| s.ts <= end) {
            let back = (end / each - s.ts / each) as usize;
            if back >= n {
                break;
            }
            if let Some(v) = f(s) {
                let c: &mut (f32, u32) = &mut sums[n - 1 - back];
                *c = (c.0 + v, c.1 + 1);
                oldest = s.ts;
            }
        }
        let mut v: Vec<Option<f32>> = sums.into_iter().map(|(sum, k)| (k > 0).then_some(sum / k as f32)).collect();
        // A slow refresh leaves columns without a reading; carry the last one over.
        for i in 1..n {
            v[i] = v[i].or(v[i - 1]);
        }
        (v, end - oldest)
    }

    /// The last `n` readings up to the moment being shown.
    pub fn series(&self, n: usize, f: impl Fn(&Snapshot) -> Option<f32>) -> Vec<Option<f32>> {
        let end = self.shown.ts;
        let mut v: Vec<Option<f32>> = if self.past.is_empty() {
            self.ring.iter().rev().filter(|s| s.ts <= end).take(n).map(|s| f(s)).collect()
        } else {
            self.past.iter().rev().filter(|s| s.ts <= end).take(n).map(|s| f(s)).collect()
        };
        v.reverse();
        v
    }

    // ---- looking back in time ----

    pub fn oldest(&self) -> i64 {
        let ring = self.ring.front().map_or(self.live.ts, |s| s.ts);
        self.minutes.first().map_or(ring, |m| m.ts.min(ring))
    }

    /// The span the timeline covers. It follows the moment being shown when that is older.
    pub fn window(&self) -> (i64, i64) {
        let len = RANGES[self.range].0 * 60_000;
        let now = self.live.ts;
        match self.view {
            Some(v) if v < now - len => (v - len / 2, v + len / 2),
            _ => (now - len, now),
        }
    }

    pub fn seek(&mut self, ts: i64) {
        let now = self.live.ts;
        if ts >= now {
            return self.go_live();
        }
        let ts = ts.max(self.oldest());
        let found = match self.ring.front() {
            Some(f) if ts >= f.ts => {
                self.past.clear();
                self.ring.iter().rev().find(|s| s.ts <= ts).cloned()
            }
            _ => {
                if self.demo {
                    self.past = (0..180).rev().map(|i| Arc::new(super::demo::snapshot(ts - i * 5000))).collect();
                    self.past.last().cloned()
                } else if let Some(r) = &mut self.reader {
                    let hit = r.at(ts, 90_000);
                    if let Some(h) = &hit {
                        self.past = r.range(h.ts - 15 * 60_000, h.ts);
                    }
                    hit
                } else {
                    return self.say("Going back further needs history to be switched on", false);
                }
            }
        };
        match found {
            Some(s) => {
                self.view = Some(ts);
                self.shown = s;
                self.rebuild();
            }
            None => {
                self.view = Some(ts);
                self.past.clear();
                self.shown = Arc::new(Snapshot { ts, ..Default::default() });
                self.rebuild();
                self.say("Nothing was recorded at that time", false);
            }
        }
    }

    pub fn go_live(&mut self) {
        self.view = None;
        self.past.clear();
        self.shown = self.live.clone();
        self.rebuild();
    }

    fn step(&mut self, columns: i64) {
        let (a, b) = self.window();
        let col = ((b - a) / 100).max(1000);
        self.seek(self.view.unwrap_or(self.live.ts) + columns * col);
    }

    /// Minutes that stand out from the rest, one per episode.
    pub fn spikes(minutes: &[Minute]) -> Vec<i64> {
        if minutes.len() < 3 {
            return Vec::new();
        }
        let v: Vec<f32> = minutes.iter().map(|m| m.cpu_max.max(m.gpu_max.unwrap_or(0.0))).collect();
        let mean = v.iter().sum::<f32>() / v.len() as f32;
        let dev = (v.iter().map(|x| (x - mean).powi(2)).sum::<f32>() / v.len() as f32).sqrt();
        let limit = (mean + 1.5 * dev).clamp(40.0, 95.0);
        let mut out: Vec<(i64, f32)> = Vec::new();
        let mut last = None;
        for (i, x) in v.iter().enumerate().filter(|(_, x)| **x >= limit) {
            // Neighbouring minutes are one episode, marked at its highest point.
            match out.last_mut() {
                Some(o) if last == Some(i - 1) => {
                    if *x > o.1 {
                        *o = (minutes[i].ts, *x);
                    }
                }
                _ => out.push((minutes[i].ts, *x)),
            }
            last = Some(i);
        }
        out.into_iter().map(|o| o.0).collect()
    }

    fn jump_spike(&mut self, back: bool) {
        let at = self.view.unwrap_or(self.live.ts);
        let spikes = Self::spikes(&self.minutes);
        let minute = |t: i64| t / 60_000;
        let hit = if back { spikes.iter().rev().find(|t| minute(**t) < minute(at)) } else { spikes.iter().find(|t| minute(**t) > minute(at)) };
        let Some(&t) = hit else {
            return self.say(if back { "No earlier spike" } else { "No later spike" }, false);
        };
        // Land on the busiest reading within that minute.
        let start = minute(t) * 60_000;
        let load = |s: &Snapshot| s.cpu.percent.max(s.gpu_max().unwrap_or(0.0));
        let mut near: Vec<Arc<Snapshot>> = self.ring.iter().filter(|s| s.ts >= start && s.ts < start + 60_000).cloned().collect();
        if near.is_empty() {
            near = if self.demo { (0..60).map(|i| Arc::new(super::demo::snapshot(start + i * 1000))).collect() } else { self.reader.as_mut().map(|r| r.range(start, start + 60_000)).unwrap_or_default() };
        }
        let ts = near.iter().max_by(|a, b| load(a).total_cmp(&load(b))).map_or(t, |s| s.ts);
        self.seek(ts);
    }

    // ---- the list ----

    pub fn matches(&self, p: &Proc) -> bool {
        if self.focus == Focus::Cards && p.gpu < 0.05 && p.vram == 0 {
            return false;
        }
        let f = self.filter.to_lowercase();
        f.is_empty() || [&p.name, &p.app, &p.label, &p.cmd, &p.user].iter().any(|s| s.to_lowercase().contains(&f)) || p.pid.to_string() == f
    }

    pub fn rebuild(&mut self) {
        let snap = self.shown.clone();
        let mut rows = Vec::new();
        match self.focus {
            Focus::Containers => {
                let f = self.filter.to_lowercase();
                rows.extend((0..snap.containers.len()).filter(|i| {
                    let c = &snap.containers[*i];
                    f.is_empty() || c.name.to_lowercase().contains(&f) || c.image.to_lowercase().contains(&f)
                }).map(Row::Container));
            }
            Focus::Services => {
                let f = self.filter.to_lowercase();
                rows.extend((0..snap.services.len()).filter(|i| {
                    let s = &snap.services[*i];
                    f.is_empty() || s.name.to_lowercase().contains(&f) || s.description.to_lowercase().contains(&f)
                }).map(Row::Service));
            }
            Focus::Alerts | Focus::Network => {}
            Focus::Files => self.file_rows(&mut rows),
            f if who::is_view(f) => self.who_rows(&mut rows),
            _ => self.process_rows(&snap, &mut rows),
        }
        self.rows = rows;
        // Stay on the same item as the order changes around it.
        if let Some(i) = self.key.as_ref().and_then(|k| self.rows.iter().position(|r| self.key_of(r).as_ref() == Some(k))) {
            self.sel = i;
        }
        self.sel = self.sel.min(self.rows.len().saturating_sub(1));
        self.keep_visible();
    }

    fn process_rows(&mut self, snap: &Snapshot, rows: &mut Vec<Row>) {
        let picked: Vec<usize> = (0..snap.procs.len()).filter(|i| self.matches(&snap.procs[*i])).collect();
        let (sort, rev) = (self.sort, self.reverse);
        // Large first for numbers, A first for names.
        let order = move |o: std::cmp::Ordering| if rev != matches!(sort, Sort::Name | Sort::Pid) { o } else { o.reverse() };
        let by_proc = |a: &usize, b: &usize| {
            let (a, b) = (&snap.procs[*a], &snap.procs[*b]);
            let o = match sort {
                Sort::Cpu => a.cpu.total_cmp(&b.cpu),
                Sort::Mem => a.mem.cmp(&b.mem),
                Sort::Gpu => a.gpu.total_cmp(&b.gpu),
                Sort::Vram => a.vram.cmp(&b.vram),
                Sort::Disk => (a.read_bps + a.write_bps).cmp(&(b.read_bps + b.write_bps)),
                Sort::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
                Sort::Pid => a.pid.cmp(&b.pid),
            };
            order(o).then(b.mem.cmp(&a.mem)).then(a.pid.cmp(&b.pid))
        };
        match self.mode {
            ListMode::Flat => {
                let mut v = picked;
                v.sort_by(by_proc);
                rows.extend(v.into_iter().map(|at| Row::Proc { at, depth: 0, folded: false }));
            }
            ListMode::Apps => {
                let subset: Vec<Proc> = picked.iter().map(|i| snap.procs[*i].clone()).collect();
                let mut groups = group::by_app(&subset);
                for g in &mut groups {
                    for m in &mut g.members {
                        *m = picked[*m];
                    }
                    g.members.sort_by(by_proc);
                }
                // Averaging keeps rows from jumping around every second.
                let calm = |g: &Group| match self.activity.get(&g.app) {
                    Some(a) if self.view.is_none() && !a.is_empty() => {
                        let n = a.len().min(5);
                        a.iter().rev().take(n).sum::<f32>() / n as f32
                    }
                    _ => g.cpu,
                };
                groups.sort_by(|a, b| {
                    let o = match sort {
                        Sort::Cpu => calm(a).total_cmp(&calm(b)),
                        Sort::Mem => a.mem.cmp(&b.mem),
                        Sort::Gpu => a.gpu.total_cmp(&b.gpu),
                        Sort::Vram => a.vram.cmp(&b.vram),
                        Sort::Disk => a.io.cmp(&b.io),
                        Sort::Name => a.app.to_lowercase().cmp(&b.app.to_lowercase()),
                        Sort::Pid => a.members.len().cmp(&b.members.len()).reverse(),
                    };
                    order(o).then(b.mem.cmp(&a.mem)).then(a.app.cmp(&b.app))
                });
                for (i, g) in groups.iter().enumerate() {
                    let open = g.members.len() > 1 && self.open.contains(&g.app);
                    rows.push(Row::Group(i, open));
                    if open {
                        rows.extend(g.members.iter().map(|at| Row::Proc { at: *at, depth: 1, folded: false }));
                    }
                }
                self.groups = groups;
            }
            ListMode::Tree => {
                let shown: HashSet<u32> = picked.iter().map(|i| snap.procs[*i].pid).collect();
                let mut kids: HashMap<u32, Vec<usize>> = HashMap::new();
                let mut roots = Vec::new();
                for i in picked {
                    let p = &snap.procs[i];
                    if p.ppid != p.pid && shown.contains(&p.ppid) { kids.entry(p.ppid).or_default().push(i) } else { roots.push(i) }
                }
                roots.sort_by(by_proc);
                for v in kids.values_mut() {
                    v.sort_by(by_proc);
                }
                let mut stack: Vec<(usize, usize)> = roots.into_iter().rev().map(|i| (i, 0)).collect();
                while let Some((at, depth)) = stack.pop() {
                    let p = &snap.procs[at];
                    let mine = kids.remove(&p.pid).unwrap_or_default();
                    let folded = !mine.is_empty() && self.folded.contains(&(p.pid, p.start));
                    rows.push(Row::Proc { at, depth, folded });
                    if !folded {
                        stack.extend(mine.into_iter().rev().map(|i| (i, depth + 1)));
                    }
                }
            }
        }
    }

    fn key_of(&self, r: &Row) -> Option<Key> {
        let s = &self.shown;
        Some(match r {
            Row::Group(i, _) => Key::App(self.groups.get(*i)?.app.clone()),
            Row::Proc { at, .. } => s.procs.get(*at).map(|p| Key::Proc(p.pid, p.start))?,
            Row::Container(i) => Key::Container(s.containers.get(*i)?.id.clone()),
            Row::Service(i) => s.services.get(*i).map(|v| Key::Service(v.name.clone(), v.user))?,
            Row::Piece(i) => Key::Piece(self.who.lines.get(*i)?.key.clone()),
            Row::File(i) => Key::File(*i),
        })
    }

    pub fn select(&mut self, i: usize) {
        self.files.button = None;
        self.sel = i.min(self.rows.len().saturating_sub(1));
        self.key = self.rows.get(self.sel).and_then(|r| self.key_of(r));
        self.keep_visible();
    }

    pub fn keep_visible(&mut self) {
        let page = self.page.max(1);
        if self.sel < self.offset {
            self.offset = self.sel;
        } else if self.sel >= self.offset + page {
            self.offset = self.sel + 1 - page;
        }
        self.offset = self.offset.min(self.rows.len().saturating_sub(page));
    }

    fn set_focus(&mut self, f: Focus) {
        // Pressing the same key again goes back.
        if self.focus != f {
            self.go(f);
        } else if self.who.path.is_empty() {
            self.go(Focus::Overview);
        } else {
            self.who.path.clear();
            self.to_top();
        }
    }

    pub fn go(&mut self, f: Focus) {
        if self.focus == Focus::Overview {
            self.overview_sort = (self.sort, self.reverse);
        }
        let sort = match f {
            Focus::Cpu | Focus::Threads => Some(Sort::Cpu),
            Focus::Memory => Some(Sort::Mem),
            Focus::Gpu | Focus::Cards => Some(Sort::Vram),
            Focus::Disk => Some(Sort::Disk),
            _ => None,
        };
        (self.sort, self.reverse) = sort.map_or(self.overview_sort, |s| (s, false));
        self.focus = f;
        self.files.button = (f == Focus::Disk).then_some(0);
        self.who.path.clear();
        self.who.grew = false;
        self.filter.clear();
        self.to_top();
    }

    fn set_sort(&mut self, s: Sort) {
        self.reverse = self.sort == s && !self.reverse;
        self.sort = s;
        self.rebuild();
    }

    fn toggle_row(&mut self) {
        match self.rows.get(self.sel).cloned() {
            Some(Row::Group(i, _)) => {
                let g = &self.groups[i];
                if g.members.len() == 1 {
                    return self.open_details(false);
                }
                let app = g.app.clone();
                if !self.open.remove(&app) {
                    self.open.insert(app);
                }
                self.key = self.key_of(&Row::Group(i, false));
                self.rebuild();
            }
            Some(Row::Proc { at, .. }) if self.mode == ListMode::Tree => {
                let p = &self.shown.procs[at];
                let (k, has_kids) = ((p.pid, p.start), self.shown.procs.iter().any(|c| c.ppid == p.pid));
                if !has_kids {
                    return self.open_details(false);
                }
                if !self.folded.remove(&k) {
                    self.folded.insert(k);
                }
                self.key = Some(Key::Proc(k.0, k.1));
                self.rebuild();
            }
            Some(Row::Proc { .. }) => self.open_details(false),
            Some(Row::Piece(_)) => self.open_piece(),
            Some(Row::File(_)) => self.open_file(),
            Some(Row::Container(_) | Row::Service(_)) => self.open_menu(),
            None => {}
        }
    }

    pub fn open_menu(&mut self) {
        let s = self.shown.clone();
        let target = match self.rows.get(self.sel) {
            Some(Row::Group(i, _)) => {
                let g = &self.groups[*i];
                Target::Procs(g.app.to_string(), g.members.iter().map(|m| s.procs[*m].clone()).collect())
            }
            Some(Row::Proc { at, .. }) => Target::Procs(s.procs[*at].name.to_string(), vec![s.procs[*at].clone()]),
            Some(Row::Container(i)) => Target::Container(s.containers[*i].clone()),
            Some(Row::Service(i)) => Target::Service(s.services[*i].clone()),
            Some(Row::Piece(i)) => match self.who.piece(*i).filter(|p| !p.at.is_empty()) {
                Some(p) => Target::Procs(p.name.to_string(), p.at.iter().map(|m| s.procs[*m].clone()).collect()),
                None => return self.say("There is no program to act on here", false),
            },
            Some(Row::File(_)) | None => return,
        };
        self.offer(target);
    }

    /// Asks what to do with something.
    pub fn offer(&mut self, target: Target) {
        if self.cfg.read_only {
            return self.say("Read-only mode: actions are off", false);
        }
        if self.view.is_some() {
            return self.say("You are looking at the past. Press L to return to now first", false);
        }
        let items = match &target {
            Target::Procs(..) => ProcAction::ALL.iter().map(|(a, n)| (Action::Proc(*a), *n)).collect(),
            Target::Container(Container { running, .. }) | Target::Service(Service { running, .. }) => {
                UnitAction::ALL.iter().filter(|(a, _)| (*a == UnitAction::Start) != *running).map(|(a, n)| (Action::Unit(*a), *n)).collect()
            }
        };
        self.popup = Some(Popup::Menu { target, items, at: 0 });
    }

    fn perform(&mut self, target: Target, action: Action, name: &'static str) {
        self.say("Working…", false);
        let tx = self.tx.clone();
        // Stopping a container can take ten seconds, so never do it on the display's thread.
        std::thread::spawn(move || {
            let r = match (&target, action) {
                (Target::Procs(app, v), Action::Proc(a)) => {
                    let errors: Vec<String> = v.iter().filter_map(|p| crate::actions::process(p, a).err()).map(|e| e.to_string()).collect();
                    match (v.len(), errors.len()) {
                        (1, 0) => Ok(format!("{} {app}", a.done())),
                        (n, 0) => Ok(format!("{} {app}, {n} processes", a.done())),
                        (1, _) => Err(errors[0].clone()),
                        (n, e) => Err(format!("{e} of {n} failed. First: {}", errors[0])),
                    }
                }
                (Target::Container(c), Action::Unit(a)) => crate::actions::container(c, a).map(|_| format!("{name}: {} done", c.name)).map_err(|e| format!("{}: {e}", c.name)),
                (Target::Service(s), Action::Unit(a)) => crate::actions::service(s, a).map(|_| format!("{name}: {} done", s.name)).map_err(|e| format!("{}: {e}", s.name)),
                _ => Err("that action doesn't apply here".into()),
            };
            tx.send(Msg::Done(r)).ok();
        });
    }

    // ---- input ----

    pub fn on_key(&mut self, k: KeyEvent) {
        if k.modifiers.contains(KeyModifiers::CONTROL) && k.code == KeyCode::Char('c') {
            self.quit = true;
            return;
        }
        if self.touring() {
            return self.tour_key(k.code);
        }
        if self.popup.is_some() {
            return self.popup_key(k);
        }
        if self.typing {
            match k.code {
                KeyCode::Esc => {
                    self.typing = false;
                    self.filter.clear();
                }
                KeyCode::Enter => self.typing = false,
                KeyCode::Backspace => {
                    self.filter.pop();
                }
                KeyCode::Up | KeyCode::Down => self.typing = false,
                KeyCode::Char(c) => self.filter.push(c),
                _ => {}
            }
            return self.to_top();
        }
        if self.files_key(k.code) {
            return;
        }
        let view = who::is_view(self.focus);
        let big = if k.modifiers.contains(KeyModifiers::SHIFT) { 10 } else { 1 };
        match k.code {
            KeyCode::Char('q') => self.quit = true,
            KeyCode::Esc => {
                if !self.filter.is_empty() {
                    self.filter.clear();
                    self.rebuild();
                } else if view && self.close_piece() {
                } else if self.view.is_some() {
                    self.go_live();
                } else if self.focus != Focus::Overview {
                    self.go(Focus::Overview);
                } else {
                    self.open_search();
                }
            }
            KeyCode::Char(n @ '1'..='9') => {
                if let Some(l) = self.order().get(n as usize - '1' as usize) {
                    self.set_lead(*l);
                }
            }
            KeyCode::Char('c') => self.set_focus(Focus::Cpu),
            KeyCode::Char('m') => self.set_focus(Focus::Memory),
            KeyCode::Char('g') => self.set_focus(Focus::Gpu),
            KeyCode::Char('n') => self.set_focus(Focus::Network),
            KeyCode::Char('d') => self.set_focus(Focus::Disk),
            KeyCode::Char('o') => self.set_focus(Focus::Containers),
            KeyCode::Char('s') => self.set_focus(Focus::Services),
            KeyCode::Char('a') => self.set_focus(Focus::Alerts),
            KeyCode::Char('C') => self.set_focus(Focus::Threads),
            KeyCode::Char('G') => self.set_focus(Focus::Cards),
            KeyCode::Char('w') => self.toggle_grew(),
            KeyCode::Char(':') => self.open_search(),
            KeyCode::Char(',') => self.popup = Some(Popup::Settings { at: 0 }),
            KeyCode::Up | KeyCode::Char('k') => self.select(self.sel.saturating_sub(1)),
            KeyCode::Down | KeyCode::Char('j') => self.select(self.sel + 1),
            KeyCode::PageUp => self.select(self.sel.saturating_sub(self.page)),
            KeyCode::PageDown => self.select(self.sel + self.page),
            KeyCode::Home => self.select(0),
            KeyCode::End => self.select(usize::MAX),
            KeyCode::Enter => self.toggle_row(),
            KeyCode::Char('i') => self.open_details(true),
            KeyCode::Char('x') | KeyCode::Delete => self.open_menu(),
            KeyCode::Char('/') | KeyCode::Char('f') => {
                self.typing = true;
                // Searches everything, not only what is open.
                if view && !self.who.path.is_empty() {
                    self.who.path.clear();
                    self.to_top();
                }
            }
            // These change the list of the other screens.
            KeyCode::Char('v' | 'r' | 'p') | KeyCode::Tab | KeyCode::BackTab if view => {}
            KeyCode::Char('v') => {
                self.mode = match self.mode {
                    ListMode::Apps => ListMode::Flat,
                    ListMode::Flat => ListMode::Tree,
                    ListMode::Tree => ListMode::Apps,
                };
                self.key = None;
                self.rebuild();
            }
            KeyCode::Tab | KeyCode::BackTab => {
                let i = SORTS.iter().position(|s| *s == self.sort).unwrap_or(0);
                let n = SORTS.len();
                self.sort = SORTS[if k.code == KeyCode::Tab { (i + 1) % n } else { (i + n - 1) % n }];
                self.reverse = false;
                self.rebuild();
            }
            KeyCode::Char('r') => {
                self.reverse = !self.reverse;
                self.rebuild();
            }
            KeyCode::Char('p') => self.per_core = !self.per_core,
            KeyCode::Left => self.step(-big),
            KeyCode::Right => self.step(big),
            KeyCode::Char('[') => self.jump_spike(true),
            KeyCode::Char(']') => self.jump_spike(false),
            KeyCode::Char(' ') => {
                if self.view.is_some() { self.go_live() } else { self.step(-1) }
            }
            KeyCode::Char('L') | KeyCode::Char('l') => self.go_live(),
            KeyCode::Char('z') if view && self.who.grew => self.next_span(),
            KeyCode::Char('z') => self.range = (self.range + 1) % RANGES.len(),
            KeyCode::Char('Z') => self.range = (self.range + RANGES.len() - 1) % RANGES.len(),
            KeyCode::Char('+') | KeyCode::Char('=') | KeyCode::Char('-') => {
                let ms = self.refresh_ms.load(Ordering::Relaxed) as i64;
                let ms = (ms + if k.code == KeyCode::Char('-') { -250 } else { 250 }).clamp(250, 10_000);
                self.refresh_ms.store(ms as u64, Ordering::Relaxed);
                self.say(format!("Refreshing every {:.2} s", ms as f32 / 1000.0), false);
            }
            KeyCode::Char('?') | KeyCode::Char('h') | KeyCode::F(1) => self.popup = Some(Popup::Help),
            _ => {}
        }
    }

    fn popup_key(&mut self, k: KeyEvent) {
        let Some(p) = self.popup.take() else { return };
        self.popup = match (p, k.code) {
            (Popup::Menu { target, items, at }, code) => {
                let n = items.len();
                match code {
                    KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('x') => None,
                    KeyCode::Up | KeyCode::Char('k') => Some(Popup::Menu { target, items, at: (at + n - 1) % n }),
                    KeyCode::Down | KeyCode::Char('j') => Some(Popup::Menu { target, items, at: (at + 1) % n }),
                    KeyCode::Enter => {
                        let (action, name) = items[at];
                        Some(Popup::Confirm { target, action, name })
                    }
                    _ => Some(Popup::Menu { target, items, at }),
                }
            }
            (Popup::Confirm { target, action, name }, code) => match code {
                KeyCode::Char('y') | KeyCode::Char('Y') => {
                    self.perform(target, action, name);
                    None
                }
                KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Char('q') | KeyCode::Esc => None,
                // Enter does nothing here, so pressing it twice can't end something by accident.
                _ => Some(Popup::Confirm { target, action, name }),
            },
            (Popup::Details(d), code) => return self.details_key(code, d),
            (Popup::Search { text, at }, code) => return self.search_key(code, text, at),
            (Popup::Settings { at }, code) => return self.settings_key(code, at),
            (Popup::Help, _) => None,
        };
    }

    fn popup_mouse(&mut self, kind: MouseEventKind, hit: Option<Hit>) {
        match (kind, hit, &mut self.popup) {
            (MouseEventKind::ScrollUp, _, Some(Popup::Search { .. } | Popup::Settings { .. })) => self.popup_key(KeyCode::Up.into()),
            (MouseEventKind::ScrollDown, _, Some(Popup::Search { .. } | Popup::Settings { .. })) => self.popup_key(KeyCode::Down.into()),
            (MouseEventKind::Down(MouseButton::Left), Some(Hit::Pick(i)), Some(Popup::Search { at, .. } | Popup::Menu { at, .. })) => {
                *at = i;
                self.popup_key(KeyCode::Enter.into());
            }
            (MouseEventKind::Down(MouseButton::Left), Some(Hit::Pick(i)), Some(Popup::Settings { at })) => {
                if *at == i { self.change(i, 1) } else { *at = i }
            }
            (_, _, Some(Popup::Confirm { .. })) | (_, Some(Hit::Window | Hit::Pick(_)), _) => {}
            (MouseEventKind::Down(_), ..) => self.popup = None,
            _ => {}
        }
    }

    pub fn on_mouse(&mut self, m: MouseEvent) {
        if self.touring() {
            return self.tour_mouse(m);
        }
        let at = (m.column, m.row);
        let hit = self.hits.iter().rev().find(|(r, _)| r.contains(at.into())).map(|h| h.1);
        if self.popup.is_some() {
            return self.popup_mouse(m.kind, hit);
        }
        match (m.kind, hit) {
            (MouseEventKind::ScrollUp, _) => self.select(self.sel.saturating_sub(3)),
            (MouseEventKind::ScrollDown, _) => self.select(self.sel + 3),
            (MouseEventKind::Down(MouseButton::Left), Some(Hit::Row(i))) => {
                if self.sel == i && self.key.is_some() { self.toggle_row() } else { self.select(i) }
            }
            (MouseEventKind::Down(MouseButton::Right), Some(Hit::Row(i))) => {
                self.select(i);
                self.open_menu();
            }
            (MouseEventKind::Down(MouseButton::Left), Some(Hit::Sort(s))) => self.set_sort(s),
            (MouseEventKind::Down(MouseButton::Left), Some(Hit::Focus(f))) => self.set_focus(f),
            (MouseEventKind::Down(MouseButton::Left), Some(Hit::Place(i))) => self.press_button(i),
            // Clicking the big block opens it.
            (MouseEventKind::Down(MouseButton::Left), Some(Hit::Block(l))) => {
                if l == self.lead() { self.set_focus(l.focus()) } else { self.set_lead(l) }
            }
            (MouseEventKind::Down(MouseButton::Left) | MouseEventKind::Drag(MouseButton::Left), Some(Hit::Timeline { from, to, x, w })) => {
                let part = (m.column.saturating_sub(x)) as f64 / w.max(1) as f64;
                let last = m.column + 1 >= x + w;
                self.seek(if last { i64::MAX } else { from + ((to - from) as f64 * part) as i64 });
            }
            _ => {}
        }
    }
}
