//! Intel and AMD on Linux, read from files the kernel provides. No admin rights
//! needed: without them, Intel use covers the current user's processes only.
use super::{ProcGpu, Sample};
use crate::model::{Gpu, Vendor};
use crate::util::{read_num, read_trim};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

struct Card {
    pci: String,
    dir: PathBuf,
    vendor: Vendor,
    name: Arc<str>,
}

/// One program's connection to a GPU, as the kernel reports it.
#[derive(Clone, Debug, Default, PartialEq)]
struct Client {
    pci: String,
    id: u64,
    /// Engine name to (busy, clock). The clock is 0 when busy is in nanoseconds.
    engines: HashMap<String, (u64, u64)>,
    capacity: HashMap<String, u64>,
    mem: u64,
}

pub struct Drm {
    proc_dir: PathBuf,
    cards: Vec<Card>,
    /// Which open files of each process are GPU connections.
    files: HashMap<u32, Vec<String>>,
    before: HashMap<(String, u64), HashMap<String, (u64, u64)>>,
    is_root: bool,
    tick: u64,
}

impl Drm {
    pub fn new(root: &Path) -> Self {
        let mut cards: Vec<Card> = std::fs::read_dir(root.join("sys/class/drm"))
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().strip_prefix("card").is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit())))
            .filter_map(|e| card(root, e.path()))
            .collect();
        cards.sort_by(|a, b| a.pci.cmp(&b.pci));
        Drm {
            proc_dir: root.join("proc"),
            cards,
            files: HashMap::new(),
            before: HashMap::new(),
            is_root: unsafe { libc::geteuid() } == 0,
            tick: 0,
        }
    }

    pub fn sample(&mut self, out: &mut Sample, live: &HashSet<u32>, secs: f64) {
        if self.cards.is_empty() {
            return;
        }
        // Finding GPU files means listing every open file, so only new processes are
        // checked each time and everything is checked again now and then.
        if self.tick.is_multiple_of(10) {
            self.files.clear();
        }
        self.tick += 1;
        self.files.retain(|pid, _| live.contains(pid));
        for pid in live {
            self.files.entry(*pid).or_insert_with(|| gpu_files(&self.proc_dir, *pid));
        }

        let mut now: HashMap<(String, u64), HashMap<String, (u64, u64)>> = HashMap::new();
        // Use of each engine per GPU, counting a connection once even if processes share it.
        let mut engines: HashMap<String, HashMap<String, f32>> = HashMap::new();
        let mut card_mem: HashMap<String, u64> = HashMap::new();
        let first_card = out.gpus.len();
        for (pid, files) in &self.files {
            let mut mine: HashMap<(String, u64), Client> = HashMap::new();
            for f in files {
                let text = std::fs::read_to_string(self.proc_dir.join(format!("{pid}/fdinfo/{f}"))).unwrap_or_default();
                if let Some(c) = parse_fdinfo(&text) {
                    mine.insert((c.pci.clone(), c.id), c);
                }
            }
            let mut totals: HashMap<u8, ProcGpu> = HashMap::new();
            for (key, c) in mine {
                let card = first_card + self.cards.iter().position(|k| k.pci == key.0).unwrap_or(0);
                let total = totals.entry(card as u8).or_default();
                let mut busiest: f32 = 0.0;
                let first_time = !now.contains_key(&key);
                for (engine, &(busy, clock)) in &c.engines {
                    let Some(&(busy0, clock0)) = self.before.get(&key).and_then(|b| b.get(engine)) else { continue };
                    let span = if clock > 0 { clock.saturating_sub(clock0) as f64 } else { secs * 1e9 };
                    if span <= 0.0 {
                        continue;
                    }
                    let cap = c.capacity.get(engine).copied().unwrap_or(1).max(1) as f64;
                    let p = (busy.saturating_sub(busy0) as f64 / span / cap * 100.0).clamp(0.0, 100.0) as f32;
                    busiest = busiest.max(p);
                    if first_time {
                        *engines.entry(key.0.clone()).or_default().entry(engine.clone()).or_default() += p;
                    }
                }
                if first_time {
                    *card_mem.entry(key.0.clone()).or_default() += c.mem;
                }
                total.percent += busiest;
                total.mem += c.mem;
                now.insert(key, c.engines);
            }
            for (card, total) in totals {
                if total != ProcGpu::default() {
                    out.add(*pid, ProcGpu { card, percent: total.percent.min(100.0), ..total });
                }
            }
        }
        self.before = now;
        for card in &self.cards {
            out.gpus.push(self.read_card(card, engines.get(&card.pci), card_mem.get(&card.pci).copied()));
        }
    }

    fn read_card(&self, card: &Card, engines: Option<&HashMap<String, f32>>, client_mem: Option<u64>) -> Gpu {
        let dev = card.dir.join("device");
        let engine = |names: &[&str]| engines.and_then(|e| names.iter().filter_map(|n| e.get(*n)).copied().reduce(f32::max)).map(|p| p.min(100.0));
        let busiest = engines.and_then(|e| e.values().copied().reduce(f32::max)).unwrap_or(0.0).min(100.0);
        let hw = std::fs::read_dir(dev.join("hwmon")).into_iter().flatten().flatten().next().map(|e| e.path());
        let hw = |f: &str| hw.as_ref().and_then(|h| read_num::<f64>(h.join(f)));
        let mut g = Gpu { vendor: card.vendor, name: card.name.clone(), ..Default::default() };
        g.temp_c = hw("temp1_input").map(|t| (t / 1000.0) as f32);
        g.power_w = hw("power1_average").or_else(|| hw("power1_input")).map(|p| (p / 1e6) as f32);
        g.power_limit_w = hw("power1_cap").map(|p| (p / 1e6) as f32).filter(|p| *p > 0.0);
        if card.vendor == Vendor::Amd {
            g.percent = read_num(dev.join("gpu_busy_percent")).or(Some(busiest));
            g.mem_used = read_num(dev.join("mem_info_vram_used"));
            g.mem_total = read_num(dev.join("mem_info_vram_total"));
            g.clock_mhz = hw("freq1_input").map(|f| (f / 1e6) as u32);
            g.mem_clock_mhz = hw("freq2_input").map(|f| (f / 1e6) as u32);
            g.fan_percent = hw("pwm1").map(|p| (p / hw("pwm1_max").unwrap_or(255.0) * 100.0) as f32);
            g.encode_percent = engine(&["enc", "enc_1"]);
            g.decode_percent = engine(&["dec", "jpeg"]);
        } else {
            g.percent = Some(busiest);
            g.mem_used = client_mem.or(Some(0));
            g.own_processes_only = !self.is_root;
            // i915 lists its engines under gt/, xe under tile0/gt0/freq0/.
            let gt = card.dir.join("gt/gt0");
            let xe = dev.join("tile0/gt0/freq0");
            g.clock_mhz = read_num(gt.join("rps_act_freq_mhz")).or_else(|| read_num(xe.join("act_freq")));
            g.clock_max_mhz = read_num(gt.join("rps_RP0_freq_mhz")).or_else(|| read_num(xe.join("rp0_freq")));
            g.decode_percent = engine(&["video", "vcs"]);
            let on = |r: &str| read_num::<u32>(gt.join(format!("throttle_reason_{r}"))) == Some(1);
            g.throttle = if on("thermal") || on("prochot") {
                Some("too hot".into())
            } else if on("pl1") || on("pl2") || on("pl4") {
                Some("at its power limit".into())
            } else {
                None
            };
        }
        g
    }
}

