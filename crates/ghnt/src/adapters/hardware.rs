//! Multi-GPU NVML (`dlopen`, zero CUDA SDK) + cross-platform `sysinfo` hardware probe.
//!
//! Falls back to multi-line `nvidia-smi` CSV only if `libnvidia-ml.so.1` cannot be loaded.

use crate::config::HardwareConfig;
use crate::models::{GpuTelemetry, HardwareSnapshot};
use nvml_wrapper::enum_wrappers::device::{Clock, PcieUtilCounter, TemperatureSensor};
use nvml_wrapper::Nvml;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::Mutex;
use sysinfo::{CpuRefreshKind, MemoryRefreshKind, RefreshKind, System};

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct HostInfo {
    pub cpu_model: String,
    pub ram_total_bytes: i64,
    pub os_arch: String,
    pub unified_memory: bool,
}

pub struct HardwareProber {
    enabled: bool,
    use_gpu: bool,
    use_host: bool,
    nvml: Option<Nvml>,
    sys: Mutex<System>,
    primed_cpu: Mutex<bool>,
}

impl HardwareProber {
    pub fn new(cfg: &HardwareConfig) -> Self {
        let nvml = if cfg.enabled && cfg.nvidia_smi {
            Nvml::init().ok()
        } else {
            None
        };
        let sys = System::new_with_specifics(
            RefreshKind::nothing()
                .with_cpu(CpuRefreshKind::everything())
                .with_memory(MemoryRefreshKind::everything()),
        );
        Self {
            enabled: cfg.enabled,
            use_gpu: cfg.nvidia_smi,
            use_host: cfg.host_proc,
            nvml,
            sys: Mutex::new(sys),
            primed_cpu: Mutex::new(false),
        }
    }

    pub fn host_info(&self) -> HostInfo {
        let mut cpu_model = String::new();
        let mut ram_total_bytes = 0i64;
        if let Ok(mut sys) = self.sys.lock() {
            sys.refresh_memory();
            if let Some(cpu) = sys.cpus().first() {
                let brand = cpu.brand().trim();
                if !brand.is_empty() {
                    cpu_model = brand.to_string();
                }
            }
            ram_total_bytes = sys.total_memory() as i64;
        }
        let os_arch = format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH);
        let unified_memory = cfg!(target_os = "macos") && cpu_model.contains("Apple");
        HostInfo {
            cpu_model,
            ram_total_bytes,
            os_arch,
            unified_memory,
        }
    }

    pub fn probe(&self) -> HardwareSnapshot {
        self.probe_inner(true)
    }

    /// Probe host telemetry without touching NVML or other GPU interfaces.
    pub fn probe_host(&self) -> HardwareSnapshot {
        self.probe_inner(false)
    }

    fn probe_inner(&self, include_gpu: bool) -> HardwareSnapshot {
        if !self.enabled {
            return HardwareSnapshot::default();
        }
        let mut snap = HardwareSnapshot::default();

        if include_gpu && self.use_gpu {
            let mut gpus = self.probe_gpus_nvml().unwrap_or_else(probe_gpus_nvidia_smi);
            if gpus.is_empty() {
                gpus = probe_gpus_amdgpu_sysfs(Path::new("/sys/class/drm"));
            }
            #[cfg(target_os = "macos")]
            if gpus.is_empty() {
                gpus = probe_gpus_apple_silicon();
            }
            snap.gpus = gpus;
            snap.sync_primary_gpu_fields();
            snap.backend = infer_backend_from_gpus(&snap.gpus);
            if snap.backend.as_deref() == Some("CUDA") {
                snap.driver_version = self.probe_nvidia_driver_version();
            }
        }

        if self.use_host {
            if let Ok(mut sys) = self.sys.lock() {
                sys.refresh_cpu_usage();
                sys.refresh_memory();
                let mut primed = self.primed_cpu.lock().unwrap();
                if *primed {
                    snap.cpu = Some((sys.global_cpu_usage() as f64 * 10.0).round() / 10.0);
                } else {
                    *primed = true;
                }
                let total = sys.total_memory() as i64;
                let used = sys.used_memory() as i64;
                if total > 0 {
                    snap.ram_total = Some(total);
                    snap.ram_used = Some(used);
                }
            }
        }
        snap
    }

    /// Driver version for NVIDIA GPUs, via NVML with an nvidia-smi query fallback.
    fn probe_nvidia_driver_version(&self) -> Option<String> {
        if let Some(nvml) = self.nvml.as_ref() {
            if let Ok(v) = nvml.sys_driver_version() {
                return Some(v);
            }
        }
        let output = Command::new("nvidia-smi")
            .args([
                "--query-gpu=driver_version",
                "--format=csv,noheader,nounits",
            ])
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .next()
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("N/A"))
            .map(str::to_string)
    }

    fn probe_gpus_nvml(&self) -> Option<Vec<GpuTelemetry>> {
        let nvml = self.nvml.as_ref()?;
        let count = nvml.device_count().ok()?;
        let mut out = Vec::with_capacity(count as usize);
        for idx in 0..count {
            let Ok(dev) = nvml.device_by_index(idx) else {
                continue;
            };
            let name = dev.name().unwrap_or_else(|_| format!("GPU {idx}"));
            let util = dev.utilization_rates().ok().map(|u| u.gpu as i64);
            let temp = dev
                .temperature(TemperatureSensor::Gpu)
                .ok()
                .map(|t| t as i64);
            let power = dev
                .power_usage()
                .ok()
                .map(|mw| ((mw as f64 / 1000.0) * 10.0).round() / 10.0);
            let power_limit = dev
                .enforced_power_limit()
                .or_else(|_| dev.power_management_limit())
                .ok()
                .map(|mw| (mw as f64 / 1000.0).round());
            let sm_clock = dev.clock_info(Clock::SM).ok().map(|c| c as i64);
            let (vram_used, vram_total) = match dev.memory_info() {
                Ok(mem) => (Some(mem.used as i64), Some(mem.total as i64)),
                Err(_) => (None, None),
            };
            let pcie_rx_mb = dev
                .pcie_throughput(PcieUtilCounter::Receive)
                .ok()
                .map(|kb| ((kb as f64 / 1024.0) * 10.0).round() / 10.0);
            let pcie_tx_mb = dev
                .pcie_throughput(PcieUtilCounter::Send)
                .ok()
                .map(|kb| ((kb as f64 / 1024.0) * 10.0).round() / 10.0);

            out.push(GpuTelemetry {
                index: idx,
                name,
                util,
                temp,
                power,
                power_limit,
                sm_clock,
                vram_used,
                vram_total,
                vram_parts: None,
                pcie_rx_mb,
                pcie_tx_mb,
            });
        }
        Some(out)
    }
}

