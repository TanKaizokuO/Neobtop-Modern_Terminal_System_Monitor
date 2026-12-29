//! Reads the machine. One `Collector` lives on its own thread and produces snapshots.
pub mod containers;
pub mod gpu;
pub mod inspect;
mod platform;
pub mod services;

use crate::identity::{self, Raw};
use crate::model::*;
use anyhow::Result;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use sysinfo::{
    Components, CpuRefreshKind, Disks, Networks, ProcessRefreshKind, ProcessStatus, ProcessesToUpdate, System, UpdateKind, Users,
};

/// Details that don't change while a process lives, worked out once.
struct Meta {
    start: u64,
    seen_exec: u64,
    name: Arc<str>,
    app: Arc<str>,
    label: Arc<str>,
    cmd: Arc<str>,
    user: Arc<str>,
    origin: platform::Origin,
}

/// Results of the slower checks, refreshed on their own thread.
#[derive(Default)]
struct Slow {
    containers: Vec<Container>,
    services: Vec<Service>,
}

pub struct Collector {
    sys: System,
    disks: Disks,
    nets: Networks,
    sensors: Option<Components>,
    users: Option<Users>,
    gpu: gpu::Gpus,
    platform: platform::Platform,
    meta: HashMap<u32, Meta>,
    slow: Arc<Mutex<Slow>>,
    home: Option<PathBuf>,
    cpu_name: Arc<str>,
    last: Instant,
    tick: u64,
}

const NOT_REAL_DISKS: &[&str] = &["squashfs", "overlay", "tmpfs", "devtmpfs", "efivarfs", "fuse.portal", "nsfs", "autofs", "devfs", "ramfs"];

/// Whether this is a disk that can fill up. AppImages and disc images are read-only and always
/// 100% full, and each AppImage has a file system type of its own, so a list of types misses them.
fn real_disk(fs: &str, mount: &Path, read_only: bool, free: u64) -> bool {
    let image = read_only && free == 0 && mount != Path::new("/");
    !image && !NOT_REAL_DISKS.contains(&fs) && !mount.starts_with("/snap")
}

impl Collector {
    pub fn new() -> Result<Self> {
        let mut sys = System::new()?;
        sys.refresh_cpu_specifics(CpuRefreshKind::everything());
        sys.refresh_memory();
        let cpu_name = sys.cpus().first().map(|c| tidy_cpu_name(c.brand())).unwrap_or_default().into();
        let slow = Arc::new(Mutex::new(Slow::default()));
        spawn_slow(Arc::downgrade(&slow));
        let mut c = Collector {
            sys,
            disks: Disks::new_with_refreshed_list()?,
            nets: Networks::new_with_refreshed_list()?,
            sensors: Components::new_with_refreshed_list().ok(),
            users: Users::new_with_refreshed_list().ok(),
            gpu: gpu::Gpus::new(),
            platform: platform::Platform::default(),
            meta: HashMap::new(),
            slow,
            home: dirs::home_dir(),
            cpu_name,
            last: Instant::now(),
            tick: 0,
        };
        // Rates need two readings, so take the first one now.
        c.refresh_processes();
        c.last = Instant::now();
        Ok(c)
    }

    fn refresh_processes(&mut self) {
        // A process caught between fork and exec shows its parent's command, so re-read now and then.
        let text = if self.tick.is_multiple_of(10) { UpdateKind::Always } else { UpdateKind::OnlyIfNotSet };
        let mut kind = ProcessRefreshKind::nothing()
            .with_cpu()
            .with_memory()
            .with_disk_usage()
            .with_user(UpdateKind::OnlyIfNotSet)
            .with_cwd(text)
            .with_exe(text)
            .with_cmd(text)
            .without_tasks();
        // On Linux the drivers give this directly.
        if cfg!(not(target_os = "linux")) {
            kind = kind.with_gpu_usage().with_gpu_memory();
        }
        self.sys.refresh_processes_specifics(ProcessesToUpdate::All, true, kind);
    }

