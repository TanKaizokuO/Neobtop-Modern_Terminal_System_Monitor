//! Watches for limits being passed, and tells the user once per episode.
use crate::config::{Alerts as Settings, Rule};
use crate::model::Snapshot;
use anyhow::{Result, bail};
use std::process::{Command, Stdio};
use std::sync::mpsc::{Sender, channel};
use std::time::Duration;

/// Metrics a rule can watch, with what each one means.
pub const METRICS: &[(&str, &str)] = &[
    ("cpu", "whole-machine CPU use, %"),
    ("cpu.temperature", "CPU temperature, °C"),
    ("load", "one-minute load average"),
    ("memory", "memory in use, %"),
    ("swap", "swap in use, %"),
    ("disk", "fullest disk, %"),
    ("gpu", "busiest GPU, %"),
    ("gpu.memory", "fullest GPU memory, %"),
    ("gpu.temperature", "hottest GPU, °C"),
    ("gpu.power", "highest GPU power draw, W"),
];

pub fn check_metric(m: &str) -> Result<()> {
    if METRICS.iter().any(|(n, _)| *n == m) {
        return Ok(());
    }
    bail!("unknown metric {m:?}; run `neobtop config --metrics` for the list")
}

/// A figure with the unit its metric is measured in.
pub fn amount(metric: &str, v: f32) -> String {
    let n = if v.fract().abs() < 0.05 { format!("{v:.0}") } else { format!("{v:.1}") };
    match metric {
        "load" => n,
        "gpu.power" => format!("{n} W"),
        m if m.ends_with("temperature") => format!("{n}°C"),
        _ => format!("{n}%"),
    }
}

