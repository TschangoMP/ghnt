//! Canonical data models shared across GHNT storage, adapters, proxy, and HTTP API.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Normalized metadata for a single LLM generation request.
/// Privacy invariant: prompt text and model outputs are never stored here.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RequestRecord {
    pub ts: i64,
    pub source: String,
    pub model: String,
    pub client: String,
    pub engine: String,
    pub via: String,
    pub status: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cached_tokens: i64,
    pub reasoning_tokens: i64,
    pub duration_ms: Option<i64>,
    pub ttft_ms: Option<i64>,
    pub ttfa_ms: Option<i64>,
    pub decode_x10: Option<i64>,
    pub finish: String,
    pub trace_id: String,
    pub session_key: String,
    #[serde(skip_serializing_if = "String::is_empty", default)]
    pub raw_ts: String,
}

impl RequestRecord {
    pub fn dedup_blob(&self) -> String {
        let raw_ts = if self.raw_ts.is_empty() {
            self.ts.to_string()
        } else {
            self.raw_ts.clone()
        };
        format!(
            "{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}",
            self.source,
            raw_ts,
            self.trace_id,
            self.model,
            self.client,
            self.status,
            self.input_tokens,
            self.output_tokens,
            self.cached_tokens,
            self.duration_ms.map(|v| v.to_string()).unwrap_or_default(),
            self.ttft_ms.map(|v| v.to_string()).unwrap_or_default(),
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct VramParts {
    pub experts: i64,
    pub kv: i64,
    pub other: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct GpuTelemetry {
    pub index: u32,
    pub name: String,
    pub util: Option<i64>,
    pub temp: Option<i64>,
    pub power: Option<f64>,
    pub power_limit: Option<f64>,
    pub sm_clock: Option<i64>,
    pub vram_used: Option<i64>,
    pub vram_total: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vram_parts: Option<VramParts>,
    pub pcie_rx_mb: Option<f64>,
    pub pcie_tx_mb: Option<f64>,
}

/// Multi-GPU + host hardware telemetry.
/// Preserves legacy flat primary-GPU fields for v0.1 frontend compatibility while
/// exposing every detected GPU in `gpus`.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct HardwareSnapshot {
    pub gpu_name: String,
    pub gpu_util: Option<i64>,
    pub gpu_temp: Option<i64>,
    pub gpu_power: Option<f64>,
    pub gpu_power_limit: Option<f64>,
    pub sm_clock: Option<i64>,
    pub vram_used: Option<i64>,
    pub vram_total: Option<i64>,
    pub vram_parts: Option<VramParts>,
    pub pcie_rx_mb: Option<f64>,
    pub pcie_tx_mb: Option<f64>,
    pub cpu: Option<f64>,
    pub ram_used: Option<i64>,
    pub ram_total: Option<i64>,
    /// Compute backend inferred from the probe source (CUDA / ROCm / Metal).
    pub backend: Option<String>,
    /// Graphics driver version reported by NVML / nvidia-smi.
    pub driver_version: Option<String>,
    #[serde(default)]
    pub gpus: Vec<GpuTelemetry>,
}

impl HardwareSnapshot {
    pub fn has_any(&self) -> bool {
        self.gpu_util.is_some()
            || self.gpu_temp.is_some()
            || self.gpu_power.is_some()
            || self.vram_used.is_some()
            || self.cpu.is_some()
            || self.ram_used.is_some()
            || self.backend.is_some()
            || self.driver_version.is_some()
            || !self.gpus.is_empty()
    }

    /// Populate legacy flat fields from `gpus[0]` when present.
    pub fn sync_primary_gpu_fields(&mut self) {
        if let Some(g0) = self.gpus.first() {
            if self.gpu_name.is_empty() {
                self.gpu_name = g0.name.clone();
            }
            self.gpu_util = self.gpu_util.or(g0.util);
            self.gpu_temp = self.gpu_temp.or(g0.temp);
            self.gpu_power = self.gpu_power.or(g0.power);
            self.gpu_power_limit = self.gpu_power_limit.or(g0.power_limit);
            self.sm_clock = self.sm_clock.or(g0.sm_clock);
            self.vram_used = self.vram_used.or(g0.vram_used);
            self.vram_total = self.vram_total.or(g0.vram_total);
            if self.vram_parts.is_none() {
                self.vram_parts = g0.vram_parts.clone();
            }
            self.pcie_rx_mb = self.pcie_rx_mb.or(g0.pcie_rx_mb);
            self.pcie_tx_mb = self.pcie_tx_mb.or(g0.pcie_tx_mb);
        }
    }

    /// Merge missing fields from a decoupled fallback probe (preserving engine-native fields like Basalt `vram_parts`).
    pub fn merge_fallback(&mut self, fb: &HardwareSnapshot) {
        if self.gpu_name.is_empty() {
            self.gpu_name = fb.gpu_name.clone();
        }
        self.gpu_util = self.gpu_util.or(fb.gpu_util);
        self.gpu_temp = self.gpu_temp.or(fb.gpu_temp);
        self.gpu_power = self.gpu_power.or(fb.gpu_power);
        self.gpu_power_limit = self.gpu_power_limit.or(fb.gpu_power_limit);
        self.sm_clock = self.sm_clock.or(fb.sm_clock);
        self.vram_used = self.vram_used.or(fb.vram_used);
        self.vram_total = self.vram_total.or(fb.vram_total);
        if self.vram_parts.is_none() {
            self.vram_parts = fb.vram_parts.clone();
        }
        self.pcie_rx_mb = self.pcie_rx_mb.or(fb.pcie_rx_mb);
        self.pcie_tx_mb = self.pcie_tx_mb.or(fb.pcie_tx_mb);
        self.cpu = self.cpu.or(fb.cpu);
        self.ram_used = self.ram_used.or(fb.ram_used);
        self.ram_total = self.ram_total.or(fb.ram_total);
        if self.backend.is_none() {
            self.backend = fb.backend.clone();
        }
        if self.driver_version.is_none() {
            self.driver_version = fb.driver_version.clone();
        }
        if self.gpus.is_empty() && !fb.gpus.is_empty() {
            self.gpus = fb.gpus.clone();
        } else if !fb.gpus.is_empty() {
            // Merge missing fields per GPU index while preserving engine-native vram_parts,
            // and append any additional GPUs detected by NVML/sysfs.
            for fg in &fb.gpus {
                if let Some(existing) = self.gpus.iter_mut().find(|g| g.index == fg.index) {
                    if existing.name.is_empty() {
                        existing.name = fg.name.clone();
                    }
                    existing.util = existing.util.or(fg.util);
                    existing.temp = existing.temp.or(fg.temp);
                    existing.power = existing.power.or(fg.power);
                    existing.power_limit = existing.power_limit.or(fg.power_limit);
                    existing.sm_clock = existing.sm_clock.or(fg.sm_clock);
                    existing.vram_used = existing.vram_used.or(fg.vram_used);
                    existing.vram_total = existing.vram_total.or(fg.vram_total);
                    if existing.vram_parts.is_none() {
                        existing.vram_parts = fg.vram_parts.clone();
                    }
                    existing.pcie_rx_mb = existing.pcie_rx_mb.or(fg.pcie_rx_mb);
                    existing.pcie_tx_mb = existing.pcie_tx_mb.or(fg.pcie_tx_mb);
                } else {
                    self.gpus.push(fg.clone());
                }
            }
            self.gpus.sort_by_key(|g| g.index);
        }
    }

    /// Copy engine-native per-GPU `vram_parts` (e.g. Basalt experts/KV/other) onto matching GPU indices
    /// in a host-level snapshot so switching focused models never drops VRAM breakdown details.
    pub fn merge_engine_vram_parts(&mut self, engine_hw: &HardwareSnapshot) {
        if self.vram_parts.is_none() && engine_hw.vram_parts.is_some() {
            self.vram_parts = engine_hw.vram_parts.clone();
        }
        for eg in &engine_hw.gpus {
            let Some(ref parts) = eg.vram_parts else {
                continue;
            };
            if let Some(target) = self.gpus.iter_mut().find(|g| g.index == eg.index) {
                if target.vram_parts.is_none() {
                    target.vram_parts = Some(parts.clone());
                }
            } else {
                self.gpus.push(eg.clone());
            }
        }
        self.gpus.sort_by_key(|g| g.index);
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct LivePhase {
    pub state: String,
    pub phase: Option<String>,
    pub prompt_tokens: Option<i64>,
    pub generated: Option<i64>,
    pub elapsed_s: Option<f64>,
    pub tok_s: f64,
    pub prefill_tok_s_mean: Option<f64>,
    pub kv_used: i64,
    pub kv_capacity: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ModelTotals {
    pub requests: i64,
    pub prompt: i64,
    pub reused: i64,
    pub written: i64,
    pub prompt_ms: f64,
    pub decode_ms: f64,
    pub mean_decode_tps: Option<f64>,
    pub mean_prefill_tps: Option<f64>,
    pub cache_hit_pct: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActiveModel {
    pub model: String,
    pub router: String,
    pub state: String,
    pub engine: String,
    pub version: String,
    pub commit: String,
    pub quant: String,
    pub kv: String,
    pub context: Option<i64>,
    pub started: Option<i64>,
    pub expert_slots: Option<i64>,
    pub expert_total: Option<i64>,
    pub ram_experts_mib: Option<i64>,
    pub params_total: Option<i64>,
    pub params_active: Option<i64>,
    pub model_size_bytes: Option<i64>,
    pub active_slots: i64,
    pub total_slots: i64,
    pub queue_depth: i64,
    pub live_tok_s: f64,
    pub live_write_tps: f64,
    pub delta_written: i64,
    pub delta_prompt: i64,
    pub live: Option<LivePhase>,
    pub best: Option<serde_json::Value>,
    pub last_req: Option<serde_json::Value>,
    pub last_prefill: Option<serde_json::Value>,
    pub hardware: Option<HardwareSnapshot>,
    pub parked_convs: Option<i64>,
    pub parked_bytes: Option<i64>,
    pub restored_convs: Option<i64>,
    pub totals: ModelTotals,
}

impl ActiveModel {
    pub fn new(
        model: impl Into<String>,
        router: impl Into<String>,
        engine: impl Into<String>,
    ) -> Self {
        Self {
            model: model.into(),
            router: router.into(),
            state: "loaded".to_string(),
            engine: engine.into(),
            version: String::new(),
            commit: String::new(),
            quant: String::new(),
            kv: String::new(),
            context: None,
            started: None,
            expert_slots: None,
            expert_total: None,
            ram_experts_mib: None,
            params_total: None,
            params_active: None,
            model_size_bytes: None,
            active_slots: 0,
            total_slots: 0,
            queue_depth: 0,
            live_tok_s: 0.0,
            live_write_tps: 0.0,
            delta_written: 0,
            delta_prompt: 0,
            live: None,
            best: None,
            last_req: None,
            last_prefill: None,
            hardware: None,
            parked_convs: None,
            parked_bytes: None,
            restored_convs: None,
            totals: ModelTotals::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdapterStatus {
    pub kind: String,
    pub up: bool,
    pub models: usize,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LiveRuntime {
    pub ts: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub demo: Option<bool>,
    pub strata_up: bool,
    pub llama_up: bool,
    pub adapters: BTreeMap<String, AdapterStatus>,
    pub hardware: Option<HardwareSnapshot>,
    pub active_models: Vec<ActiveModel>,
}

impl LiveRuntime {
    pub fn empty(ts: i64) -> Self {
        Self {
            ts,
            demo: None,
            strata_up: false,
            llama_up: false,
            adapters: BTreeMap::new(),
            hardware: None,
            active_models: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct RecentWindowStats {
    pub window_s: i64,
    pub reqs_60s: i64,
    pub tokens_60s: i64,
    pub reqs_5m: i64,
    pub prompt_5m: i64,
    pub output_5m: i64,
    pub tokens_5m: i64,
    pub tok_per_min_5m: f64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merges_multi_gpu_fallback_and_preserves_per_gpu_vram_parts() {
        let mut host = HardwareSnapshot {
            gpus: vec![
                GpuTelemetry {
                    index: 0,
                    name: "RTX 5080".into(),
                    util: Some(60),
                    temp: Some(58),
                    power: Some(210.0),
                    power_limit: Some(360.0),
                    vram_used: Some(14_000),
                    vram_total: Some(16_000),
                    ..Default::default()
                },
                GpuTelemetry {
                    index: 1,
                    name: "RTX 4090".into(),
                    util: Some(85),
                    temp: Some(66),
                    power: Some(310.0),
                    power_limit: Some(450.0),
                    vram_used: Some(20_000),
                    vram_total: Some(24_000),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        host.sync_primary_gpu_fields();

        let mut engine_hw = HardwareSnapshot {
            gpus: vec![GpuTelemetry {
                index: 0,
                vram_parts: Some(VramParts {
                    experts: 7_000,
                    kv: 2_000,
                    other: 5_000,
                }),
                ..Default::default()
            }],
            ..Default::default()
        };
        engine_hw.sync_primary_gpu_fields();

        host.merge_engine_vram_parts(&engine_hw);
        assert_eq!(host.gpus.len(), 2);
        assert_eq!(
            host.gpus[0].vram_parts.as_ref().map(|p| p.experts),
            Some(7_000)
        );
        assert!(host.gpus[1].vram_parts.is_none());

        engine_hw.merge_fallback(&host);
        assert_eq!(engine_hw.gpus.len(), 2);
        assert_eq!(engine_hw.gpus[0].name, "RTX 5080");
        assert_eq!(
            engine_hw.gpus[0].vram_parts.as_ref().map(|p| p.kv),
            Some(2_000)
        );
        assert_eq!(engine_hw.gpus[1].name, "RTX 4090");
    }
}