    pub fn sample(&mut self) -> Snapshot {
        self.tick += 1;
        self.sys.refresh_cpu_specifics(CpuRefreshKind::everything());
        self.sys.refresh_memory();
        self.refresh_processes();
        self.disks.refresh(true);
        self.nets.refresh(true);
        if self.tick % 2 == 1
            && let Some(s) = &mut self.sensors {
                s.refresh(false);
            }
        let now = Instant::now();
        let secs = now.duration_since(self.last).as_secs_f64().max(0.05);
        self.last = now;

        let live: HashSet<u32> = self.sys.processes().keys().map(|p| p.as_u32()).collect();
        self.meta.retain(|pid, _| live.contains(pid));
        self.update_meta();
        let gpu = self.gpu.sample(&live, &self.sys, secs);
        let mut snap = Snapshot {
            ts: crate::util::now_ms(),
            cpu: self.cpu(secs),
            mem: self.mem(),
            disks: self.disks(secs),
            nets: self.nets(secs),
            battery: self.platform.battery(),
            procs: self.procs(&gpu.procs, secs),
            gpus: gpu.gpus,
            containers: Vec::new(),
            services: Vec::new(),
        };
        self.add_slow(&mut snap);
        snap
    }

    fn update_meta(&mut self) {
        let procs = self.sys.processes();
        let mut fresh = Vec::new();
        for (pid, p) in procs {
            // Changes when a process replaces itself with another program.
            let exec = {
                use std::hash::{Hash, Hasher};
                let mut h = std::collections::hash_map::DefaultHasher::new();
                p.name().hash(&mut h);
                p.cmd().first().hash(&mut h);
                p.cwd().hash(&mut h);
                h.finish()
            };
            if self.meta.get(&pid.as_u32()).is_some_and(|m| m.start == p.start_time() && m.seen_exec == exec) {
                continue;
            }
            let args: Vec<String> = p.cmd().iter().map(|a| a.to_string_lossy().into_owned()).collect();
            let comm = p.name().to_string_lossy();
            let raw = Raw { comm: &comm, exe: p.exe(), args: &args, cwd: p.cwd() };
            let name = identity::program(&raw);
            let kernel = cfg!(target_os = "linux") && args.is_empty() && p.exe().is_none() && (pid.as_u32() == 2 || p.parent().is_some_and(|x| x.as_u32() == 2));
            let app = if kernel { "Linux kernel".to_string() } else { identity::app(&name, &raw) };
            let label = identity::label(&name, &app, &raw, self.home.as_deref());
            let user = p.user_id().and_then(|u| self.users.as_ref()?.get_user_by_id(u)).map(|u| u.name().to_string());
            let origin = platform::origin(pid.as_u32());
            fresh.push(pid.as_u32());
            self.meta.insert(
                pid.as_u32(),
                Meta {
                    start: p.start_time(),
                    seen_exec: exec,
                    label: label.into(),
                    app: app.into(),
                    cmd: if args.is_empty() { name.as_str().into() } else { args.join(" ").into() },
                    name: name.into(),
                    user: user.unwrap_or_default().into(),
                    origin,
                },
            );
        }
        // Helpers such as WebKitWebProcess belong to whichever app started them.
        for pid in fresh {
            if !self.meta.get(&pid).is_some_and(|m| identity::is_helper(&m.name)) {
                continue;
            }
            let mut at = pid;
            for _ in 0..12 {
                let Some(parent) = procs.get(&sysinfo::Pid::from_u32(at)).and_then(|p| p.parent()).map(|p| p.as_u32()) else { break };
                let Some(m) = self.meta.get(&parent) else { break };
                if identity::is_launcher(&m.name) {
                    break;
                }
                if !identity::is_helper(&m.name) {
                    let app = m.app.clone();
                    self.meta.get_mut(&pid).expect("checked above").app = app;
                    break;
                }
                at = parent;
            }
        }
    }

    fn procs(&self, gpu: &HashMap<u32, gpu::ProcGpu>, secs: f64) -> Vec<Proc> {
        let cores = self.sys.cpus().len().max(1) as f32;
        let mut v: Vec<Proc> = self
            .sys
            .processes()
            .iter()
            .filter_map(|(pid, p)| {
                let id = pid.as_u32();
                let m = self.meta.get(&id)?;
                let io = p.disk_usage();
                let g = gpu.get(&id).copied().unwrap_or_default();
                Some(Proc {
                    pid: id,
                    ppid: p.parent().map_or(0, |x| x.as_u32()),
                    start: m.start,
                    name: m.name.clone(),
                    app: m.app.clone(),
                    label: m.label.clone(),
                    cmd: m.cmd.clone(),
                    user: m.user.clone(),
                    cpu: (p.cpu_usage() / cores).clamp(0.0, 100.0),
                    mem: p.memory(),
                    mem_shared: platform::shared_memory(id).min(p.memory()),
                    gpu: g.percent,
                    vram: g.mem,
                    card: (g != gpu::ProcGpu::default()).then_some(g.card),
                    read_bps: (io.read_bytes as f64 / secs) as u64,
                    write_bps: (io.written_bytes as f64 / secs) as u64,
                    state: state_char(p.status()),
                    container: m.origin.container.clone(),
                    service: m.origin.service.clone(),
                })
            })
            .collect();
        v.sort_unstable_by_key(|p| p.pid);
        v
    }