/// The value, and which device it came from.
fn read(s: &Snapshot, metric: &str) -> Option<(f32, String)> {
    let gpu = |f: fn(&crate::model::Gpu) -> Option<f32>| s.gpus.iter().filter_map(|g| Some((f(g)?, g.name.to_string()))).max_by(|a, b| a.0.total_cmp(&b.0));
    let plain = |v: f32| Some((v, String::new()));
    match metric {
        "cpu" => plain(s.cpu.percent),
        "cpu.temperature" => plain(s.cpu.temp_c?),
        "load" => plain(s.cpu.load[0]),
        "memory" => plain(s.mem.percent()),
        "swap" => plain(s.mem.swap_percent()),
        "disk" => s.disks.iter().map(|d| (d.percent(), d.mount.to_string())).max_by(|a, b| a.0.total_cmp(&b.0)),
        "gpu" => gpu(|g| g.percent),
        "gpu.memory" => gpu(|g| g.mem_percent()),
        "gpu.temperature" => gpu(|g| g.temp_c),
        "gpu.power" => gpu(|g| g.power_w),
        _ => None,
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    pub ts: i64,
    pub rule: String,
    pub text: String,
    /// False when the value has come back down.
    pub firing: bool,
}

#[derive(Clone, Default)]
struct State {
    since: Option<i64>,
    firing: bool,
    calm_since: Option<i64>,
    value: Option<f32>,
}

pub struct Engine {
    rules: Vec<Rule>,
    states: Vec<State>,
}

/// How long a value must stay down before an alert ends, so a value hovering
/// around its limit doesn't send a stream of messages.
const CALM_MS: i64 = 30_000;

impl Engine {
    pub fn new(rules: &[Rule]) -> Self {
        Engine { rules: rules.to_vec(), states: vec![State::default(); rules.len()] }
    }

    pub fn check(&mut self, s: &Snapshot) -> Vec<Event> {
        let mut out = Vec::new();
        for (r, st) in self.rules.iter().zip(&mut self.states) {
            let Some((v, on)) = read(s, &r.metric) else {
                st.value = None;
                continue;
            };
            st.value = Some(v);
            let on = if on.is_empty() { on } else { format!(" on {on}") };
            if v > r.above {
                st.calm_since = None;
                let since = *st.since.get_or_insert(s.ts);
                if !st.firing && s.ts - since >= r.for_secs as i64 * 1000 {
                    st.firing = true;
                    let top = top_app(s, &r.metric).map(|t| format!(". Largest: {t}")).unwrap_or_default();
                    out.push(Event { ts: s.ts, rule: r.name.clone(), text: format!("{} is {}{on}, over the limit of {}{top}", r.metric, amount(&r.metric, v), amount(&r.metric, r.above)), firing: true });
                }
            } else {
                st.since = None;
                if st.firing {
                    let calm = *st.calm_since.get_or_insert(s.ts);
                    if s.ts - calm >= CALM_MS {
                        *st = State { value: Some(v), ..Default::default() };
                        out.push(Event { ts: s.ts, rule: r.name.clone(), text: format!("{} is back to {}{on}", r.metric, amount(&r.metric, v.round())), firing: false });
                    }
                }
            }
        }
        out
    }

    /// Each rule with its current value and whether it is firing.
    pub fn status(&self) -> impl Iterator<Item = (&Rule, Option<f32>, bool)> {
        self.rules.iter().zip(&self.states).map(|(r, s)| (r, s.value, s.firing))
    }

    pub fn firing(&self) -> usize {
        self.states.iter().filter(|s| s.firing).count()
    }
}

fn top_app(s: &Snapshot, metric: &str) -> Option<String> {
    let groups = crate::group::by_app(&s.procs);
    let size = |b: u64| crate::util::bytes(b);
    match metric {
        "memory" | "swap" => groups.iter().max_by_key(|g| g.mem).map(|g| format!("{} ({})", g.app, size(g.mem))),
        "gpu.memory" => groups.iter().filter(|g| g.vram > 0).max_by_key(|g| g.vram).map(|g| format!("{} ({})", g.app, size(g.vram))),
        "cpu" | "cpu.temperature" | "load" => groups.iter().max_by(|a, b| a.cpu.total_cmp(&b.cpu)).map(|g| format!("{} ({:.0}% CPU)", g.app, g.cpu)),
        "gpu" | "gpu.temperature" | "gpu.power" => {
            groups.iter().filter(|g| g.gpu > 0.0).max_by(|a, b| a.gpu.total_cmp(&b.gpu)).map(|g| format!("{} ({:.0}% GPU)", g.app, g.gpu))
        }
        _ => None,
    }
}

/// Sends alerts on its own thread, so a slow network never holds up the display.
pub struct Notifier(Option<Sender<Event>>);

impl Notifier {
    pub fn new(s: &Settings) -> Self {
        if !s.desktop && s.webhook.is_none() {
            return Notifier(None);
        }
        let (tx, rx) = channel::<Event>();
        let s = s.clone();
        std::thread::Builder::new()
            .name("alerts".into())
            .spawn(move || {
                for e in rx {
                    if s.desktop {
                        desktop(&e);
                    }
                    if let Some(url) = &s.webhook {
                        for wait in [0, 2, 10] {
                            std::thread::sleep(Duration::from_secs(wait));
                            if webhook(url, &e).is_ok() {
                                break;
                            }
                        }
                    }
                }
            })
            .ok();
        Notifier(Some(tx))
    }

    pub fn send(&self, e: Event) {
        if let Some(tx) = &self.0 {
            tx.send(e).ok();
        }
    }
}

/// The message as each service expects it. ntfy takes plain text; Slack reads
/// `text` and Discord reads `content`, so one JSON body suits both.
pub fn webhook_body(url: &str, e: &Event) -> (&'static str, String) {
    let line = format!("{}: {}", if e.firing { e.rule.clone() } else { format!("Resolved: {}", e.rule) }, e.text);
    if url.contains("ntfy") {
        return ("text/plain", line);
    }
    let v = serde_json::json!({ "text": line, "content": line, "rule": e.rule, "firing": e.firing, "timestamp_ms": e.ts });
    ("application/json", v.to_string())
}

pub fn webhook(url: &str, e: &Event) -> Result<()> {
    let mut c = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(10)));
    if cfg!(not(target_os = "linux")) {
        c = c.tls_config(ureq::tls::TlsConfig::builder().provider(ureq::tls::TlsProvider::NativeTls).build());
    }
    let (kind, body) = webhook_body(url, e);
    c.build().new_agent().post(url).header("content-type", kind).send(body)?;
    Ok(())
}

