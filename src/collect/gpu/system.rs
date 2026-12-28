//! Apple GPUs on macOS, and non-NVIDIA GPUs on Windows.
use super::{ProcGpu, Sample};
use crate::model::{Gpu, Vendor};

pub struct SystemGpus(sysinfo::Gpus);

impl SystemGpus {
    pub fn new() -> Option<Self> {
        sysinfo::Gpus::new_with_refreshed_list().ok().map(SystemGpus)
    }

    pub fn sample(&mut self, out: &mut Sample, sys: &sysinfo::System) {
        self.0.refresh(true);
        let have_nvidia = out.gpus.iter().any(|g| g.vendor == Vendor::Nvidia);
        let first = out.gpus.len();
        for g in self.0.iter() {
            let model = g.model().unwrap_or("GPU");
            let vendor = vendor(g.vendor().unwrap_or(""), model);
            // The NVIDIA driver already gave fuller figures.
            if vendor == Vendor::Nvidia && have_nvidia {
                continue;
            }
            out.gpus.push(Gpu {
                vendor,
                name: model.into(),
                percent: g.usage(),
                mem_used: g.used_memory(),
                // Apple silicon shares system memory, so a separate total would mislead.
                mem_total: g.total_memory().filter(|_| vendor != Vendor::Apple),
                ..Default::default()
            });
        }
        for (pid, p) in sys.processes() {
            let (percent, mem) = (p.gpu_usage().unwrap_or(0.0), p.gpu_memory().unwrap_or(0));
            if percent > 0.0 || mem > 0 {
                // Windows counts every GPU here, so it replaces the driver's partial figures.
                // It doesn't say which GPU, so trust the driver on that where it knows.
                let card = out.procs.get(&pid.as_u32()).map_or(first.min(out.gpus.len().saturating_sub(1)) as u8, |g| g.card);
                out.procs.insert(pid.as_u32(), ProcGpu { percent, mem, card });
            }
        }
    }
}

fn vendor(vendor: &str, model: &str) -> Vendor {
    let s = format!("{vendor} {model}").to_lowercase();
    [("nvidia", Vendor::Nvidia), ("apple", Vendor::Apple), ("intel", Vendor::Intel), ("amd", Vendor::Amd), ("advanced micro", Vendor::Amd), ("radeon", Vendor::Amd)]
        .into_iter()
        .find(|(k, _)| s.contains(k))
        .map_or(Vendor::Other, |(_, v)| v)
}