    fn cpu(&mut self, secs: f64) -> Cpu {
        let cpus = self.sys.cpus();
        let load = System::load_average().map(|l| [l.one as f32, l.five as f32, l.fifteen as f32]).unwrap_or_default();
        Cpu {
            name: self.cpu_name.clone(),
            percent: self.sys.global_cpu_usage(),
            cores: cpus.iter().map(|c| c.usage()).collect(),
            freq_mhz: cpus.iter().map(|c| c.frequency()).max().unwrap_or(0),
            temp_c: self.sensors.as_ref().and_then(cpu_temp),
            power_w: self.platform.cpu_power(secs),
            load,
            uptime_s: System::uptime().unwrap_or(0),
        }
    }

    fn mem(&self) -> Mem {
        let s = &self.sys;
        let (swap_held, kernel) = platform::system_memory();
        Mem {
            swap_held,
            kernel,
            total: s.total_memory(),
            used: s.used_memory(),
            available: s.available_memory(),
            swap_total: s.total_swap(),
            swap_used: s.used_swap(),
        }
    }

    fn disks(&self, secs: f64) -> Vec<Disk> {
        let mut seen = HashSet::new();
        let mut v: Vec<Disk> = self
            .disks
            .iter()
            .filter(|d| {
                let fs = d.file_system().to_string_lossy();
                d.total_space() > 0 && real_disk(&fs, d.mount_point(), d.is_read_only(), d.available_space())
            })
            .map(|d| {
                let io = d.usage();
                Disk {
                    device: d.name().to_string_lossy().as_ref().into(),
                    mount: d.mount_point().to_string_lossy().as_ref().into(),
                    fs: d.file_system().to_string_lossy().as_ref().into(),
                    total: d.total_space(),
                    used: d.total_space().saturating_sub(d.available_space()),
                    read_bps: (io.read_bytes as f64 / secs) as u64,
                    write_bps: (io.written_bytes as f64 / secs) as u64,
                }
            })
            .collect();
        // The same device can be mounted many times; the shortest path is the main one.
        v.sort_by_key(|d| (d.mount.len(), d.mount.clone()));
        v.retain(|d| seen.insert(d.device.clone()));
        v
    }

    fn nets(&self, secs: f64) -> Vec<Net> {
        let mut v: Vec<Net> = self
            .nets
            .iter()
            .map(|(n, d)| (n.to_string_lossy(), d))
            .filter(|(n, d)| {
                let virt = ["lo", "veth", "br-", "docker", "virbr", "Loopback", "utun", "awdl", "llw", "anpi", "ap1", "bridge", "gif", "stf"];
                !virt.iter().any(|p| n.starts_with(p)) && d.total_received() > 0
            })
            .map(|(n, d)| Net {
                name: n.as_ref().into(),
                rx_bps: (d.received() as f64 / secs) as u64,
                tx_bps: (d.transmitted() as f64 / secs) as u64,
                rx_total: d.total_received(),
                tx_total: d.total_transmitted(),
                ip: d.ip_networks().iter().map(|i| i.addr).min_by_key(|a| a.is_ipv6()).map(|a| a.to_string().into()),
            })
            .collect();
        v.sort_by_key(|n| std::cmp::Reverse(n.rx_total + n.tx_total));
        v
    }

