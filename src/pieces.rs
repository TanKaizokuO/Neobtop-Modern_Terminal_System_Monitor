//! Who uses what: every app with its parts and the programs it started, and how much
//! each of them changed since an earlier moment.
use crate::group::{owners, split};
use crate::model::{Proc, SMALL, Snapshot};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

#[derive(Clone, Debug, Default)]
pub struct Piece {
    /// Says which piece this is, from one reading to the next.
    pub key: String,
    pub name: Arc<str>,
    /// Set when the processes' own labels don't say it best.
    pub what: Option<String>,
    /// Positions in the snapshot's processes. Empty for one that has ended.
    pub at: Vec<usize>,
    pub cpu: f32,
    pub mem: u64,
    pub gpu: f32,
    pub vram: u64,
    pub card: Option<u8>,
    /// When its first process started, in Unix seconds.
    pub start: u64,
    /// Memory gained or lost since the earlier moment.
    pub change: i64,
    /// Nothing of it was there at the earlier moment.
    pub new: bool,
    /// The app itself, as opposed to what it started.
    pub own: bool,
    /// Use that belongs to no program.
    pub system: bool,
    pub kids: Vec<Piece>,
}

impl Piece {
    /// The smallest pieces inside, or the piece itself.
    pub fn leaves(&self) -> Vec<&Piece> {
        if self.kids.is_empty() { vec![self] } else { self.kids.iter().flat_map(|k| k.leaves()).collect() }
    }
}

/// The part of a process's memory that no other process shares.
fn private(p: &Proc) -> u64 {
    p.mem.saturating_sub(p.mem_shared)
}

/// Each process's own memory plus its part of what its app shares, so that any grouping
/// adds up to the same total as the list of apps.
pub fn fair(procs: &[Proc]) -> Vec<u64> {
    let mut apps: HashMap<&str, (u64, u64)> = HashMap::new();
    for p in procs {
        let a = apps.entry(&p.app).or_default();
        *a = (a.0.max(p.mem_shared), a.1 + p.mem_shared);
    }
    procs
        .iter()
        .map(|p| {
            let (largest, sum) = apps[&*p.app];
            private(p) + if sum > 0 { (largest as f64 * p.mem_shared as f64 / sum as f64) as u64 } else { 0 }
        })
        .collect()
}

struct All {
    /// First the ones that have ended since, then those of the snapshot.
    procs: Vec<Proc>,
    gone: usize,
    mem: Vec<u64>,
    change: Vec<i64>,
    new: Vec<bool>,
}

impl All {
    fn of(now: &Snapshot, then: Option<&Snapshot>) -> All {
        let id = |p: &Proc| (p.pid, p.start);
        let alive: HashSet<(u32, u64)> = now.procs.iter().map(id).collect();
        // Process 0 stands for all small ones together.
        let mut procs: Vec<Proc> = then.map(|t| t.procs.iter().filter(|p| p.pid != 0 && !alive.contains(&id(p))).cloned().collect()).unwrap_or_default();
        let gone = procs.len();
        let mut change: Vec<i64> = procs.iter().map(|p| -(private(p) as i64)).collect();
        let mut mem = vec![0; gone];
        let mut new = vec![false; gone];
        let before: HashMap<(u32, u64), u64> = then.map(|t| t.procs.iter().map(|p| (id(p), private(p))).collect()).unwrap_or_default();
        for (p, m) in now.procs.iter().zip(fair(&now.procs)) {
            let is_new = p.pid != 0 && then.is_some_and(|t| p.start as i64 * 1000 > t.ts);
            change.push(match (then, before.get(&id(p))) {
                (None, _) => 0,
                (_, Some(was)) => private(p) as i64 - *was as i64,
                _ if is_new => m as i64,
                // It ran but wasn't recorded, so it was small. Count only what is surely new.
                _ => private(p).saturating_sub(SMALL) as i64,
            });
            mem.push(m);
            new.push(is_new);
        }
        procs.extend(now.procs.iter().cloned());
        All { procs, gone, mem, change, new }
    }

