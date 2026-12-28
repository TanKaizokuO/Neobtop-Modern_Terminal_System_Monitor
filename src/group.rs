//! Groups processes by app and by what started them, with honest memory totals.
use crate::identity::{self, Role};
use crate::model::{Proc, SMALL, Snapshot};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

#[derive(Clone, Debug, Default)]
pub struct Group {
    pub app: Arc<str>,
    /// Positions in the process slice this was built from.
    pub members: Vec<usize>,
    pub cpu: f32,
    pub mem: u64,
    pub gpu: f32,
    pub vram: u64,
    /// The GPU its largest user of GPU memory runs on.
    pub card: Option<u8>,
    pub io: u64,
}

impl Group {
    /// Adds up what some processes use.
    fn of(app: Arc<str>, members: Vec<usize>, procs: &[Proc]) -> Group {
        let mut g = Group { app, ..Default::default() };
        let mut shared: HashMap<&str, u64> = HashMap::new();
        let mut largest_vram = 0;
        for p in members.iter().map(|i| &procs[*i]) {
            g.cpu += p.cpu;
            // Processes of one app mostly share the same libraries. Adding full sizes would
            // count those many times, so the shared part is counted once.
            g.mem += p.mem.saturating_sub(p.mem_shared);
            let s = shared.entry(&p.app).or_default();
            *s = (*s).max(p.mem_shared);
            if p.card.is_some() && (g.card.is_none() || p.vram > largest_vram) {
                g.card = p.card;
                largest_vram = p.vram;
            }
            g.gpu += p.gpu;
            g.vram += p.vram;
            g.io += p.read_bps + p.write_bps;
        }
        g.mem += shared.values().sum::<u64>();
        g.members = members;
        g
    }
}

/// Splits positions by a key, keeping the order in which keys first appear.
fn split<K: std::hash::Hash + Eq + Clone>(items: impl Iterator<Item = usize>, key: impl Fn(usize) -> K) -> Vec<(K, Vec<usize>)> {
    let mut index: HashMap<K, usize> = HashMap::new();
    let mut out: Vec<(K, Vec<usize>)> = Vec::new();
    for i in items {
        let k = key(i);
        let at = *index.entry(k.clone()).or_insert_with(|| {
            out.push((k, Vec::new()));
            out.len() - 1
        });
        out[at].1.push(i);
    }
    out
}

pub fn by_app(procs: &[Proc]) -> Vec<Group> {
    split(0..procs.len(), |i| procs[i].app.clone()).into_iter().map(|(app, m)| Group::of(app, m, procs)).collect()
}

/// For each process, the position of the one it works for: itself, or the program that
/// started it, directly or through scripts and other helpers.
pub fn owners(procs: &[Proc]) -> Vec<usize> {
    let at: HashMap<u32, usize> = procs.iter().enumerate().map(|(i, p)| (p.pid, i)).collect();
    let roles: Vec<Role> = procs.iter().map(|p| if p.pid <= 1 { Role::Starter } else { identity::role(&p.name, &p.cmd) }).collect();
    (0..procs.len())
        .map(|i| {
            let (mut owner, mut now) = (i, i);
            // Parents can't form a loop, but figures read a moment apart might claim one.
            for _ in 0..64 {
                let p = &procs[now];
                let Some(&up) = at.get(&p.ppid) else { break };
                let parent = &procs[up];
                // A parent that is younger only got the number of one that has ended.
                let gone = parent.start > p.start;
                if up == now || gone || roles[up] == Role::Starter || (parent.app != p.app && identity::stands_alone(&p.name, &p.cmd)) {
                    break;
                }
                if roles[up] == Role::Owner {
                    owner = up;
                }
                now = up;
            }
            owner
        })
        .collect()
}

/// An app with everything it started.
#[derive(Clone, Debug, Default)]
pub struct Owner {
    pub all: Group,
    /// Only the app's own processes.
    pub own: Group,
    /// Other programs working for it.
    pub helpers: Group,
    /// One for each time the app was started, each with its helpers.
    pub sessions: Vec<Group>,
}

pub fn by_owner(procs: &[Proc]) -> Vec<Owner> {
    let owners = owners(procs);
    split(0..procs.len(), |i| procs[owners[i]].app.clone())
        .into_iter()
        .map(|(app, members)| {
            let (own, helpers) = members.iter().partition(|i| procs[**i].app == app);
            let sessions = split(members.iter().copied(), |i| owners[i]);
            Owner {
                own: Group::of(app.clone(), own, procs),
                helpers: Group::of(app.clone(), helpers, procs),
                sessions: sessions.into_iter().map(|(_, m)| Group::of(app.clone(), m, procs)).collect(),
                all: Group::of(app, members, procs),
            }
        })
        .collect()
}

