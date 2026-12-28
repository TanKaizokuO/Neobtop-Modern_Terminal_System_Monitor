//! Made-up data for `--demo`: two NVIDIA cards and a busy AI workstation.
//! Lets the GPU screens be seen and tested on a machine without them.
use crate::collect::inspect::{Facts, Reach};
use crate::model::*;
use crate::scan::{Kind, Node};
use std::sync::atomic::{AtomicI64, Ordering};

/// When the demo was opened. What happened before is told relative to it.
static OPENED: AtomicI64 = AtomicI64::new(1_767_000_000_000);

pub fn opened(ts: i64) {
    OPENED.store(ts, Ordering::Relaxed);
}

struct Made {
    app: &'static str,
    name: &'static str,
    label: &'static str,
    cmd: &'static str,
    parent: u32,
    /// Minutes before the demo was opened.
    since: i64,
    mem: f32,
    /// Memory added in the hour before.
    grew: f32,
    cpu: f32,
    gpu: f32,
    vram: f32,
}

const NONE: Made = Made { app: "", name: "", label: "", cmd: "", parent: 1, since: 4 * 24 * 60, mem: 0.0, grew: 0.0, cpu: 0.0, gpu: 0.0, vram: 0.0 };

/// The folder and ports of a made-up process.
pub fn facts(p: &Proc) -> Facts {
    let (folder, ports) = match (&*p.app, &*p.label) {
        ("vllm", _) => ("/app", vec![(8000, Reach::Network)]),
        ("train_lora.py", _) => ("~/work/qwen-finetune", vec![]),
        ("ollama", _) => ("/usr/share/ollama", vec![(11434, Reach::Machine)]),
        ("node", "dev server") => ("~/work/website", vec![(3000, Reach::Machine)]),
        ("node", _) => ("/srv/dashboard", vec![(8080, Reach::Network)]),
        ("postgres", _) => ("/var/lib/postgresql", vec![(5432, Reach::Machine)]),
        ("redis", _) => ("/data", vec![(6379, Reach::Machine)]),
        ("caddy", _) => ("/etc/caddy", vec![(443, Reach::Network)]),
        ("claude", l) => return Facts { folder: Some(format!("~/work/{l}")), ports: Some(vec![]) },
        ("uv" | "chrome" | "rust-analyzer" | "tsserver", _) => ("~/work/website", vec![]),
        _ => ("~", vec![]),
    };
    Facts { folder: Some(folder.into()), ports: Some(ports) }
}

fn wave(t: f64, seed: f64) -> f32 {
    let x = (t * 0.11 + seed).sin() * 0.5 + (t * 0.037 + seed * 2.3).sin() * 0.35 + (t * 0.53 + seed * 5.1).sin() * 0.15;
    (x as f32 + 1.0) / 2.0
}