/// Infer the compute backend from the probed GPU vendor names (CUDA / ROCm / Metal).
/// Returns `None` for unknown vendors rather than guessing (e.g. Intel oneAPI vs Vulkan).
pub fn infer_backend_from_gpus(gpus: &[GpuTelemetry]) -> Option<String> {
    let name = gpus.first()?.name.to_ascii_lowercase();
    if name.contains("nvidia")
        || name.contains("geforce")
        || name.contains("quadro")
        || name.contains("rtx")
        || name.contains("tesla")
    {
        Some("CUDA".to_string())
    } else if name.contains("amd") || name.contains("radeon") || name.contains("instinct") {
        Some("ROCm".to_string())
    } else if name.contains("apple") {
        Some("Metal".to_string())
    } else {
        None
    }
}

pub fn parse_nvidia_smi_lines(stdout: &str) -> Vec<GpuTelemetry> {
    let mut gpus = Vec::new();
    for (idx, line) in stdout.lines().enumerate() {
        let parts: Vec<&str> = line.split(',').map(str::trim).collect();
        if parts.len() < 8 {
            continue;
        }
        let clean = |i: usize| -> Option<&str> {
            let s = parts[i];
            if s.is_empty()
                || s.eq_ignore_ascii_case("N/A")
                || s.eq_ignore_ascii_case("[N/A]")
                || s.eq_ignore_ascii_case("[Not Supported]")
            {
                None
            } else {
                Some(s)
            }
        };
        let p_i64 = |i: usize| {
            clean(i)
                .and_then(|s| s.parse::<f64>().ok())
                .map(|f| f.round() as i64)
        };
        let p_f64 = |i: usize| clean(i).and_then(|s| s.parse::<f64>().ok());
        gpus.push(GpuTelemetry {
            index: idx as u32,
            name: parts[0].to_string(),
            util: p_i64(1),
            temp: p_i64(2),
            power: p_f64(3).map(|f| (f * 10.0).round() / 10.0),
            power_limit: p_f64(4).map(|f| f.round()),
            sm_clock: p_i64(5),
            vram_used: p_i64(6).map(|mib| mib * 1024 * 1024),
            vram_total: p_i64(7).map(|mib| mib * 1024 * 1024),
            vram_parts: None,
            pcie_rx_mb: None,
            pcie_tx_mb: None,
        });
    }
    gpus
}

