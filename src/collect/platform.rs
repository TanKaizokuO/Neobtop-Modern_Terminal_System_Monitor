//! Small readings that only some systems offer.
use crate::model::Battery;
use std::sync::Arc;

/// Which container and service a process runs in.
#[derive(Default, Clone)]
pub struct Origin {
    pub container: Option<Arc<str>>,
    pub service: Option<Arc<str>>,
    /// The user whose own service this is; none for the system's.
    pub service_user: Option<u32>,
    /// Kernel control groups of the two, for reading their memory.
    pub container_group: Option<Arc<str>>,
    pub service_group: Option<Arc<str>>,
}

#[derive(Default)]
pub struct Platform {
    #[cfg(target_os = "linux")]
    energy: Option<u64>,
}

#[cfg(target_os = "linux")]
mod imp {
    use super::*;
    use crate::util::{read_num, read_trim};

    impl Platform {
        /// Needs admin rights on most systems, and stays empty without them.
        pub fn cpu_power(&mut self, secs: f64) -> Option<f32> {
            let now: u64 = read_num("/sys/class/powercap/intel-rapl:0/energy_uj")?;
            let before = self.energy.replace(now)?;
            now.checked_sub(before).map(|d| (d as f64 / 1e6 / secs) as f32)
        }

        pub fn battery(&self) -> Option<Battery> {
            let dir = std::fs::read_dir("/sys/class/power_supply").ok()?.flatten().map(|e| e.path()).find(|p| {
                read_trim(p.join("type")).as_deref() == Some("Battery") && read_trim(p.join("scope")).as_deref() != Some("Device")
            })?;
            let micro = |f: &str| read_num::<f64>(dir.join(f));
            let watts = micro("power_now").map(|w| w / 1e6).or_else(|| Some(micro("current_now")? * micro("voltage_now")? / 1e12));
            Some(Battery {
                percent: read_num(dir.join("capacity"))?,
                charging: read_trim(dir.join("status")).as_deref() == Some("Charging"),
                power_w: watts.map(|w| w.abs() as f32).filter(|w| *w > 0.05),
            })
        }
    }

    /// Bytes of a process's memory that others may share.
    pub fn shared_memory(pid: u32) -> u64 {
        let page = 4096.max(unsafe { libc::sysconf(libc::_SC_PAGESIZE) } as u64);
        std::fs::read_to_string(format!("/proc/{pid}/statm"))
            .ok()
            .and_then(|s| s.split(' ').nth(2)?.parse::<u64>().ok())
            .map_or(0, |pages| pages * page)
    }

    /// Memory that holds compressed swap, and memory the kernel can't give back.
    pub fn system_memory() -> (u64, u64) {
        let info = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
        let (zswap, kernel) = parse_meminfo(&info);
        let zram: u64 = std::fs::read_to_string("/proc/swaps")
            .unwrap_or_default()
            .lines()
            .filter_map(|l| l.split_whitespace().next()?.strip_prefix("/dev/zram"))
            .filter_map(|n| read_trim(format!("/sys/block/zram{n}/mm_stat"))?.split_whitespace().nth(2)?.parse::<u64>().ok())
            .sum();
        (zswap + zram, kernel)
    }

    pub fn parse_meminfo(text: &str) -> (u64, u64) {
        let sum = |names: &[&str]| {
            let of = |l: &str| l.split_once(':').filter(|(k, _)| names.contains(k)).and_then(|(_, v)| v.split_whitespace().next()?.parse::<u64>().ok());
            text.lines().filter_map(of).sum::<u64>() * 1024
        };
        (sum(&["Zswap"]), sum(&["SUnreclaim", "KernelStack", "PageTables", "Percpu"]))
    }

    pub fn origin(pid: u32) -> Origin {
        std::fs::read_to_string(format!("/proc/{pid}/cgroup")).map(|s| parse_cgroup(&s)).unwrap_or_default()
    }