/// How much more or less memory each app uses now than in an earlier recording, with what
/// it started. Largest growth first.
pub fn grown(now: &[Proc], then: &Snapshot) -> Vec<(Arc<str>, i64)> {
    let own = |p: &Proc| p.mem.saturating_sub(p.mem_shared) as i64;
    let before: HashMap<(u32, u64), &Proc> = then.procs.iter().map(|p| ((p.pid, p.start), p)).collect();
    let alive: HashSet<(u32, u64)> = now.iter().map(|p| (p.pid, p.start)).collect();
    let mut sums: HashMap<Arc<str>, i64> = HashMap::new();
    for (p, o) in now.iter().zip(owners(now)) {
        let was = match before.get(&(p.pid, p.start)) {
            Some(b) => own(b),
            None if p.start as i64 * 1000 > then.ts => 0,
            // It ran but wasn't recorded, so it was small. Count only what is surely new.
            None => own(p).min(SMALL as i64),
        };
        *sums.entry(now[o].app.clone()).or_default() += own(p) - was;
    }
    for (p, o) in then.procs.iter().zip(owners(&then.procs)) {
        // Position 0 stands for all small processes together.
        if p.pid != 0 && !alive.contains(&(p.pid, p.start)) {
            *sums.entry(then.procs[o].app.clone()).or_default() -= own(p);
        }
    }
    let mut v: Vec<_> = sums.into_iter().filter(|(_, d)| *d != 0).collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    const MB: u64 = 1 << 20;

    fn p(pid: u32, ppid: u32, app: &str, cmd: &str, mem: u64) -> Proc {
        Proc { pid, ppid, app: app.into(), name: app.into(), cmd: cmd.into(), mem, start: 100, ..Default::default() }
    }

    #[test]
    fn shared_memory_counts_once() {
        let p = |app: &str, mem, mem_shared| Proc { app: app.into(), mem, mem_shared, cpu: 1.0, ..Default::default() };
        let g = by_app(&[p("a", 100, 40), p("b", 10, 0), p("a", 80, 30)]);
        assert_eq!(g.len(), 2);
        assert_eq!((g[0].mem, g[0].members.len(), g[0].cpu), (150, 2, 2.0));
    }

    #[test]
    fn helpers_belong_to_what_started_them() {
        let procs = [
            p(1, 0, "systemd", "/sbin/init", 1),
            p(10, 1, "kitty", "kitty", 5),
            p(11, 10, "zsh", "/bin/zsh", 2),
            p(12, 11, "claude", "claude", 100),
            p(13, 12, "zsh", "/bin/zsh -c source x", 2),
            p(14, 13, "gh", "gh run view", 40),
            p(15, 12, "uv", "uv tool uvx y", 30),
            p(16, 15, "y", "python y", 20),
            p(20, 11, "claude", "claude", 200),
            // A browser opened from a link stands alone, one a program drives doesn't.
            p(30, 12, "brave", "/opt/brave", 300),
            p(31, 30, "brave", "/opt/brave --type=renderer", 50),
            p(32, 20, "chrome", "/opt/chrome --headless", 70),
        ];
        // An idle shell is part of its terminal, but what is typed in it isn't.
        assert_eq!(owners(&procs), [0, 1, 1, 3, 3, 3, 3, 3, 8, 9, 9, 8]);
        let v = by_owner(&procs);
        let claude = v.iter().find(|o| &*o.all.app == "claude").unwrap();
        assert_eq!((claude.all.mem, claude.own.mem, claude.helpers.mem, claude.helpers.members.len()), (462, 300, 162, 5));
        assert_eq!(claude.sessions.iter().map(|s| s.mem).collect::<Vec<_>>(), [192, 270]);
        assert_eq!(v.iter().map(|o| o.all.mem).sum::<u64>(), procs.iter().map(|p| p.mem).sum::<u64>());
    }

    #[test]
    fn a_reused_number_is_not_a_parent() {
        let mut v = [p(10, 1, "a", "a", 1), p(11, 10, "b", "b", 1)];
        v[0].start = 500;
        assert_eq!(owners(&v), [0, 1]);
    }

    #[test]
    fn growth_compares_the_same_processes() {
        let then = Snapshot {
            ts: 200_000,
            procs: vec![p(10, 1, "web", "web", 500 * MB), p(11, 1, "gone", "gone", 300 * MB), p(0, 0, "small processes", "", 900 * MB)],
            ..Default::default()
        };
        let mut new = p(12, 10, "tool", "tool", 80 * MB);
        new.start = 250;
        // Ran earlier but was too small to be recorded.
        let small = p(13, 1, "quiet", "quiet", 74 * MB);
        let still_small = p(14, 1, "idle", "idle", 20 * MB);
        let now = [p(10, 1, "web", "web", 700 * MB), new, small, still_small];
        let g: Vec<(String, i64)> = grown(&now, &then).into_iter().map(|(a, d)| (a.to_string(), d / MB as i64)).collect();
        assert_eq!(g, [("web".into(), 280), ("quiet".into(), 10), ("gone".into(), -300)]);
    }
}