fn probe_gpus_nvidia_smi() -> Vec<GpuTelemetry> {
    let Ok(output) = Command::new("nvidia-smi")
        .args([
            "--query-gpu=name,utilization.gpu,temperature.gpu,power.draw,power.limit,clocks.current.sm,memory.used,memory.total",
            "--format=csv,noheader,nounits",
        ])
        .output()
    else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    parse_nvidia_smi_lines(&String::from_utf8_lossy(&output.stdout))
}

fn read_trimmed(p: &Path) -> Option<String> {
    fs::read_to_string(p).ok().map(|s| s.trim().to_string())
}

fn read_i64(p: &Path) -> Option<i64> {
    read_trimmed(p)?.parse::<i64>().ok()
}

/// Pure-sysfs AMD ROCm / `amdgpu` GPU probe (`/sys/class/drm/card*/device/`).
pub fn probe_gpus_amdgpu_sysfs(drm_root: &Path) -> Vec<GpuTelemetry> {
    let Ok(entries) = fs::read_dir(drm_root) else {
        return Vec::new();
    };
    let mut cards: Vec<_> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name().and_then(|s| s.to_str()).is_some_and(|n| {
                n.starts_with("card") && n[4..].chars().all(|c| c.is_ascii_digit())
            })
        })
        .collect();
    cards.sort();

    let mut gpus = Vec::new();
    for card in cards {
        let dev = card.join("device");
        let vendor = read_trimmed(&dev.join("vendor")).unwrap_or_default();
        if !vendor.eq_ignore_ascii_case("0x1002") {
            continue;
        }
        let util = read_i64(&dev.join("gpu_busy_percent"));
        let vram_used = read_i64(&dev.join("mem_info_vram_used"));
        let vram_total = read_i64(&dev.join("mem_info_vram_total"));
        if util.is_none() && vram_total.is_none() {
            continue;
        }

        let mut temp: Option<i64> = None;
        let mut power: Option<f64> = None;
        let mut power_limit: Option<f64> = None;
        if let Ok(hwmons) = fs::read_dir(dev.join("hwmon")) {
            if let Some(hm) = hwmons.flatten().next() {
                let hp = hm.path();
                if let Some(mdeg) = read_i64(&hp.join("temp1_input")) {
                    temp = Some((mdeg as f64 / 1000.0).round() as i64);
                }
                if let Some(uw) = read_i64(&hp.join("power1_average"))
                    .or_else(|| read_i64(&hp.join("power1_input")))
                {
                    power = Some(((uw as f64 / 1_000_000.0) * 10.0).round() / 10.0);
                }
                if let Some(cap_uw) = read_i64(&hp.join("power1_cap")) {
                    power_limit = Some((cap_uw as f64 / 1_000_000.0).round());
                }
            }
        }

        let name = read_trimmed(&dev.join("product_name"))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("AMD GPU {}", gpus.len()));

        gpus.push(GpuTelemetry {
            index: gpus.len() as u32,
            name,
            util,
            temp,
            power,
            power_limit,
            sm_clock: None,
            vram_used,
            vram_total,
            vram_parts: None,
            pcie_rx_mb: None,
            pcie_tx_mb: None,
        });
    }
    gpus
}