    pub fn parse_cgroup(text: &str) -> Origin {
        let mut o = Origin::default();
        let parts = text.lines().flat_map(|l| {
            let path = l.splitn(3, ':').nth(2).unwrap_or("");
            // Each part together with the path that leads up to it.
            path.split('/').map(move |part| (part, &path[..part.as_ptr() as usize - path.as_ptr() as usize + part.len()]))
        });
        for (part, group) in parts {
            if let Some(uid) = part.strip_prefix("user@").and_then(|p| p.strip_suffix(".service")?.parse().ok()) {
                o.service_user = Some(uid);
                continue;
            }
            let id = part.trim_end_matches(".scope");
            let id = ["docker-", "libpod-", "cri-containerd-", "crio-"].iter().find_map(|p| id.strip_prefix(p)).unwrap_or(id);
            if id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit()) {
                o.container = Some(id.into());
                o.container_group = Some(group.into());
            } else if part.ends_with(".service") {
                o.service = Some(part.into());
                o.service_group = Some(group.into());
            }
        }
        o
    }

    /// Memory of a control group as `docker stats` counts it: everything except file
    /// data the kernel can drop at any time.
    pub fn group_memory(group: &str) -> Option<u64> {
        let dir = format!("/sys/fs/cgroup{group}");
        let now: u64 = read_num(format!("{dir}/memory.current"))?;
        let stat = std::fs::read_to_string(format!("{dir}/memory.stat")).ok()?;
        let idle = stat.lines().find_map(|l| l.strip_prefix("inactive_file ")?.parse().ok()).unwrap_or(0);
        Some(now.saturating_sub(idle))
    }

    pub fn user_id() -> Option<u32> {
        Some(unsafe { libc::getuid() })
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn finds_containers_and_services() {
            let id = "a0".repeat(32);
            for path in [format!("0::/system.slice/docker-{id}.scope"), format!("0::/user.slice/libpod-{id}.scope/container"), format!("5:cpu:/docker/{id}")] {
                assert_eq!(parse_cgroup(&path).container.as_deref(), Some(id.as_str()), "{path}");
            }
            assert_eq!(parse_cgroup("0::/system.slice/nginx.service").service.as_deref(), Some("nginx.service"));
            let own = parse_cgroup("0::/user.slice/user-1000.slice/user@1000.service/session.slice/dbus.service/inner\n");
            assert_eq!((own.service.as_deref(), own.service_user), (Some("dbus.service"), Some(1000)));
            assert_eq!(own.service_group.as_deref(), Some("/user.slice/user-1000.slice/user@1000.service/session.slice/dbus.service"));
            let app = parse_cgroup("0::/user.slice/user-1000.slice/user@1000.service/app.slice/app-x.scope");
            assert!(app.service.is_none() && app.container.is_none());
        }

        #[test]
        fn finds_the_systems_own_memory() {
            let text = "MemTotal: 1000 kB\nZswap: 7 kB\nZswapped: 90 kB\nSlab: 50 kB\nSUnreclaim: 20 kB\nKernelStack: 3 kB\nPageTables: 4 kB\nSecPageTables: 9 kB\nPercpu: 1 kB\n";
            assert_eq!(parse_meminfo(text), (7 << 10, 28 << 10));
            assert_eq!(parse_meminfo(""), (0, 0));
        }
    }
}

#[cfg(not(target_os = "linux"))]
mod imp {
    use super::*;

    impl Platform {
        pub fn cpu_power(&mut self, _secs: f64) -> Option<f32> {
            None
        }
        pub fn battery(&self) -> Option<Battery> {
            None
        }
    }
    pub fn shared_memory(_pid: u32) -> u64 {
        0
    }
    pub fn system_memory() -> (u64, u64) {
        (0, 0)
    }
    pub fn origin(_pid: u32) -> Origin {
        Origin::default()
    }
    pub fn group_memory(_group: &str) -> Option<u64> {
        None
    }
    pub fn user_id() -> Option<u32> {
        None
    }
}

pub use imp::*;