fn card(root: &Path, dir: PathBuf) -> Option<Card> {
    let dev = dir.join("device");
    let vendor_id = read_trim(dev.join("vendor"))?;
    let vendor = match vendor_id.as_str() {
        "0x8086" => Vendor::Intel,
        "0x1002" => Vendor::Amd,
        // NVIDIA is read through its driver; the rest offer nothing to read here.
        _ => return None,
    };
    let uevent = read_trim(dev.join("uevent")).unwrap_or_default();
    let pci = uevent.lines().find_map(|l| l.strip_prefix("PCI_SLOT_NAME="))?.to_string();
    let device_id = read_trim(dev.join("device")).unwrap_or_default();
    let name = pci_name(root, &vendor_id, &device_id).unwrap_or_else(|| format!("{vendor:?} graphics"));
    Some(Card { pci, dir, vendor, name: name.into() })
}

/// Looks a device up in the system's list of PCI names.
fn pci_name(root: &Path, vendor: &str, device: &str) -> Option<String> {
    let text = ["usr/share/misc/pci.ids", "usr/share/hwdata/pci.ids"].iter().find_map(|p| std::fs::read(root.join(p)).ok())?;
    let text = String::from_utf8_lossy(&text);
    let (vendor, device) = (vendor.strip_prefix("0x")?, device.strip_prefix("0x")?);
    let line = text
        .lines()
        .skip_while(|l| !l.starts_with(vendor))
        .skip(1)
        .take_while(|l| l.starts_with(['\t', '#']))
        .find_map(|l| l.strip_prefix('\t')?.strip_prefix(device))?
        .trim();
    // "Arrow Lake-P [Intel Graphics]" reads better as "Intel Graphics (Arrow Lake-P)".
    Some(match line.split_once(" [") {
        Some((code, product)) => format!("{} ({code})", product.trim_end_matches(']')),
        None => line.to_string(),
    })
}

