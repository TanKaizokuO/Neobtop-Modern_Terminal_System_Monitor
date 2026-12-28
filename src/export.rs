//! Output for other programs: JSON and Prometheus.
use crate::model::Snapshot;
use anyhow::{Context, Result};
use std::fmt::Write;
use std::sync::{Arc, Mutex};

/// Raised when a field is renamed or removed. New fields don't change it.
pub const JSON_VERSION: u32 = 1;

pub fn json(s: &Snapshot, raw_commands: bool) -> Result<String> {
    let mut s = s.clone();
    if !raw_commands {
        for p in &mut s.procs {
            p.cmd = crate::mask::mask(&p.cmd).as_ref().into();
        }
    }
    let mut v = serde_json::to_value(&s)?;
    v["format"] = JSON_VERSION.into();
    Ok(v.to_string())
}

fn esc(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n")
}

pub fn prometheus(s: &Snapshot) -> String {
    let mut o = String::new();
    let mut metric = |name: &str, help: &str, rows: Vec<(String, f64)>| {
        if rows.is_empty() {
            return;
        }
        writeln!(o, "# HELP neobtop_{name} {help}\n# TYPE neobtop_{name} gauge").ok();
        for (labels, v) in rows {
            writeln!(o, "neobtop_{name}{labels} {v}").ok();
        }
    };
    let one = |v: f64| vec![(String::new(), v)];
    metric("cpu_percent", "Whole-machine CPU use", one(s.cpu.percent as f64));
    metric("cpu_temperature_celsius", "CPU temperature", s.cpu.temp_c.map(|t| (String::new(), t as f64)).into_iter().collect());
    metric("load1", "One-minute load average", one(s.cpu.load[0] as f64));
    metric("memory_used_bytes", "Memory in use", one(s.mem.used as f64));
    metric("memory_total_bytes", "Memory installed", one(s.mem.total as f64));
    metric("swap_used_bytes", "Swap in use", one(s.mem.swap_used as f64));

    let gpus = |f: &dyn Fn(&crate::model::Gpu) -> Option<f64>| {
        s.gpus.iter().enumerate().filter_map(|(i, g)| Some((format!("{{gpu=\"{i}\",name=\"{}\"}}", esc(&g.name)), f(g)?))).collect::<Vec<_>>()
    };
    metric("gpu_percent", "GPU use", gpus(&|g| g.percent.map(f64::from)));
    metric("gpu_memory_used_bytes", "GPU memory in use", gpus(&|g| g.mem_used.map(|v| v as f64)));
    metric("gpu_memory_total_bytes", "GPU memory installed", gpus(&|g| g.mem_total.map(|v| v as f64)));
    metric("gpu_temperature_celsius", "GPU temperature", gpus(&|g| g.temp_c.map(f64::from)));
    metric("gpu_power_watts", "GPU power draw", gpus(&|g| g.power_w.map(f64::from)));

    let disks = |f: &dyn Fn(&crate::model::Disk) -> u64| s.disks.iter().map(|d| (format!("{{mount=\"{}\"}}", esc(&d.mount)), f(d) as f64)).collect::<Vec<_>>();
    metric("disk_used_bytes", "Disk space in use", disks(&|d| d.used));
    metric("disk_total_bytes", "Disk size", disks(&|d| d.total));
    metric("disk_read_bytes_per_second", "Disk reads", disks(&|d| d.read_bps));
    metric("disk_write_bytes_per_second", "Disk writes", disks(&|d| d.write_bps));
    let nets = |f: &dyn Fn(&crate::model::Net) -> u64| s.nets.iter().map(|n| (format!("{{interface=\"{}\"}}", esc(&n.name)), f(n) as f64)).collect::<Vec<_>>();
    metric("network_receive_bytes_per_second", "Network download", nets(&|n| n.rx_bps));
    metric("network_transmit_bytes_per_second", "Network upload", nets(&|n| n.tx_bps));

    let boxes = |f: &dyn Fn(&crate::model::Container) -> f64| {
        s.containers.iter().filter(|c| c.running).map(|c| (format!("{{container=\"{}\",image=\"{}\"}}", esc(&c.name), esc(&c.image)), f(c))).collect::<Vec<_>>()
    };
    metric("container_cpu_percent", "Container CPU use, share of the machine", boxes(&|c| c.cpu as f64));
    metric("container_memory_bytes", "Container memory", boxes(&|c| c.mem as f64));
    metric("container_gpu_memory_bytes", "Container GPU memory", boxes(&|c| c.vram as f64));

    // The largest apps only: a label for every process would swamp Prometheus.
    let mut apps = crate::group::by_app(&s.procs);
    apps.sort_by_key(|g| std::cmp::Reverse(g.mem));
    apps.truncate(20);
    let app = |f: &dyn Fn(&crate::group::Group) -> f64| apps.iter().map(|g| (format!("{{app=\"{}\"}}", esc(&g.app)), f(g))).collect::<Vec<_>>();
    metric("app_cpu_percent", "CPU use of the 20 largest apps, share of the machine", app(&|g| g.cpu as f64));
    metric("app_memory_bytes", "Memory of the 20 largest apps", app(&|g| g.mem as f64));
    metric("app_gpu_memory_bytes", "GPU memory of the 20 largest apps", app(&|g| g.vram as f64));
    o
}