pub fn snapshot(ts: i64) -> Snapshot {
    let t = ts as f64 / 1000.0;
    let gb = |v: f32| (v * (1u64 << 30) as f32) as u64;
    // Loading data keeps the processor busy for a while, at uneven times.
    let spike = 38.0 * (wave(t / 9.0, 3.0) - 0.72).max(0.0) / 0.28 + if (ts / 1000) % 1490 < 40 { 34.0 } else { 0.0 };
    // Slower changes, so an hour of history has a shape.
    let slow = |seed: f64| wave(t / 14.0, seed);
    // Hours before the demo was opened. Memory rises towards that moment.
    let opened = OPENED.load(Ordering::Relaxed);
    let before = (opened - ts) as f32 / 3.6e6;
    let missing = if before > 0.0 { (1.0 - (-1.2 * before).exp()) * 1.43 } else { 0.0 };
    let mut procs: Vec<Proc> = Vec::new();
    let mut pid = 1963;
    // Gives back the number the process got, for the ones it starts.
    let mut add = |m: Made| {
        pid += 37;
        let start = opened / 1000 - m.since * 60;
        let mem = m.mem - m.grew * missing;
        if start * 1000 > ts || mem <= 0.0 {
            return pid;
        }
        procs.push(Proc {
            pid,
            ppid: m.parent,
            start: start as u64,
            app: m.app.into(),
            name: if m.name.is_empty() { m.app } else { m.name }.into(),
            label: m.label.into(),
            cmd: if m.cmd.is_empty() { m.app } else { m.cmd }.into(),
            user: "demo".into(),
            cpu: m.cpu,
            mem: gb(mem),
            mem_shared: gb((mem * 0.2).min(0.05)),
            gpu: m.gpu,
            vram: gb(m.vram),
            card: (m.vram > 0.0).then_some((m.app == "train_lora.py" || m.app == "ollama") as u8),
            read_bps: if m.app == "train_lora.py" { (wave(t, 9.0) * 3e8) as u64 } else { 0 },
            state: 'S',
            ..Default::default()
        });
        pid
    };
    let (g0, g1) = (30.0 + slow(1.0) * 45.0 + wave(t, 1.0) * 23.0, 14.0 + slow(4.0) * 34.0 + wave(t, 4.0) * 20.0);
    add(Made { app: "vllm", label: "llama-70b-server", cmd: "vllm serve meta-llama/Llama-3.3-70B-Instruct --api-key demo", cpu: 4.0 + wave(t, 2.0) * 4.0, mem: 18.2, gpu: g0 - 4.0, vram: 21.0, ..NONE });
    let desktop = add(Made { app: "gnome-shell", label: "desktop", cpu: 0.7, mem: 0.6, gpu: 1.0, vram: 0.5, ..NONE });
    let kitty = add(Made { app: "kitty", label: "terminal", parent: desktop, cpu: 0.2, mem: 0.14, ..NONE });
    let mut shell = |since| add(Made { app: "zsh", cmd: "/bin/zsh", parent: kitty, since, mem: 0.01, ..NONE });
    let shells = [shell(300), shell(290), shell(270), shell(2900), shell(4100), shell(330)];
    add(Made { app: "train_lora.py", name: "python3", label: "qwen-finetune", cmd: "python3 train_lora.py --batch 8", parent: shells[5], since: 325, cpu: 7.0 + spike, mem: 24.6, grew: 2.1, gpu: g1, vram: 8.6 });
    for (i, label) in ["embeddings", "reranker"].into_iter().enumerate() {
        add(Made { app: "ollama", label, cmd: "ollama runner", cpu: 0.4, mem: 1.7, gpu: wave(t, 7.0 + i as f64) * 6.0, vram: 2.1, ..NONE });
    }
    // Each session with the tools it started.
    let sessions = [("website", 285, 0.42, 0.06, 7), ("api", 280, 0.38, 0.04, 9), ("agents", 262, 0.33, 0.05, 7), ("infra", 2890, 0.31, 0.0, 5), ("notes", 4090, 0.28, 0.0, 5)];
    for (i, (label, since, mem, grew, tools)) in sessions.into_iter().enumerate() {
        let parent = add(Made { app: "claude", label, parent: shells[i], since, cpu: wave(t, i as f64) * 1.4, mem, grew, ..NONE });
        for _ in 0..tools {
            add(Made { app: "uv", label: "file and search tools", cmd: "uv tool uvx files-mcp", parent, since: since - 1, mem: 0.028, ..NONE });
        }
        if i == 0 {
            add(Made { app: "node", label: "dev server", cmd: "next dev --port 3000", parent, since: 145, cpu: 0.4 + wave(t, 31.0), mem: 0.31, grew: 0.12, ..NONE });
            let parent = add(Made { app: "chrome", label: "browser it is testing with", cmd: "chrome --headless --remote-debugging-port=0", parent, since: 42, cpu: 0.3, mem: 0.24, ..NONE });
            for _ in 0..6 {
                add(Made { app: "chrome", label: "browser it is testing with", cmd: "chrome --type=renderer --headless", parent, since: 42, cpu: 0.1, mem: 0.09, ..NONE });
            }
        }
    }
    let firefox = add(Made { app: "firefox", label: "main window", parent: desktop, since: 270, cpu: 0.4 + wave(t, 20.0) * 0.9, mem: 0.36, grew: 0.02, gpu: 2.0, vram: 0.4, ..NONE });
    let pages = [(0.92, 0.64, 71), (0.61, 0.1, 140), (0.43, 0.0, 218), (0.31, 0.0, 242), (0.18, -0.05, 243), (0.12, 0.0, 268), (0.09, 0.0, 269), (0.06, 0.0, 269)];
    for (i, (mem, grew, since)) in pages.into_iter().enumerate() {
        add(Made { app: "firefox", label: "web page", cmd: "firefox -contentproc", parent: firefox, since, cpu: wave(t, 21.0 + i as f64) * 1.6 / (i + 1) as f32, mem, grew, ..NONE });
    }
    let code = add(Made { app: "code", label: "editor", parent: desktop, since: 237, cpu: wave(t, 40.0) * 0.6, mem: 0.3, gpu: 1.0, vram: 0.3, ..NONE });
    for (app, label, mem, grew) in [("rust-analyzer", "language server", 0.98, 0.31), ("tsserver", "language server", 0.24, 0.0), ("code", "editor", 0.12, 0.0), ("code", "extension", 0.1, 0.0), ("code", "extension", 0.06, 0.0), ("code", "terminal", 0.1, 0.0)] {
        add(Made { app, label, parent: code, since: 236, cpu: wave(t, 41.0 + mem as f64 * 9.0) * mem, mem, grew, ..NONE });
    }
    add(Made { app: "postgres", label: "shop-db", cpu: 0.6, mem: 0.8, ..NONE });
    add(Made { app: "node", label: "server.js · dashboard", cmd: "node server.js", cpu: 1.1, mem: 0.5, ..NONE });
    let slack = add(Made { app: "slack", label: "main window", parent: desktop, since: 267, cpu: 0.2, mem: 0.24, ..NONE });
    for (mem, grew) in [(0.41, -0.22), (0.13, 0.0)] {
        add(Made { app: "slack", label: "web page", cmd: "slack --type=renderer", parent: slack, since: 267, cpu: 0.2, mem, grew, ..NONE });
    }
    add(Made { app: "redis", name: "redis-server", label: "shop-cache", cmd: "redis-server", cpu: 0.7, mem: 0.2, ..NONE });
    add(Made { app: "grafana", label: "metrics", cmd: "grafana server", since: 47, cpu: 0.3, mem: 0.31, ..NONE });
    add(Made { app: "dockerd", label: "container engine", cpu: 0.3, mem: 0.15, ..NONE });
    add(Made { app: "caddy", label: "web server", cmd: "caddy run", cpu: 0.3, mem: 0.09, ..NONE });
    // Programs, and what the system itself takes.
    let cpu = (procs.iter().map(|p| p.cpu).sum::<f32>() + 1.2).min(100.0);
    let used = crate::pieces::fair(&procs).iter().sum::<u64>() + gb(2.6);
    let gpu = |name: &str, p: f32, vram: f32, total: f32, temp: f32, watts: f32, limit: f32, throttle: Option<&str>| Gpu {
        vendor: Vendor::Nvidia,
        name: name.into(),
        percent: Some(p),
        mem_used: Some(gb(vram)),
        mem_total: Some(gb(total)),
        temp_c: Some(temp + p * 0.18),
        power_w: Some(watts * (0.2 + p / 125.0)),
        power_limit_w: Some(limit),
        clock_mhz: Some(1400 + (p * 11.0) as u32),
        clock_max_mhz: Some(2520),
        mem_clock_mhz: Some(10501),
        fan_percent: Some(28.0 + p * 0.4),
        encode_percent: Some(0.0),
        decode_percent: Some(wave(t, 3.0) * 8.0),
        pcie_rx_bps: Some((p * 2.1e7) as u64),
        pcie_tx_bps: Some((p * 6e6) as u64),
        throttle: throttle.map(String::from),
        own_processes_only: false,
    };
    let container = |name: &str, image: &str, running, cpu, mem, vram| Container {
        id: name.into(),
        name: name.into(),
        image: image.into(),
        project: Some("ai-stack".into()),
        status: if running { "Up 3 days" } else { "Exited (0) 2 hours ago" }.into(),
        running,
        cpu,
        mem: gb(mem),
        vram: gb(vram),
        ..Default::default()
    };
    Snapshot {
        ts,
        cpu: Cpu {
            name: "Demo 16-Core Processor".into(),
            percent: cpu,
            cores: (0..32).map(|i| (cpu * 0.5 + wave(t * 2.0, i as f64) * 60.0).min(100.0)).collect(),
            freq_mhz: 4900,
            temp_c: Some(48.0 + cpu * 0.4),
            power_w: Some(40.0 + cpu * 1.3),
            load: [cpu / 8.0, 4.1, 3.6],
            uptime_s: 312_000,
        },
        mem: Mem { total: 128 << 30, used, available: (128u64 << 30).saturating_sub(used), swap_total: 8 << 30, swap_used: 200 << 20, ..Default::default() },
        gpus: vec![
            gpu("GeForce RTX 4090", g0, 22.4 + wave(t, 8.0) * 0.3, 24.0, 52.0, 450.0, 450.0, (g0 > 92.0).then_some("at its power limit")),
            gpu("RTX A4000", g1, 12.8 + wave(t, 5.0) * 0.4, 16.0, 44.0, 140.0, 140.0, None),
        ],
        disks: vec![
            Disk { device: "nvme0".into(), mount: "/".into(), fs: "ext4".into(), total: 2 << 40, used: 1300 << 30, read_bps: (wave(t, 9.0) * 3e8) as u64, write_bps: (wave(t, 6.0) * 2e7) as u64 },
            Disk { device: "nvme1".into(), mount: "/models".into(), fs: "xfs".into(), total: 4 << 40, used: 3900 << 30, ..Default::default() },
        ],
        nets: vec![Net { name: "enp5s0".into(), rx_bps: (wave(t, 11.0) * 9e6) as u64, tx_bps: (wave(t, 12.0) * 2e6) as u64, rx_total: 91 << 30, tx_total: 14 << 30, ip: Some("192.0.2.10".into()) }],
        battery: None,
        procs,
        containers: vec![container("vllm", "vllm/vllm-openai:latest", true, 6.0, 18.2, 21.0), container("shop-db", "postgres:16", true, 0.6, 0.8, 0.0), container("shop-cache", "redis:7", true, 0.7, 0.2, 0.0), container("grafana", "grafana/grafana:11.3", true, 0.3, 0.31, 0.0), container("old-api", "api:1.2", false, 0.0, 0.0, 0.0)],
        services: vec![
            Service { name: "backup.service".into(), description: "Nightly backup".into(), state: "failed".into(), failed: true, ..Default::default() },
            Service { name: "docker.service".into(), description: "Docker".into(), state: "running".into(), running: true, cpu: 0.2, mem: 90 << 20, ..Default::default() },
        ],
    }
}