fn gpu_files(proc_dir: &Path, pid: u32) -> Vec<String> {
    std::fs::read_dir(proc_dir.join(format!("{pid}/fd")))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| std::fs::read_link(e.path()).is_ok_and(|t| t.starts_with("/dev/dri/")))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect()
}

fn parse_fdinfo(text: &str) -> Option<Client> {
    let mut c = Client::default();
    let mut has_id = false;
    let mut total_cycles: HashMap<&str, u64> = HashMap::new();
    // Drivers report memory in several ways; the most exact one available wins.
    let (mut vram, mut resident, mut shared, mut total) = (None, None, 0u64, 0u64);
    for line in text.lines() {
        let Some((key, value)) = line.split_once(':') else { continue };
        let Some(key) = key.strip_prefix("drm-") else { continue };
        let value = value.trim();
        let num = value.split(' ').next().and_then(|n| n.parse::<u64>().ok());
        let size = || num.unwrap_or(0) * if value.ends_with("MiB") { 1 << 20 } else if value.ends_with("KiB") { 1 << 10 } else { 1 };
        match key {
            "pdev" => c.pci = value.to_string(),
            "client-id" => {
                c.id = num?;
                has_id = true;
            }
            "memory-vram" => vram = Some(size()),
            _ => {
                if let Some(e) = key.strip_prefix("engine-capacity-") {
                    c.capacity.insert(e.into(), num?);
                } else if let Some(e) = key.strip_prefix("engine-") {
                    c.engines.insert(e.into(), (num?, 0));
                } else if let Some(e) = key.strip_prefix("total-cycles-") {
                    total_cycles.insert(e, num?);
                } else if let Some(e) = key.strip_prefix("cycles-") {
                    c.engines.insert(e.into(), (num?, 0));
                } else if key.starts_with("resident-") {
                    *resident.get_or_insert(0) += size();
                } else if key.starts_with("shared-") {
                    shared += size();
                } else if key.starts_with("total-") {
                    total += size();
                }
            }
        }
    }
    for (e, clock) in total_cycles {
        if let Some(v) = c.engines.get_mut(e) {
            v.1 = clock;
        }
    }
    // Memory a program asked for but that isn't loaded ("total") would read far too high.
    // A shared buffer is nearly always one window's picture, held by its app and by the
    // desktop showing it, so each counts half and the sum over all programs stays right.
    c.mem = vram.or(resident.map(|r| r - shared.min(r) / 2)).unwrap_or(total);
    (has_id && !c.pci.is_empty()).then_some(c)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const I915: &str = "pos:\t0\ndrm-driver:\ti915\ndrm-client-id:\t605\ndrm-pdev:\t0000:00:02.0\ndrm-total-system0:\t2048 KiB\ndrm-resident-system0:\t0\ndrm-engine-render:\t1000000 ns\ndrm-engine-video:\t0 ns\ndrm-engine-capacity-video:\t2\n";

    #[test]
    fn reads_each_driver() {
        let c = parse_fdinfo(I915).unwrap();
        assert_eq!((c.id, c.mem, c.engines["render"], c.capacity["video"]), (605, 0, (1_000_000, 0), 2), "asked for, but not loaded");
        // Older drivers don't say how much is loaded.
        assert_eq!(parse_fdinfo(&I915.replace("drm-resident-system0:\t0\n", "")).unwrap().mem, 2 << 20);
        let half = I915.replace("resident-system0:\t0", "resident-system0:\t1000 KiB\ndrm-shared-system0:\t600 KiB");
        assert_eq!(parse_fdinfo(&half).unwrap().mem, 700 << 10);
        let xe = parse_fdinfo("drm-client-id: 3\ndrm-pdev: a\ndrm-cycles-rcs: 50\ndrm-total-cycles-rcs: 200\ndrm-resident-vram0: 5 MiB\n").unwrap();
        assert_eq!((xe.engines["rcs"], xe.mem), ((50, 200), 5 << 20));
        let amd = parse_fdinfo("drm-client-id: 3\ndrm-pdev: a\ndrm-memory-vram: 1024 KiB\ndrm-memory-gtt: 9 KiB\ndrm-total-vram: 7 MiB\ndrm-engine-gfx: 5 ns\n").unwrap();
        assert_eq!(amd.mem, 1 << 20);
        assert!(parse_fdinfo("pos: 0\nflags: 02\n").is_none());
    }

    /// Builds a pretend machine, so AMD can be tested without the hardware.
    fn machine(vendor: &str) -> tempfile::TempDir {
        let t = tempfile::tempdir().unwrap();
        let dev = t.path().join("sys/class/drm/card0/device");
        fs::create_dir_all(dev.join("hwmon/hwmon3")).unwrap();
        fs::create_dir_all(t.path().join("sys/class/drm/card0-DP-1")).unwrap();
        fs::write(dev.join("vendor"), vendor).unwrap();
        fs::write(dev.join("device"), "0x744c\n").unwrap();
        fs::write(dev.join("uevent"), "DRIVER=x\nPCI_SLOT_NAME=0000:03:00.0\n").unwrap();
        fs::create_dir_all(t.path().join("usr/share/misc")).unwrap();
        fs::write(t.path().join("usr/share/misc/pci.ids"), "1002  AMD\n\t744c  Navi 31 [Radeon RX 7900 XTX]\n\t\t1002 0001  Sub\n10de  NVIDIA\n").unwrap();
        for (f, v) in [("gpu_busy_percent", "42"), ("mem_info_vram_used", "1000"), ("mem_info_vram_total", "4000")] {
            fs::write(dev.join(f), v).unwrap();
        }
        for (f, v) in [("temp1_input", "61000"), ("power1_average", "150000000"), ("freq1_input", "2400000000"), ("pwm1", "128")] {
            fs::write(dev.join("hwmon/hwmon3").join(f), v).unwrap();
        }
        t
    }

    fn connect(t: &tempfile::TempDir, pid: u32, fd: u32, client: u32, busy_ns: u64) {
        let p = t.path().join(format!("proc/{pid}"));
        fs::create_dir_all(p.join("fd")).unwrap();
        fs::create_dir_all(p.join("fdinfo")).unwrap();
        let link = p.join(format!("fd/{fd}"));
        if !link.is_symlink() {
            std::os::unix::fs::symlink("/dev/dri/renderD128", link).unwrap();
        }
        fs::write(p.join(format!("fdinfo/{fd}")), format!("drm-client-id: {client}\ndrm-pdev: 0000:03:00.0\ndrm-memory-vram: 1 MiB\ndrm-engine-gfx: {busy_ns} ns\n")).unwrap();
    }

    #[test]
    fn reads_an_amd_card() {
        let t = machine("0x1002\n");
        let mut s = Sample::default();
        Drm::new(t.path()).sample(&mut s, &HashSet::new(), 1.0);
        let g = &s.gpus[0];
        assert_eq!((&*g.name, g.percent, g.mem_percent()), ("Radeon RX 7900 XTX (Navi 31)", Some(42.0), Some(25.0)));
        assert_eq!((g.temp_c, g.power_w, g.clock_mhz), (Some(61.0), Some(150.0), Some(2400)));
    }

    #[test]
    fn measures_each_process() {
        let t = machine("0x8086\n");
        let live = HashSet::from([10, 11]);
        let mut d = Drm::new(t.path());
        // Process 10 opened the same connection twice, and shares it with process 11.
        for (pid, fd) in [(10, 5), (10, 6), (11, 5)] {
            connect(&t, pid, fd, 1, 0);
        }
        d.sample(&mut Sample::default(), &live, 1.0);
        for (pid, fd) in [(10, 5), (10, 6), (11, 5)] {
            connect(&t, pid, fd, 1, 300_000_000);
        }
        let mut s = Sample::default();
        d.sample(&mut s, &live, 1.0);
        assert!((s.procs[&10].percent - 30.0).abs() < 0.1);
        assert_eq!(s.procs[&10].mem, 1 << 20);
        // The shared connection must not count twice towards the whole GPU.
        assert!((s.gpus[0].percent.unwrap() - 30.0).abs() < 0.1);
        assert_eq!(s.gpus[0].mem_used, Some(1 << 20));
    }
}