    /// Adds containers and services, and credits them with their processes' use.
    fn add_slow(&self, snap: &mut Snapshot) {
        {
            let slow = self.slow.lock().unwrap_or_else(|e| e.into_inner());
            snap.containers = slow.containers.clone();
            snap.services = slow.services.clone();
        }
        let names: HashMap<Arc<str>, Arc<str>> = snap.containers.iter().map(|c| (c.id.clone(), c.name.clone())).collect();
        let mut by_container: HashMap<Arc<str>, Tally> = HashMap::new();
        let mut by_service: HashMap<(Arc<str>, Option<u32>), Tally> = HashMap::new();
        for p in &mut snap.procs {
            let Some(origin) = self.meta.get(&p.pid).map(|m| &m.origin) else { continue };
            if let Some(id) = &p.container {
                by_container.entry(id.clone()).or_default().add(p, &origin.container_group);
                if let Some(n) = names.get(id) {
                    p.label = n.clone();
                    p.container = Some(n.clone());
                }
            }
            if let Some(s) = &p.service {
                by_service.entry((s.clone(), origin.service_user)).or_default().add(p, &origin.service_group);
            }
        }
        // Programs that say nothing about themselves: their service's description, or who uses them.
        let about: HashMap<(&str, bool), &Arc<str>> = snap.services.iter().map(|s| ((&*s.name, s.user), &s.description)).collect();
        let owners = crate::group::owners(&snap.procs);
        let apps: Vec<Arc<str>> = snap.procs.iter().map(|p| p.app.clone()).collect();
        for (i, p) in snap.procs.iter_mut().enumerate().filter(|(_, p)| p.label.is_empty() && &*p.app != "Linux kernel") {
            let user = self.meta.get(&p.pid).is_some_and(|m| m.origin.service_user.is_some());
            // Whatever a message asks for starts under the message service, so that says nothing.
            let service = p.service.as_ref().filter(|s| !s.starts_with("dbus")).and_then(|s| about.get(&(&**s, user))).filter(|d| !d.is_empty());
            if apps[owners[i]] != p.app {
                p.label = format!("started by {}", apps[owners[i]]).into();
            } else if let Some(d) = service {
                p.label = (*d).clone();
            }
        }
        for c in &mut snap.containers {
            if let Some(t) = by_container.get(&c.id) {
                (c.cpu, c.mem, c.vram) = (t.cpu, t.mem(), t.vram);
            }
        }
        let me = platform::user_id();
        for s in &mut snap.services {
            // The system and the user can each have a service with the same name.
            if let Some(t) = by_service.get(&(s.name.clone(), me.filter(|_| s.user))) {
                (s.cpu, s.mem) = (t.cpu, t.mem());
            }
        }
    }
}

/// What the processes of one container or service use together.
#[derive(Default)]
struct Tally {
    cpu: f32,
    vram: u64,
    own: u64,
    shared: u64,
    group: Option<Arc<str>>,
}

impl Tally {
    fn add(&mut self, p: &Proc, group: &Option<Arc<str>>) {
        self.cpu += p.cpu;
        self.vram += p.vram;
        self.own += p.mem.saturating_sub(p.mem_shared);
        self.shared = self.shared.max(p.mem_shared);
        if self.group.is_none() {
            self.group = group.clone();
        }
    }

    fn mem(&self) -> u64 {
        self.group.as_deref().and_then(platform::group_memory).unwrap_or(self.own + self.shared)
    }
}

fn spawn_slow(slot: std::sync::Weak<Mutex<Slow>>) {
    std::thread::Builder::new()
        .name("containers".into())
        .spawn(move || {
            while slot.strong_count() > 0 {
                let fresh = Slow { containers: containers::list(), services: services::list() };
                match slot.upgrade() {
                    Some(s) => *s.lock().unwrap_or_else(|e| e.into_inner()) = fresh,
                    None => return,
                }
                std::thread::sleep(Duration::from_secs(5));
            }
        })
        .ok();
}

fn tidy_cpu_name(s: &str) -> String {
    s.replace("(R)", "").replace("(TM)", "").replace("CPU ", "").split(" @ ").next().unwrap_or(s).split_whitespace().collect::<Vec<_>>().join(" ")
}

fn cpu_temp(c: &Components) -> Option<f32> {
    const BEST: &[&str] = &["package id", "tctl", "tdie", "cpu die", "pmu tdie", "soc", "cpu"];
    BEST.iter().find_map(|want| {
        c.iter().find(|s| s.label().to_lowercase().contains(want)).and_then(|s| s.temperature()).filter(|t| *t > 0.0 && *t < 150.0)
    })
}

fn state_char(s: ProcessStatus) -> char {
    match s {
        ProcessStatus::Run => 'R',
        ProcessStatus::Zombie | ProcessStatus::Dead => 'Z',
        ProcessStatus::Stop | ProcessStatus::Tracing => 'T',
        ProcessStatus::UninterruptibleDiskSleep => 'D',
        _ => 'S',
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn images_that_are_always_full_are_not_disks() {
        let real = |fs, at, read_only, free| real_disk(fs, Path::new(at), read_only, free);
        assert!(!real("fuse.pdfcraft-0.23.2-linux-x86_64.AppImage", "/tmp/.mount_pdfcraCpNDeJ", true, 0));
        assert!(!real("iso9660", "/media/me/Mint", true, 0));
        assert!(!real("squashfs", "/", true, 0));
        // A disk that really is full still counts, and so does a read-only one with space left.
        assert!(real("ext4", "/home", false, 0));
        assert!(real("ext4", "/mnt/backup", true, 5 << 30));
        assert!(real("ext4", "/", true, 0));
    }
}