/// Serves `/metrics`, always from the newest snapshot.
pub fn serve(listen: &str, latest: Arc<Mutex<Option<Arc<Snapshot>>>>) -> Result<std::net::SocketAddr> {
    let server = tiny_http::Server::http(listen).map_err(|e| anyhow::anyhow!("{e}")).with_context(|| format!("could not listen on {listen}"))?;
    let addr = server.server_addr().to_ip().context("not a network address")?;
    std::thread::Builder::new().name("prometheus".into()).spawn(move || {
        for r in server.incoming_requests() {
            let path = r.url().split('?').next().unwrap_or("");
            let (code, body) = match (r.method(), path) {
                (tiny_http::Method::Get, "/metrics") => {
                    let s = latest.lock().unwrap_or_else(|e| e.into_inner()).clone();
                    s.map_or((503, "no reading yet\n".into()), |s| (200, prometheus(&s)))
                }
                (tiny_http::Method::Get, "/") => (200, "neobtop: see /metrics\n".into()),
                _ => (404, "not found\n".into()),
            };
            let kind = tiny_http::Header::from_bytes("Content-Type", "text/plain; version=0.0.4; charset=utf-8").expect("valid header");
            r.respond(tiny_http::Response::from_string(body).with_status_code(code).with_header(kind)).ok();
        }
    })?;
    Ok(addr)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::*;

    fn sample() -> Snapshot {
        Snapshot {
            gpus: vec![Gpu { name: "RTX \"A\"".into(), percent: Some(5.0), mem_used: Some(10), ..Default::default() }],
            procs: vec![Proc { app: "a".into(), cmd: "a --token abc123".into(), mem: 5, ..Default::default() }],
            ..Default::default()
        }
    }

    #[test]
    fn json_masks_by_default() {
        assert!(!json(&sample(), false).unwrap().contains("abc123"));
        assert!(json(&sample(), true).unwrap().contains("abc123"));
        assert!(json(&sample(), false).unwrap().contains("\"format\":1"));
    }

    #[test]
    fn serves_metrics() {
        let latest = Arc::new(Mutex::new(Some(Arc::new(sample()))));
        let addr = serve("127.0.0.1:0", latest).unwrap();
        let body = ureq::get(format!("http://{addr}/metrics")).call().unwrap().body_mut().read_to_string().unwrap();
        assert!(body.contains("neobtop_gpu_percent{gpu=\"0\",name=\"RTX \\\"A\\\"\"} 5\n"), "{body}");
        // Values a GPU doesn't report are left out, not sent as zero.
        assert!(!body.contains("gpu_temperature"));
        assert!(!body.contains("abc123"));
        assert!(ureq::get(format!("http://{addr}/nope")).call().is_err());
    }
}