    fn piece(&self, key: String, name: Arc<str>, members: &[usize]) -> Piece {
        let mut g = Piece { key, name, new: true, ..Default::default() };
        let mut top = 0;
        for &i in members {
            let p = &self.procs[i];
            g.change += self.change[i];
            g.new &= self.new[i];
            if i < self.gone {
                continue;
            }
            g.at.push(i - self.gone);
            g.mem += self.mem[i];
            g.cpu += p.cpu;
            g.gpu += p.gpu;
            g.vram += p.vram;
            if p.card.is_some() && (g.card.is_none() || p.vram > top) {
                (g.card, top) = (p.card, p.vram);
            }
            if p.start > 0 && (g.start == 0 || p.start < g.start) {
                g.start = p.start;
            }
        }
        g
    }

    /// The parts of an app, or of one time it was started: its own processes by what they
    /// do, then each program working for it.
    fn parts(&self, key: &str, app: &Arc<str>, members: &[usize]) -> Vec<Piece> {
        let (own, helpers): (Vec<usize>, Vec<usize>) = members.iter().partition(|i| self.procs[**i].app == *app);
        let mut v = Vec::new();
        let by_label = split(own.iter().copied(), |i| {
            let p = &self.procs[i];
            // Pages differ too much in size to be shown as one.
            (p.label.clone(), if &*p.label == "web page" { p.pid } else { 0 })
        });
        let alone = by_label.len() == 1 && !helpers.is_empty();
        for ((label, pid), m) in by_label {
            let name = if alone || label.is_empty() { self.procs[m[0]].app.clone() } else { label.clone() };
            let mut g = self.piece(format!("{key}/{label}:{pid}"), name, &m);
            let program = &self.procs[m[0]].name;
            g.what = Some(if alone { "itself".into() } else if *program != *app && !label.is_empty() { program.to_string() } else { String::new() });
            g.own = alone;
            v.push(g);
        }
        for (name, m) in split(helpers.iter().copied(), |i| self.procs[i].app.clone()) {
            v.push(self.piece(format!("{key}/+{name}"), name, &m));
        }
        if v.len() > 1 { v } else { Vec::new() }
    }
}

