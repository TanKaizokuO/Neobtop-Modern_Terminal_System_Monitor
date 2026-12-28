//! GPUs from every maker, behind one `sample` call.
#[cfg(target_os = "linux")]
pub mod drm;
#[cfg(any(target_os = "linux", windows))]
mod nvidia;
#[cfg(not(target_os = "linux"))]
mod system;

use crate::model::Gpu;
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ProcGpu {
    /// Share of one GPU, 0-100.
    pub percent: f32,
    pub mem: u64,
    /// Position of the GPU it uses most.
    pub card: u8,
}

#[derive(Default)]
pub struct Sample {
    pub gpus: Vec<Gpu>,
    pub procs: HashMap<u32, ProcGpu>,
    /// The largest share each process has on any one GPU.
    #[cfg(any(target_os = "linux", windows))]
    most: HashMap<u32, (u64, f32)>,
}

impl Sample {
    #[cfg(any(target_os = "linux", windows))]
    fn add(&mut self, pid: u32, g: ProcGpu) {
        let e = self.procs.entry(pid).or_default();
        if (g.mem, g.percent) > (self.most.get(&pid).copied().unwrap_or_default()) {
            e.card = g.card;
            self.most.insert(pid, (g.mem, g.percent));
        }
        e.percent += g.percent;
        e.mem += g.mem;
    }
}

pub struct Gpus {
    #[cfg(any(target_os = "linux", windows))]
    nvidia: Option<nvidia::Nvidia>,
    #[cfg(target_os = "linux")]
    drm: drm::Drm,
    #[cfg(not(target_os = "linux"))]
    system: Option<system::SystemGpus>,
}

impl Gpus {
    pub fn new() -> Self {
        Gpus {
            #[cfg(any(target_os = "linux", windows))]
            nvidia: nvidia::Nvidia::new(),
            #[cfg(target_os = "linux")]
            drm: drm::Drm::new("/".as_ref()),
            #[cfg(not(target_os = "linux"))]
            system: system::SystemGpus::new(),
        }
    }

    #[allow(unused_variables)]
    pub fn sample(&mut self, live: &HashSet<u32>, sys: &sysinfo::System, secs: f64) -> Sample {
        let mut s = Sample::default();
        #[cfg(any(target_os = "linux", windows))]
        if let Some(n) = &mut self.nvidia {
            n.sample(&mut s);
        }
        #[cfg(target_os = "linux")]
        self.drm.sample(&mut s, live, secs);
        #[cfg(not(target_os = "linux"))]
        if let Some(g) = &mut self.system {
            g.sample(&mut s, sys);
        }
        s
    }
}

impl Default for Gpus {
    fn default() -> Self {
        Self::new()
    }
}