/// A made-up scan.
pub fn folders(name: &str) -> Node {
    fn folder(name: &str, kids: Vec<Node>) -> Node {
        let mut n = Node { name: name.into(), kids, ..Default::default() };
        n.close();
        n
    }
    // Its size in GB, how many files it has, and the days since it changed.
    fn full(name: &str, size: f32, items: u64, days: i64) -> Node {
        let modified = crate::util::now_ms() / 1000 - days * 86_400;
        let part = |name: &str, kind, share: f32, items| Node { name: name.into(), kind, size: (size * share * 1e9 * 1.0737) as u64, items, modified, ..Default::default() };
        let kids = vec![folder("data", vec![part("", Kind::Small, 0.55, items / 2)]), part("archive.tar", Kind::File, 0.3, 0), part("", Kind::Small, 0.15, items - items / 2)];
        folder(name, kids)
    }
    let home = |name: &str| {
        folder(name, vec![
            folder("models", vec![full("llama-3.3-70b", 141.0, 42, 12), full("qwen-finetune", 88.0, 310, 0), full("embeddings", 9.0, 28, 40)]),
            folder("Code", vec![full("website", 34.0, 184_200, 0), full("agents", 21.0, 96_400, 0), full("api", 12.0, 71_800, 1), full("infra", 3.0, 8_100, 9), full("notes", 0.4, 2_300, 2)]),
            full("Videos", 118.0, 214, 65),
            folder(".cache", vec![full("huggingface", 46.0, 1_900, 3), full("pip", 11.0, 24_600, 20), full("chrome", 2.4, 18_300, 0)]),
            full("Pictures", 37.0, 9_400, 31),
            full(".local", 16.0, 88_000, 0),
            full("Downloads", 14.0, 380, 5),
            full("Documents", 4.2, 2_950, 1),
            full("Desktop", 0.1, 12, 200),
        ])
    };
    match name {
        "/" => folder(name, vec![folder("home", vec![home("demo")]), folder("var", vec![full("lib", 650.0, 412_000, 0), full("log", 6.0, 840, 0)]), full("usr", 38.0, 398_000, 4), full("opt", 17.0, 22_000, 90), full("etc", 0.02, 2_400, 4)]),
        "/models" => folder(name, vec![full("deepseek-r1", 1340.0, 164, 80), full("llama-3.1-405b", 1510.0, 196, 140), full("datasets", 1050.0, 61_000, 6)]),
        _ => home(name),
    }
}
