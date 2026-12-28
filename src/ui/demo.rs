//! Made-up data for `--demo`: two NVIDIA cards and a busy AI workstation.
//! Lets the GPU screens be seen and tested on a machine without them.
use crate::model::*;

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
    let mut procs = Vec::new();
    let mut add = |app: &str, name: &str, label: &str, cmd: &str, cpu: f32, mem: f32, gpu: f32, vram: f32| {
        let i = procs.len() as u32;
        procs.push(Proc {
            pid: 2000 + i * 37,
            ppid: 1,
            start: 1_700_000_000 + i as u64 * 911,
            app: app.into(),
            name: name.into(),
            label: label.into(),
            cmd: cmd.into(),
            user: "demo".into(),
            cpu,
            mem: gb(mem),
            mem_shared: gb(mem * 0.2),
            gpu,
            vram: gb(vram),
            card: (vram > 0.0).then_some((app == "train_lora.py" || app == "ollama") as u8),
            read_bps: if app == "train_lora.py" { (wave(t, 9.0) * 3e8) as u64 } else { 0 },
            state: 'S',
            ..Default::default()
        });
    };
    let (g0, g1) = (30.0 + slow(1.0) * 45.0 + wave(t, 1.0) * 23.0, 14.0 + slow(4.0) * 34.0 + wave(t, 4.0) * 20.0);
    add("vllm", "vllm", "llama-70b-server", "vllm serve meta-llama/Llama-3.3-70B-Instruct --api-key demo", 4.0 + wave(t, 2.0) * 4.0, 18.2, g0 - 4.0, 21.0);
    add("train_lora.py", "python3", "qwen-finetune", "python3 train_lora.py --batch 8", 7.0 + spike, 24.6, g1, 8.6);
    for (i, l) in ["embeddings", "reranker"].iter().enumerate() {
        add("ollama", "ollama", l, "ollama runner", 0.4, 1.9, wave(t, 7.0 + i as f64) * 6.0, 2.1);
    }
    for (i, l) in ["api", "website", "infra", "notes", "agents"].iter().enumerate() {
        add("claude", "claude", l, "claude", wave(t, i as f64) * 1.4, 0.34, 0.0, 0.0);
    }
    for i in 0..9 {
        add("firefox", "firefox", if i == 0 { "main window" } else { "web page" }, "firefox", wave(t, 20.0 + i as f64) * 0.9, 0.42, if i == 0 { 2.0 } else { 0.0 }, if i == 0 { 0.4 } else { 0.0 });
    }
    add("postgres", "postgres", "shop-db", "postgres", 0.6, 0.8, 0.0, 0.0);
    add("node", "node", "server.js · dashboard", "node server.js", 1.1, 0.5, 0.0, 0.0);
    add("gnome-shell", "gnome-shell", "desktop", "gnome-shell", 0.7, 0.6, 1.0, 0.5);
    for (i, l) in ["editor", "editor", "language server", "language server", "language server", "extension", "terminal"].iter().enumerate() {
        add("code", "code", l, "code", wave(t, 40.0 + i as f64) * 0.6, 0.27, if i == 0 { 1.0 } else { 0.0 }, if i == 0 { 0.3 } else { 0.0 });
    }
    for l in ["main window", "web page", "web page"] {
        add("slack", "slack", l, "slack", 0.2, 0.24, 0.0, 0.0);
    }
    add("redis", "redis-server", "shop-cache", "redis-server", 0.7, 0.2, 0.0, 0.0);
    add("grafana", "grafana", "metrics", "grafana server", 0.3, 0.31, 0.0, 0.0);
    add("dockerd", "dockerd", "container engine", "dockerd", 0.3, 0.15, 0.0, 0.0);
    add("caddy", "caddy", "web server", "caddy run", 0.3, 0.09, 0.0, 0.0);
    let cpu: f32 = procs.iter().map(|p| p.cpu).sum::<f32>().min(100.0);
    let used: u64 = procs.iter().map(|p| p.mem).sum();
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
        mem: Mem { total: 128 << 30, used, available: (128u64 << 30).saturating_sub(used), swap_total: 8 << 30, swap_used: 200 << 20 },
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
