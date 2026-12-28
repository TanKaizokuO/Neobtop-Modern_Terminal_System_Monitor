//! Groups processes by app and by what started them, with honest memory totals.
use crate::identity::{self, Role};
use crate::model::Proc;
use std::collections::HashMap;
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
pub fn split<K: std::hash::Hash + Eq + Clone>(items: impl Iterator<Item = usize>, key: impl Fn(usize) -> K) -> Vec<(K, Vec<usize>)> {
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

#[cfg(test)]
mod tests {
    use super::*;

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
    }

    #[test]
    fn a_reused_number_is_not_a_parent() {
        let mut v = [p(10, 1, "a", "a", 1), p(11, 10, "b", "b", 1)];
        v[0].start = 500;
        assert_eq!(owners(&v), [0, 1]);
    }
}