/// `together` puts what an app started with that app; otherwise every program stands alone.
pub fn tree(now: &Snapshot, then: Option<&Snapshot>, together: bool) -> Vec<Piece> {
    let all = All::of(now, then);
    let owner = if together { owners(&all.procs) } else { (0..all.procs.len()).collect() };
    split(0..all.procs.len(), |i| all.procs[owner[i]].app.clone())
        .into_iter()
        .map(|(app, members)| {
            let mut g = all.piece(app.to_string(), app.clone(), &members);
            let helped = members.iter().any(|i| all.procs[*i].app != app);
            let sessions = split(members.iter().copied(), |i| owner[i]);
            g.kids = if helped && sessions.len() > 1 {
                sessions
                    .into_iter()
                    .map(|(o, m)| {
                        let p = &all.procs[o];
                        let key = format!("{app}/{}-{}", p.pid, p.start);
                        let mut s = all.piece(key.clone(), if p.label.is_empty() { app.clone() } else { p.label.clone() }, &m);
                        s.kids = all.parts(&key, &app, &m);
                        s.what = Some("session".into());
                        s.own = s.kids.is_empty();
                        s
                    })
                    .collect()
            } else {
                all.parts(&app, &app, &members)
            };
            g
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const MB: u64 = 1 << 20;

    fn p(pid: u32, ppid: u32, app: &str, label: &str, mem: u64) -> Proc {
        Proc { pid, ppid, app: app.into(), name: app.into(), cmd: app.into(), label: label.into(), mem: mem * MB, start: 100, ..Default::default() }
    }

    fn snap(ts: i64, procs: Vec<Proc>) -> Snapshot {
        Snapshot { ts, procs, ..Default::default() }
    }

    fn find<'a>(v: &'a [Piece], name: &str) -> &'a Piece {
        v.iter().find(|p| &*p.name == name).unwrap_or_else(|| panic!("no {name}"))
    }

    fn adds_up(p: &Piece) {
        if !p.kids.is_empty() {
            assert!(p.kids.iter().map(|k| k.mem).sum::<u64>().abs_diff(p.mem) < 64, "{}", p.name);
            assert_eq!(p.kids.iter().map(|k| k.change).sum::<i64>(), p.change, "{}", p.name);
            assert_eq!(p.kids.iter().map(|k| k.at.len()).sum::<usize>(), p.at.len());
            p.kids.iter().for_each(adds_up);
        }
    }

    #[test]
    fn helpers_are_inside_the_session_that_started_them() {
        let mut procs = vec![
            p(10, 1, "claude", "website", 100),
            p(11, 10, "node", "tests", 70),
            p(12, 11, "node", "web page", 30),
            p(20, 1, "claude", "api", 200),
            p(21, 20, "uv", "tools", 40),
            p(30, 1, "firefox", "main window", 50),
            p(31, 30, "firefox", "web page", 90),
            p(32, 30, "firefox", "web page", 60),
            p(40, 1, "postgres", "shop-db", 10),
            p(41, 40, "postgres", "shop-db", 10),
        ];
        for p in &mut procs {
            p.mem_shared = 5 * MB;
        }
        let v = tree(&snap(0, procs.clone()), None, true);
        v.iter().for_each(adds_up);
        let claude = find(&v, "claude");
        assert_eq!(claude.at.len(), 5);
        let site = find(&claude.kids, "website");
        assert_eq!(site.kids.iter().map(|k| (&*k.name, k.at.len(), k.own)).collect::<Vec<_>>(), [("claude", 1, true), ("node", 2, false)]);
        // Each page has a line of its own, and an app of one kind of process has no parts.
        assert_eq!(find(&v, "firefox").kids.len(), 3);
        assert!(find(&v, "postgres").kids.is_empty());
        // The totals are the ones the main list shows.
        for g in crate::group::by_app(&procs) {
            let mem: u64 = tree(&snap(0, procs.clone()), None, false).iter().find(|p| p.name == g.app).unwrap().mem;
            assert!(mem.abs_diff(g.mem) < 16, "{}", g.app);
        }
    }

    #[test]
    fn growth_compares_the_same_processes() {
        let then = snap(200_000, vec![p(10, 1, "web", "", 500), p(11, 1, "gone", "", 300), p(0, 0, "small processes", "", 900), p(15, 10, "tool", "", 90)]);
        let mut new = p(12, 10, "tool", "", 80);
        new.start = 250;
        // Ran earlier but was too small to be recorded.
        let now = snap(300_000, vec![p(10, 1, "web", "", 700), new, p(13, 1, "quiet", "", 74), p(14, 1, "idle", "", 20)]);
        let v = tree(&now, Some(&then), true);
        v.iter().for_each(adds_up);
        let change = |n| find(&v, n).change / MB as i64;
        assert_eq!((change("web"), change("quiet"), change("idle"), change("gone")), (190, 10, 0, -300));
        let gone = find(&v, "gone");
        assert!(gone.at.is_empty() && gone.mem == 0 && !gone.new);
        let tool = find(&find(&v, "web").kids, "tool");
        assert_eq!((tool.change, tool.mem, tool.new), (-10 * MB as i64, 80 * MB, false));
    }

    #[test]
    fn a_program_that_just_started_is_new() {
        let mut late = p(12, 1, "tool", "", 80);
        late.start = 250;
        let v = tree(&snap(300_000, vec![late]), Some(&snap(200_000, vec![])), true);
        assert!(v[0].new && v[0].change == 80 * MB as i64);
    }
}