#[cfg(target_os = "macos")]
fn probe_gpus_apple_silicon() -> Vec<GpuTelemetry> {
    let brand = Command::new("sysctl")
        .args(["-n", "machdep.cpu.brand_string"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    if !brand.contains("Apple") {
        return Vec::new();
    }
    let mut sys = System::new_with_specifics(
        RefreshKind::nothing().with_memory(MemoryRefreshKind::everything()),
    );
    sys.refresh_memory();
    let total = sys.total_memory() as i64;
    let used = sys.used_memory() as i64;
    vec![GpuTelemetry {
        index: 0,
        name: format!("{brand} (Unified)"),
        util: None,
        temp: None,
        power: None,
        power_limit: None,
        sm_clock: None,
        vram_used: if used > 0 { Some(used) } else { None },
        vram_total: if total > 0 { Some(total) } else { None },
        vram_parts: None,
        pcie_rx_mb: None,
        pcie_tx_mb: None,
    }]
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn parses_multi_gpu_nvidia_smi_csv() {
        let csv = "\
NVIDIA GeForce RTX 5080, 64, 59, 215.4, 360.0, 2640, 14336, 16303
NVIDIA GeForce RTX 4090, 12, 38, 42.1, 450.0, 1200, 2048, 24564
";
        let gpus = parse_nvidia_smi_lines(csv);
        assert_eq!(gpus.len(), 2);
        assert_eq!(gpus[0].index, 0);
        assert_eq!(gpus[0].vram_used, Some(14336 * 1024 * 1024));
        assert_eq!(gpus[1].index, 1);
        assert_eq!(gpus[1].name, "NVIDIA GeForce RTX 4090");
    }

    #[test]
    fn probes_amdgpu_sysfs_cards() {
        let dir = tempdir().unwrap();
        let dev = dir.path().join("card0").join("device");
        let hm = dev.join("hwmon").join("hwmon1");
        fs::create_dir_all(&hm).unwrap();
        fs::write(dev.join("vendor"), "0x1002\n").unwrap();
        fs::write(dev.join("product_name"), "AMD Radeon RX 7900 XTX\n").unwrap();
        fs::write(dev.join("gpu_busy_percent"), "73\n").unwrap();
        fs::write(dev.join("mem_info_vram_used"), "17179869184\n").unwrap();
        fs::write(dev.join("mem_info_vram_total"), "25769803776\n").unwrap();
        fs::write(hm.join("temp1_input"), "64000\n").unwrap();
        fs::write(hm.join("power1_average"), "245600000\n").unwrap();
        fs::write(hm.join("power1_cap"), "355000000\n").unwrap();

        let gpus = probe_gpus_amdgpu_sysfs(dir.path());
        assert_eq!(gpus.len(), 1);
        assert_eq!(gpus[0].name, "AMD Radeon RX 7900 XTX");
        assert_eq!(gpus[0].util, Some(73));
        assert_eq!(gpus[0].temp, Some(64));
        assert_eq!(gpus[0].power, Some(245.6));
        assert_eq!(gpus[0].power_limit, Some(355.0));
        assert_eq!(gpus[0].vram_total, Some(25_769_803_776));
    }

    #[test]
    fn infers_backend_from_gpu_names() {
        let nvidia = vec![GpuTelemetry {
            index: 0,
            name: "NVIDIA GeForce RTX 4090".to_string(),
            util: None,
            temp: None,
            power: None,
            power_limit: None,
            sm_clock: None,
            vram_used: None,
            vram_total: None,
            vram_parts: None,
            pcie_rx_mb: None,
            pcie_tx_mb: None,
        }];
        assert_eq!(infer_backend_from_gpus(&nvidia).as_deref(), Some("CUDA"));

        let amd = vec![GpuTelemetry {
            index: 0,
            name: "AMD Radeon RX 7900 XTX".to_string(),
            util: None,
            temp: None,
            power: None,
            power_limit: None,
            sm_clock: None,
            vram_used: None,
            vram_total: None,
            vram_parts: None,
            pcie_rx_mb: None,
            pcie_tx_mb: None,
        }];
        assert_eq!(infer_backend_from_gpus(&amd).as_deref(), Some("ROCm"));

        let apple = vec![GpuTelemetry {
            index: 0,
            name: "Apple M2 Max".to_string(),
            util: None,
            temp: None,
            power: None,
            power_limit: None,
            sm_clock: None,
            vram_used: None,
            vram_total: None,
            vram_parts: None,
            pcie_rx_mb: None,
            pcie_tx_mb: None,
        }];
        assert_eq!(infer_backend_from_gpus(&apple).as_deref(), Some("Metal"));

        let unknown = vec![GpuTelemetry {
            index: 0,
            name: "Intel Arc A770".to_string(),
            util: None,
            temp: None,
            power: None,
            power_limit: None,
            sm_clock: None,
            vram_used: None,
            vram_total: None,
            vram_parts: None,
            pcie_rx_mb: None,
            pcie_tx_mb: None,
        }];
        assert_eq!(infer_backend_from_gpus(&unknown), None);

        assert_eq!(infer_backend_from_gpus(&[]), None);
    }
}
