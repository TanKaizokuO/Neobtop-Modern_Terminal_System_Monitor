//! NVIDIA, through the driver's own library. It is loaded at run time, so the
//! same build works on machines without an NVIDIA card.
use super::{ProcGpu, Sample};
use crate::model::{Gpu, Vendor};
use nvml_wrapper::bitmasks::device::ThrottleReasons;
use nvml_wrapper::enum_wrappers::device::{Clock, PcieUtilCounter, TemperatureSensor};
use nvml_wrapper::enums::device::UsedGpuMemory;
use nvml_wrapper::{Device, Nvml};
use std::collections::HashMap;

pub struct Nvidia {
    nvml: Nvml,
    /// Per GPU: newest process sample seen, and the last PCIe reading.
    seen: Vec<u64>,
    pcie: Vec<(Option<u64>, Option<u64>)>,
    tick: usize,
}

impl Nvidia {
    pub fn new() -> Option<Self> {
        let nvml = Nvml::init().ok()?;
        let n = nvml.device_count().ok().filter(|n| *n > 0)? as usize;
        Some(Nvidia { nvml, seen: vec![0; n], pcie: vec![(None, None); n], tick: 0 })
    }

    pub fn sample(&mut self, out: &mut Sample) {
        let n = self.seen.len();
        self.tick += 1;
        for i in 0..n {
            let Ok(d) = self.nvml.device_by_index(i as u32) else { continue };
            // Each PCIe reading makes the driver wait about 20 ms, so take one GPU per round.
            if self.tick % n == i % n {
                let kb = |c| d.pcie_throughput(c).ok().map(|k| k as u64 * 1024);
                self.pcie[i] = (kb(PcieUtilCounter::Receive), kb(PcieUtilCounter::Send));
            }
            let card = out.gpus.len() as u8;
            out.gpus.push(gpu(&d, self.pcie[i]));

            let mut procs: HashMap<u32, ProcGpu> = HashMap::new();
            let listed = d.running_compute_processes().into_iter().chain(d.running_graphics_processes()).flatten();
            for p in listed {
                let mem = if let UsedGpuMemory::Used(b) = p.used_gpu_memory { b } else { 0 };
                // A process can be listed as both compute and graphics with the same memory.
                let e = procs.entry(p.pid).or_default();
                e.mem = e.mem.max(mem);
            }
            if let Ok(samples) = d.process_utilization_stats(self.seen[i]) {
                let mut sums: HashMap<u32, (u32, u32)> = HashMap::new();
                for s in samples {
                    self.seen[i] = self.seen[i].max(s.timestamp);
                    let e = sums.entry(s.pid).or_default();
                    *e = (e.0 + s.sm_util.min(100), e.1 + 1);
                }
                for (pid, (sum, count)) in sums {
                    procs.entry(pid).or_default().percent = sum as f32 / count as f32;
                }
            }
            for (pid, g) in procs {
                out.add(pid, ProcGpu { card, ..g });
            }
        }
    }
}

fn gpu(d: &Device, pcie: (Option<u64>, Option<u64>)) -> Gpu {
    let mem = d.memory_info().ok();
    let watts = |mw: u32| mw as f32 / 1000.0;
    Gpu {
        vendor: Vendor::Nvidia,
        name: d.name().unwrap_or_else(|_| "NVIDIA GPU".into()).trim_start_matches("NVIDIA ").into(),
        percent: d.utilization_rates().ok().map(|u| u.gpu as f32),
        mem_used: mem.as_ref().map(|m| m.used),
        mem_total: mem.as_ref().map(|m| m.total),
        temp_c: d.temperature(TemperatureSensor::Gpu).ok().map(|t| t as f32),
        power_w: d.power_usage().ok().map(watts),
        power_limit_w: d.enforced_power_limit().ok().map(watts),
        clock_mhz: d.clock_info(Clock::Graphics).ok(),
        clock_max_mhz: d.max_clock_info(Clock::Graphics).ok(),
        mem_clock_mhz: d.clock_info(Clock::Memory).ok(),
        fan_percent: d.fan_speed(0).ok().map(|f| f as f32),
        encode_percent: d.encoder_utilization().ok().map(|u| u.utilization as f32),
        decode_percent: d.decoder_utilization().ok().map(|u| u.utilization as f32),
        pcie_rx_bps: pcie.0,
        pcie_tx_bps: pcie.1,
        throttle: d.current_throttle_reasons().ok().and_then(throttle),
        own_processes_only: false,
    }
}

fn throttle(r: ThrottleReasons) -> Option<String> {
    [
        (ThrottleReasons::HW_THERMAL_SLOWDOWN, "too hot (hardware limit)"),
        (ThrottleReasons::SW_THERMAL_SLOWDOWN, "too hot"),
        (ThrottleReasons::HW_POWER_BRAKE_SLOWDOWN, "power supply limit"),
        (ThrottleReasons::HW_SLOWDOWN, "hardware limit"),
        (ThrottleReasons::SW_POWER_CAP, "at its power limit"),
    ]
    .into_iter()
    .find(|(f, _)| r.contains(*f))
    .map(|(_, s)| s.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explains_the_most_serious_limit() {
        assert_eq!(throttle(ThrottleReasons::GPU_IDLE), None);
        assert_eq!(throttle(ThrottleReasons::SW_POWER_CAP | ThrottleReasons::HW_THERMAL_SLOWDOWN).unwrap(), "too hot (hardware limit)");
    }
}
