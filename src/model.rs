//! Everything neobtop knows about a machine at one moment.
//! The screen, history, JSON, Prometheus and alerts all read these types.
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Snapshot {
    /// Unix time in milliseconds.
    pub ts: i64,
    pub cpu: Cpu,
    pub mem: Mem,
    pub gpus: Vec<Gpu>,
    pub disks: Vec<Disk>,
    pub nets: Vec<Net>,
    pub battery: Option<Battery>,
    pub procs: Vec<Proc>,
    pub containers: Vec<Container>,
    pub services: Vec<Service>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Cpu {
    pub name: Arc<str>,
    /// Whole-machine use, 0-100.
    pub percent: f32,
    pub cores: Vec<f32>,
    pub freq_mhz: u64,
    pub temp_c: Option<f32>,
    pub power_w: Option<f32>,
    pub load: [f32; 3],
    pub uptime_s: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Mem {
    pub total: u64,
    pub used: u64,
    pub available: u64,
    pub swap_total: u64,
    pub swap_used: u64,
    /// Part of `used`: swap kept compressed in memory, and the kernel's own. Not recorded.
    #[serde(skip)]
    pub swap_held: u64,
    #[serde(skip)]
    pub kernel: u64,
}

impl Mem {
    pub fn percent(&self) -> f32 {
        pct(self.used, self.total)
    }
    pub fn swap_percent(&self) -> f32 {
        pct(self.swap_used, self.swap_total)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Vendor {
    Nvidia,
    Amd,
    Intel,
    Apple,
    #[default]
    Other,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Gpu {
    pub vendor: Vendor,
    pub name: Arc<str>,
    pub percent: Option<f32>,
    pub mem_used: Option<u64>,
    /// `None` when the GPU shares system memory.
    pub mem_total: Option<u64>,
    pub temp_c: Option<f32>,
    pub power_w: Option<f32>,
    pub power_limit_w: Option<f32>,
    pub clock_mhz: Option<u32>,
    pub clock_max_mhz: Option<u32>,
    pub mem_clock_mhz: Option<u32>,
    pub fan_percent: Option<f32>,
    pub encode_percent: Option<f32>,
    pub decode_percent: Option<f32>,
    pub pcie_rx_bps: Option<u64>,
    pub pcie_tx_bps: Option<u64>,
    /// Why the GPU is running below its normal speed, in plain words.
    pub throttle: Option<String>,
    /// The figures only cover processes this user may inspect.
    pub own_processes_only: bool,
}

impl Gpu {
    pub fn mem_percent(&self) -> Option<f32> {
        Some(pct(self.mem_used?, self.mem_total?))
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Disk {
    pub device: Arc<str>,
    pub mount: Arc<str>,
    pub fs: Arc<str>,
    pub total: u64,
    pub used: u64,
    pub read_bps: u64,
    pub write_bps: u64,
}

impl Disk {
    pub fn percent(&self) -> f32 {
        pct(self.used, self.total)
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Net {
    pub name: Arc<str>,
    pub rx_bps: u64,
    pub tx_bps: u64,
    pub rx_total: u64,
    pub tx_total: u64,
    pub ip: Option<Arc<str>>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Battery {
    pub percent: f32,
    pub charging: bool,
    pub power_w: Option<f32>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Proc {
    pub pid: u32,
    pub ppid: u32,
    /// Unix seconds. With `pid`, identifies one process even if the pid is reused.
    pub start: u64,
    pub name: Arc<str>,
    /// The app this process belongs to; the process list groups by it.
    pub app: Arc<str>,
    /// What tells this process apart from its siblings, such as its project folder.
    pub label: Arc<str>,
    pub cmd: Arc<str>,
    pub user: Arc<str>,
    /// Share of the whole machine, 0-100.
    pub cpu: f32,
    pub mem: u64,
    /// The part of `mem` other processes may also be using.
    pub mem_shared: u64,
    pub gpu: f32,
    pub vram: u64,
    /// Position of the GPU it uses most. `None` when it uses none.
    pub card: Option<u8>,
    pub read_bps: u64,
    pub write_bps: u64,
    pub state: char,
    pub container: Option<Arc<str>>,
    pub service: Option<Arc<str>>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Engine {
    #[default]
    Docker,
    Podman,
}

impl Engine {
    pub fn command(self) -> &'static str {
        match self {
            Engine::Docker => "docker",
            Engine::Podman => "podman",
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Container {
    pub engine: Engine,
    pub id: Arc<str>,
    pub name: Arc<str>,
    pub image: Arc<str>,
    pub project: Option<Arc<str>>,
    pub status: Arc<str>,
    pub running: bool,
    pub cpu: f32,
    pub mem: u64,
    pub vram: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Service {
    pub name: Arc<str>,
    pub description: Arc<str>,
    pub state: Arc<str>,
    pub running: bool,
    pub failed: bool,
    /// Runs under the current user instead of the system.
    pub user: bool,
    pub cpu: f32,
    pub mem: u64,
}

pub fn pct(part: u64, whole: u64) -> f32 {
    if whole == 0 { 0.0 } else { (part as f64 / whole as f64 * 100.0) as f32 }
}

/// Smaller idle processes are folded into one row in history.
pub const SMALL: u64 = 64 << 20;

impl Snapshot {
    pub fn net_rx(&self) -> u64 {
        self.nets.iter().map(|n| n.rx_bps).sum()
    }
    pub fn net_tx(&self) -> u64 {
        self.nets.iter().map(|n| n.tx_bps).sum()
    }
    pub fn disk_io(&self) -> u64 {
        self.disks.iter().map(|d| d.read_bps + d.write_bps).sum()
    }
    pub fn gpu_max(&self) -> Option<f32> {
        self.gpus.iter().filter_map(|g| g.percent).reduce(f32::max)
    }
    pub fn vram_max(&self) -> Option<f32> {
        self.gpus.iter().filter_map(|g| g.mem_percent()).reduce(f32::max)
    }

    /// Stands for a time when nothing was recorded.
    pub fn is_blank(&self) -> bool {
        self.mem.total == 0
    }

    /// The disk closest to full.
    pub fn fullest(&self) -> Option<&Disk> {
        self.disks.iter().max_by(|a, b| a.percent().total_cmp(&b.percent()))
    }

    /// A smaller copy for history. Busy or large processes are kept; the rest are
    /// folded into one row, so totals still add up when looking back.
    pub fn for_history(&self) -> Snapshot {
        let (keep, rest): (Vec<_>, Vec<_>) = self.procs.iter().partition(|p| {
            p.mem >= SMALL || p.cpu >= 0.2 || p.gpu >= 0.5 || p.vram >= SMALL || p.read_bps + p.write_bps >= 256 << 10
        });
        let mut procs: Vec<Proc> = keep.into_iter().cloned().collect();
        if !rest.is_empty() {
            let mut other = Proc {
                name: "small processes".into(),
                app: "small processes".into(),
                label: format!("{} processes, each under 64 MB", rest.len()).into(),
                state: 'S',
                ..Default::default()
            };
            for p in &rest {
                other.cpu += p.cpu;
                other.mem += p.mem.saturating_sub(p.mem_shared);
                other.gpu += p.gpu;
                other.vram += p.vram;
                other.read_bps += p.read_bps;
                other.write_bps += p.write_bps;
            }
            procs.push(other);
        }
        Snapshot {
            ts: self.ts,
            cpu: self.cpu.clone(),
            mem: self.mem.clone(),
            gpus: self.gpus.clone(),
            disks: self.disks.clone(),
            nets: self.nets.clone(),
            battery: self.battery.clone(),
            procs,
            containers: self.containers.iter().filter(|c| c.running).cloned().collect(),
            services: self.services.iter().filter(|s| s.failed || s.cpu >= 0.2 || s.mem >= SMALL).cloned().collect(),
        }
    }
}