fn desktop(e: &Event) {
    let title = if e.firing { e.rule.clone() } else { format!("Resolved: {}", e.rule) };
    // Text is passed as data, never pasted into a script.
    let mut c = if cfg!(target_os = "macos") {
        let mut c = Command::new("osascript");
        c.args(["-e", "on run a", "-e", "display notification (item 2 of a) with title (item 1 of a)", "-e", "end run", &title, &e.text]);
        c
    } else if cfg!(windows) {
        let mut c = Command::new("powershell");
        c.args(["-NoProfile", "-NonInteractive", "-Command", "Add-Type -AssemblyName System.Windows.Forms; $n=New-Object System.Windows.Forms.NotifyIcon; $n.Icon=[System.Drawing.SystemIcons]::Information; $n.Visible=$true; $n.ShowBalloonTip(8000,$env:NB_TITLE,$env:NB_TEXT,'Warning'); Start-Sleep 9; $n.Dispose()"])
            .env("NB_TITLE", &title)
            .env("NB_TEXT", &e.text);
        c
    } else {
        let mut c = Command::new("notify-send");
        c.args(["--app-name=neobtop", "--", &title, &e.text]);
        c
    };
    c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().ok();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(sec: i64, used: u64) -> Snapshot {
        let mut s = Snapshot { ts: sec * 1000, ..Default::default() };
        s.mem.total = 100;
        s.mem.used = used;
        s
    }

    #[test]
    fn fires_once_and_clears_once() {
        let rule = Rule { name: "mem".into(), metric: "memory".into(), above: 90.0, for_secs: 10 };
        let mut e = Engine::new(&[rule]);
        let mut events = Vec::new();
        for t in 0..200 {
            // High from 5 to 100 s with a brief dip at 50 s, then low.
            let used = if (5..100).contains(&t) && t != 50 { 95 } else { 40 };
            events.extend(e.check(&at(t, used)));
        }
        assert_eq!(events.iter().map(|e| (e.ts / 1000, e.firing)).collect::<Vec<_>>(), [(15, true), (130, false)]);
    }

    #[test]
    fn short_spikes_are_ignored() {
        let rule = Rule { name: "mem".into(), metric: "memory".into(), above: 90.0, for_secs: 10 };
        let mut e = Engine::new(&[rule]);
        assert!((0..60).all(|t| e.check(&at(t, if t % 8 == 0 { 40 } else { 95 })).is_empty()));
    }

    #[test]
    fn every_metric_is_readable() {
        let mut s = at(0, 1);
        s.cpu.temp_c = Some(1.0);
        s.disks.push(Default::default());
        s.gpus.push(crate::model::Gpu { percent: Some(1.0), mem_used: Some(1), mem_total: Some(2), temp_c: Some(1.0), power_w: Some(1.0), ..Default::default() });
        for (m, _) in METRICS {
            assert!(read(&s, m).is_some(), "{m}");
        }
    }

    #[test]
    fn webhook_reaches_a_server() {
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let url = format!("http://{}/hook", server.server_addr());
        let t = std::thread::spawn(move || {
            let mut r = server.recv().unwrap();
            let mut b = String::new();
            r.as_reader().read_to_string(&mut b).unwrap();
            r.respond(tiny_http::Response::empty(204)).unwrap();
            b
        });
        let e = Event { ts: 1, rule: "R \"q\"".into(), text: "hot".into(), firing: true };
        webhook(&url, &e).unwrap();
        let v: serde_json::Value = serde_json::from_str(&t.join().unwrap()).unwrap();
        assert_eq!(v["content"], "R \"q\": hot");
    }
}
