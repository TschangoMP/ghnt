//! Standardized local-LLM benchmarking data models, built-in suites, and hardware fingerprinting.

pub mod client;
pub mod export;
pub mod harness;
pub mod import;
pub mod prompts;
pub mod runner;

use crate::adapters::hardware::HostInfo;
use crate::models::HardwareSnapshot;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

pub const BENCH_SCHEMA_VERSION: &str = "ghnt_bench_v1";
pub const SUITE_QUICK_ID: &str = "quick";
pub const SUITE_STANDARD_ID: &str = "standard";
pub const SUITE_CONTEXT_SWEEP_ID: &str = "context-sweep";
pub const SUITE_AGENT_CACHE_ID: &str = "agent-cache";
pub const SUITE_HARNESS_SESSION_ID: &str = "harness-session";
pub const SUITE_HARNESS_CLI_ID: &str = "harness-cli";
pub const SUITE_LLAMA_BENCH_ID: &str = "llama-bench";
pub const SUITE_CONCURRENCY_ID: &str = "concurrency";
pub const MAX_REPS: u32 = 10;
pub const MAX_DEPTH: usize = 262_144;
pub const MAX_IMPORT_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug, Clone, Copy)]
pub struct BenchPointSpec {
    pub label: &'static str,
    pub target_depth: usize,
    pub gen_tokens: usize,
    pub cold_vs_warm: &'static str,
    pub reps: u32,
    /// Number of concurrent streams to run for this point (default 1).
    pub concurrency: u32,
}

#[derive(Debug, Clone, Copy)]
pub struct BenchSuiteDef {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub version: i64,
    pub est_duration_s: u32,
    pub locked_harness: &'static str,
    pub warmup_prompt_tokens: usize,
    pub warmup_gen_tokens: usize,
    pub points: &'static [BenchPointSpec],
}

const QUICK_POINTS: &[BenchPointSpec] = &[
    BenchPointSpec {
        label: "pp512",
        target_depth: 512,
        gen_tokens: 128,
        cold_vs_warm: "cold",
        reps: 2,
        concurrency: 1,
    },
    BenchPointSpec {
        label: "pp2048",
        target_depth: 2048,
        gen_tokens: 128,
        cold_vs_warm: "cold",
        reps: 2,
        concurrency: 1,
    },
];

const STANDARD_POINTS: &[BenchPointSpec] = &[
    BenchPointSpec {
        label: "pp512",
        target_depth: 512,
        gen_tokens: 256,
        cold_vs_warm: "cold",
        reps: 3,
        concurrency: 1,
    },
    BenchPointSpec {
        label: "pp2048",
        target_depth: 2048,
        gen_tokens: 256,
        cold_vs_warm: "cold",
        reps: 3,
        concurrency: 1,
    },
    BenchPointSpec {
        label: "pp8192",
        target_depth: 8192,
        gen_tokens: 256,
        cold_vs_warm: "cold",
        reps: 3,
        concurrency: 1,
    },
    BenchPointSpec {
        label: "pp8192 (warm)",
        target_depth: 8192,
        gen_tokens: 256,
        cold_vs_warm: "warm",
        reps: 1,
        concurrency: 1,
    },
];

const CONTEXT_SWEEP_POINTS: &[BenchPointSpec] = &[
    BenchPointSpec {
        label: "pp512",
        target_depth: 512,
        gen_tokens: 128,
        cold_vs_warm: "cold",
        reps: 2,
        concurrency: 1,
    },
    BenchPointSpec {
        label: "pp4096",
        target_depth: 4096,
        gen_tokens: 128,
        cold_vs_warm: "cold",
        reps: 2,
        concurrency: 1,
    },
    BenchPointSpec {
        label: "pp8192",
        target_depth: 8192,
        gen_tokens: 128,
        cold_vs_warm: "cold",
        reps: 2,
        concurrency: 1,
    },
    BenchPointSpec {
        label: "pp16384",
        target_depth: 16384,
        gen_tokens: 128,
        cold_vs_warm: "cold",
        reps: 1,
        concurrency: 1,
    },
    BenchPointSpec {
        label: "pp32768",
        target_depth: 32768,
        gen_tokens: 128,
        cold_vs_warm: "cold",
        reps: 1,
        concurrency: 1,
    },
    BenchPointSpec {
        label: "pp65536",
        target_depth: 65536,
        gen_tokens: 128,
        cold_vs_warm: "cold",
        reps: 1,
        concurrency: 1,
    },
    BenchPointSpec {
        label: "pp131072",
        target_depth: 131072,
        gen_tokens: 128,
        cold_vs_warm: "cold",
        reps: 1,
        concurrency: 1,
    },
];

const AGENT_CACHE_POINTS: &[BenchPointSpec] = &[
    BenchPointSpec {
        label: "cold (turn 1)",
        target_depth: 12288,
        gen_tokens: 192,
        cold_vs_warm: "cold",
        reps: 1,
        concurrency: 1,
    },
    BenchPointSpec {
        label: "warm (turn 2)",
        target_depth: 12288,
        gen_tokens: 192,
        cold_vs_warm: "warm",
        reps: 1,
        concurrency: 1,
    },
    BenchPointSpec {
        label: "parked (turn 3)",
        target_depth: 12288,
        gen_tokens: 192,
        cold_vs_warm: "parked",
        reps: 1,
        concurrency: 1,
    },
];

const CONCURRENCY_POINTS: &[BenchPointSpec] = &[
    BenchPointSpec {
        label: "c=1",
        target_depth: 2048,
        gen_tokens: 128,
        cold_vs_warm: "cold",
        reps: 1,
        concurrency: 1,
    },
    BenchPointSpec {
        label: "c=2",
        target_depth: 2048,
        gen_tokens: 128,
        cold_vs_warm: "cold",
        reps: 1,
        concurrency: 2,
    },
    BenchPointSpec {
        label: "c=4",
        target_depth: 2048,
        gen_tokens: 128,
        cold_vs_warm: "cold",
        reps: 1,
        concurrency: 4,
    },
    BenchPointSpec {
        label: "c=8",
        target_depth: 2048,
        gen_tokens: 128,
        cold_vs_warm: "cold",
        reps: 1,
        concurrency: 8,
    },
];

pub const BUILTIN_SUITES: &[BenchSuiteDef] = &[
    BenchSuiteDef {
        id: SUITE_QUICK_ID,
        name: "Quick",
        description: "Fast smoke test at 512 and 2K cold prompt depths (2 reps each).",
        version: 1,
        est_duration_s: 20,
        locked_harness: "none",
        warmup_prompt_tokens: 128,
        warmup_gen_tokens: 24,
        points: QUICK_POINTS,
    },
    BenchSuiteDef {
        id: SUITE_STANDARD_ID,
        name: "Standard",
        description:
            "Reproducible depth scaling at 512, 2K, 8K cold (3 reps) plus 8K warm cache repeat.",
        version: 1,
        est_duration_s: 90,
        locked_harness: "none",
        warmup_prompt_tokens: 128,
        warmup_gen_tokens: 32,
        points: STANDARD_POINTS,
    },
    BenchSuiteDef {
        id: SUITE_CONTEXT_SWEEP_ID,
        name: "Context sweep",
        description:
            "Cold prompt scaling from 512 up to 32K (or 64K/128K), auto-capped to KV capacity.",
        version: 1,
        est_duration_s: 240,
        locked_harness: "none",
        warmup_prompt_tokens: 128,
        warmup_gen_tokens: 24,
        points: CONTEXT_SWEEP_POINTS,
    },
    BenchSuiteDef {
        id: SUITE_AGENT_CACHE_ID,
        name: "Agent cache",
        description:
            "Synthetic 12K coding-agent prefix testing cold, warm, and parked KV retention after a side request.",
        version: 1,
        est_duration_s: 120,
        locked_harness: "sim:agent-cache",
        warmup_prompt_tokens: 128,
        warmup_gen_tokens: 24,
        points: AGENT_CACHE_POINTS,
    },
    BenchSuiteDef {
        id: SUITE_CONCURRENCY_ID,
        name: "Concurrency",
        description:
            "Multi-stream throughput scaling at c=1, 2, 4, 8 concurrent requests. Reports aggregate tok/s, per-stream tok/s, and TTFT under load.",
        version: 1,
        est_duration_s: 180,
        locked_harness: "none",
        warmup_prompt_tokens: 128,
        warmup_gen_tokens: 24,
        points: CONCURRENCY_POINTS,
    },
];

pub fn find_suite(id: &str) -> Option<&'static BenchSuiteDef> {
    BUILTIN_SUITES.iter().find(|s| s.id == id)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BenchPointInfo {
    pub label: String,
    pub target_depth: usize,
    pub gen_tokens: usize,
    pub cold_vs_warm: String,
    pub reps: u32,
    pub concurrency: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BenchSuiteInfo {
    pub id: String,
    pub name: String,
    pub description: String,
    pub version: i64,
    pub est_duration_s: u32,
    pub locked_harness: String,
    pub points: Vec<BenchPointInfo>,
}

pub fn builtin_suite_infos() -> Vec<BenchSuiteInfo> {
    BUILTIN_SUITES
        .iter()
        .map(|s| BenchSuiteInfo {
            id: s.id.to_string(),
            name: s.name.to_string(),
            description: s.description.to_string(),
            version: s.version,
            est_duration_s: s.est_duration_s,
            locked_harness: s.locked_harness.to_string(),
            points: s
                .points
                .iter()
                .map(|p| BenchPointInfo {
                    label: p.label.to_string(),
                    target_depth: p.target_depth,
                    gen_tokens: p.gen_tokens,
                    cold_vs_warm: p.cold_vs_warm.to_string(),
                    reps: p.reps,
                    concurrency: p.concurrency,
                })
                .collect(),
        })
        .collect()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BenchGpuInfo {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vram_bytes: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BenchPoint {
    pub seq: i64,
    pub label: String,
    pub target_depth: i64,
    pub prompt_depth: i64,
    pub gen_tokens: i64,
    pub cold_vs_warm: String,
    pub reps: i64,
    pub pp_tps: Option<f64>,
    pub pp_stddev: Option<f64>,
    pub tg_tps: Option<f64>,
    pub tg_stddev: Option<f64>,
    pub ttft_ms: Option<i64>,
    pub ttfa_ms: Option<i64>,
    pub cache_hit_pct: Option<f64>,
    pub peak_vram_bytes: Option<i64>,
    pub avg_power_w: Option<f64>,
    pub tok_per_watt: Option<f64>,
    pub duration_ms: Option<i64>,
    pub finish: String,
    #[serde(default = "empty_json_object")]
    pub extras: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BenchRun {
    pub id: String,
    pub schema_version: String,
    pub ts: i64,
    pub status: String,
    pub source: String,
    pub timing_source: String,
    pub suite_id: String,
    pub suite_version: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub import_hash: Option<String>,
    pub model: String,
    pub quant: String,
    pub kv_quant: String,
    pub flash_attn: Option<bool>,
    pub context_len: Option<i64>,
    pub engine: String,
    pub engine_version: String,
    pub speculative_mode: String,
    pub harness: String,
    pub session_key: String,
    pub hardware_fingerprint: String,
    pub hardware_label: String,
    pub gpus: Vec<BenchGpuInfo>,
    pub cpu_model: String,
    pub ram_total_bytes: i64,
    pub os_arch: String,
    pub pp_tps: Option<f64>,
    pub pp_stddev: Option<f64>,
    pub tg_tps: Option<f64>,
    pub tg_stddev: Option<f64>,
    pub ttft_ms: Option<i64>,
    pub ttfa_ms: Option<i64>,
    pub cache_hit_pct: Option<f64>,
    pub warm_ttft_ms: Option<i64>,
    pub peak_vram_bytes: Option<i64>,
    pub peak_ram_bytes: Option<i64>,
    pub peak_temp_c: Option<i64>,
    pub avg_power_w: Option<f64>,
    pub tok_per_watt: Option<f64>,
    pub duration_ms: Option<i64>,
    pub notes: String,
    pub tags: Vec<String>,
    #[serde(default = "empty_json_object")]
    pub extras: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BenchRunDetail {
    #[serde(flatten)]
    pub run: BenchRun,
    pub points: Vec<BenchPoint>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct BenchRunRequest {
    #[serde(default = "default_suite_id")]
    pub suite_id: String,
    pub target: Option<String>,
    pub model: Option<String>,
    pub engine: Option<String>,
    pub quant: Option<String>,
    pub kv_quant: Option<String>,
    pub flash_attn: Option<bool>,
    pub context_len: Option<i64>,
    pub engine_version: Option<String>,
    pub speculative_mode: Option<String>,
    pub reasoning_mode: Option<String>,
    pub backend: Option<String>,
    pub driver_version: Option<String>,
    pub kv_quant_v: Option<String>,
    pub split_mode: Option<String>,
    pub tensor_parallel: Option<i64>,
    pub pipeline_parallel: Option<i64>,
    pub n_batch: Option<i64>,
    pub n_ubatch: Option<i64>,
    pub reps_override: Option<u32>,
    pub max_depth_override: Option<usize>,
    pub notes: Option<String>,
    pub tags: Option<Vec<String>>,
    /// Never deserialized from HTTP JSON; populated only by CLI `--api-key-env`.
    #[serde(skip)]
    pub api_key: Option<String>,
}

fn default_suite_id() -> String {
    SUITE_STANDARD_ID.to_string()
}

pub fn empty_json_object() -> Value {
    json!({})
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BenchStatus {
    pub running: bool,
    pub run_id: Option<String>,
    pub suite_id: Option<String>,
    pub model: Option<String>,
    pub engine: Option<String>,
    pub phase: String,
    pub step_index: usize,
    pub step_total: usize,
    pub point_label: String,
    pub rep: u32,
    pub reps_total: u32,
    pub live_tps: Option<f64>,
    pub peak_vram_bytes: Option<i64>,
    pub gpu_temp_c: Option<i64>,
    pub elapsed_ms: i64,
    pub started_ts: Option<i64>,
    pub cancelling: bool,
}

impl Default for BenchStatus {
    fn default() -> Self {
        Self {
            running: false,
            run_id: None,
            suite_id: None,
            model: None,
            engine: None,
            phase: "idle".to_string(),
            step_index: 0,
            step_total: 0,
            point_label: String::new(),
            rep: 0,
            reps_total: 0,
            live_tps: None,
            peak_vram_bytes: None,
            gpu_temp_c: None,
            elapsed_ms: 0,
            started_ts: None,
            cancelling: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BenchProgressEvent {
    pub kind: String,
    pub status: BenchStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub completed_run_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BenchCapabilities {
    pub can_run: bool,
    pub can_delete: bool,
    #[serde(default)]
    pub can_import: bool,
    pub read_only: bool,
    pub demo: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BenchTargetModel {
    pub id: String,
    pub engine: String,
    pub quant: String,
    pub kv_quant: String,
    pub context_len: Option<i64>,
    pub kv_capacity: Option<i64>,
    pub version: String,
    pub state: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BenchTargetInfo {
    pub name: String,
    pub kind: String,
    pub url: String,
    pub up: bool,
    pub models: Vec<BenchTargetModel>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BenchSuitesResponse {
    pub suites: Vec<BenchSuiteInfo>,
    pub capabilities: BenchCapabilities,
    pub targets: Vec<BenchTargetInfo>,
    pub current_hardware_fingerprint: Option<String>,
    pub current_hardware_label: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct BenchListFilter {
    pub suite_id: Option<String>,
    pub model: Option<String>,
    pub engine: Option<String>,
    pub harness: Option<String>,
    pub hardware: Option<String>,
    pub status: Option<String>,
    pub source: Option<String>,
    pub q: Option<String>,
    pub page: Option<usize>,
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BenchRunsPage {
    pub page: usize,
    pub limit: usize,
    pub total: usize,
    pub items: Vec<BenchRun>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct BenchLeaderboardQuery {
    pub suite_id: Option<String>,
    pub metric: Option<String>,
    pub depth: Option<i64>,
    pub hardware: Option<String>,
    pub engine: Option<String>,
    pub harness: Option<String>,
    #[serde(default)]
    pub include_imported: bool,
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HardwareFacet {
    pub fingerprint: String,
    pub label: String,
    pub runs: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct BenchLeaderboardFacets {
    pub suites: Vec<String>,
    pub engines: Vec<String>,
    pub harnesses: Vec<String>,
    pub depths: Vec<i64>,
    pub hardwares: Vec<HardwareFacet>,
    #[serde(default)]
    pub imported_runs: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BenchLeaderboardItem {
    pub rank: usize,
    pub run: BenchRun,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub point: Option<BenchPoint>,
    pub metric_value: Option<f64>,
    pub run_count_in_group: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BenchLeaderboardResponse {
    pub suite_id: String,
    pub metric: String,
    pub depth: Option<i64>,
    pub current_hardware_fingerprint: Option<String>,
    pub current_hardware_label: Option<String>,
    pub items: Vec<BenchLeaderboardItem>,
    pub facets: BenchLeaderboardFacets,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BenchCompareResponse {
    pub runs: Vec<BenchRunDetail>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BenchImportResponse {
    pub imported: Vec<BenchRunDetail>,
    pub skipped_duplicates: usize,
    pub format: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CaptureSessionRequest {
    pub session_key: Option<String>,
    pub model: Option<String>,
    pub client: Option<String>,
    pub since: Option<i64>,
    pub until: Option<i64>,
    pub quant: Option<String>,
    pub kv_quant: Option<String>,
    pub context_len: Option<i64>,
    pub engine_version: Option<String>,
    pub notes: Option<String>,
}

/// Extract normalized GPU descriptors from a `HardwareSnapshot`.
pub fn gpus_from_snapshot(hw: &HardwareSnapshot) -> Vec<BenchGpuInfo> {
    if !hw.gpus.is_empty() {
        hw.gpus
            .iter()
            .map(|g| BenchGpuInfo {
                name: g.name.trim().to_string(),
                vram_bytes: g.vram_total,
            })
            .collect()
    } else if !hw.gpu_name.trim().is_empty() {
        vec![BenchGpuInfo {
            name: hw.gpu_name.trim().to_string(),
            vram_bytes: hw.vram_total,
        }]
    } else {
        Vec::new()
    }
}

/// Compute a stable 16-hex hardware fingerprint for cross-rig grouping.
pub fn compute_hardware_fingerprint(
    gpus: &[BenchGpuInfo],
    cpu_model: &str,
    ram_total_bytes: i64,
    os_arch: &str,
) -> String {
    let mut gpu_parts: Vec<String> = gpus
        .iter()
        .map(|g| {
            let vram_gb = g
                .vram_bytes
                .map(|b| (b as f64 / (1024.0 * 1024.0 * 1024.0)).round() as i64)
                .unwrap_or(0);
            format!("{}:{}g", g.name.trim().to_ascii_lowercase(), vram_gb)
        })
        .collect();
    gpu_parts.sort();
    let ram_gb = (ram_total_bytes as f64 / (1024.0 * 1024.0 * 1024.0)).round() as i64;
    let payload = format!(
        "gpus={}|cpu={}|ram={}g|os={}",
        gpu_parts.join(","),
        cpu_model.trim().to_ascii_lowercase(),
        ram_gb,
        os_arch.trim().to_ascii_lowercase()
    );
    let digest = Sha256::digest(payload.as_bytes());
    hex::encode(&digest[..8])
}

/// Format a concise human-readable hardware label without middots or hostnames.
pub fn build_hardware_label(
    gpus: &[BenchGpuInfo],
    cpu_model: &str,
    ram_total_bytes: i64,
) -> String {
    if !gpus.is_empty() {
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        let mut order: Vec<String> = Vec::new();
        for g in gpus {
            let short = shorten_gpu_name(&g.name);
            let label = match g.vram_bytes {
                Some(b) if b > 0 => {
                    let gb = (b as f64 / (1024.0 * 1024.0 * 1024.0)).round() as i64;
                    if short.to_ascii_lowercase().contains(&format!("{gb}gb"))
                        || short.to_ascii_lowercase().contains(&format!("{gb}g"))
                    {
                        short
                    } else {
                        format!("{short} {gb}GB")
                    }
                }
                _ => short,
            };
            if !counts.contains_key(&label) {
                order.push(label.clone());
            }
            *counts.entry(label).or_insert(0) += 1;
        }
        let parts: Vec<String> = order
            .into_iter()
            .map(|lbl| {
                let n = counts[&lbl];
                if n > 1 {
                    format!("{n}x {lbl}")
                } else {
                    lbl
                }
            })
            .collect();
        return parts.join(" + ");
    }

    let ram_gb = (ram_total_bytes as f64 / (1024.0 * 1024.0 * 1024.0)).round() as i64;
    let cpu = cpu_model.trim();
    match (!cpu.is_empty(), ram_gb > 0) {
        (true, true) => format!("{cpu} ({ram_gb}GB RAM)"),
        (true, false) => cpu.to_string(),
        (false, true) => format!("CPU ({ram_gb}GB RAM)"),
        (false, false) => "Unknown hardware".to_string(),
    }
}

pub fn shorten_gpu_name(raw: &str) -> String {
    let mut s = raw.trim().to_string();
    for prefix in [
        "NVIDIA GeForce ",
        "NVIDIA ",
        "AMD Radeon ",
        "AMD ",
        "Intel Arc ",
    ] {
        if let Some(rest) = s.strip_prefix(prefix) {
            s = rest.trim().to_string();
            break;
        }
    }
    if s.is_empty() {
        raw.trim().to_string()
    } else {
        s
    }
}

/// Build `(fingerprint, label, gpus, cpu_model, ram_total_bytes, os_arch)` from host + live hardware.
pub fn current_hardware_identity(
    hw: Option<&HardwareSnapshot>,
    host: &HostInfo,
) -> (String, String, Vec<BenchGpuInfo>, String, i64, String) {
    let gpus = hw.map(gpus_from_snapshot).unwrap_or_default();
    let ram = hw
        .and_then(|h| h.ram_total)
        .filter(|&v| v > 0)
        .unwrap_or(host.ram_total_bytes);
    let fp = compute_hardware_fingerprint(&gpus, &host.cpu_model, ram, &host.os_arch);
    let label = build_hardware_label(&gpus, &host.cpu_model, ram);
    (
        fp,
        label,
        gpus,
        host.cpu_model.clone(),
        ram,
        host.os_arch.clone(),
    )
}

/// Validate a benchmark metric identifier, returning canonical metric name + whether smaller is better.
pub fn normalize_leaderboard_metric(raw: Option<&str>) -> (&'static str, bool) {
    match raw.unwrap_or("tg_tps").trim() {
        "pp_tps" => ("pp_tps", false),
        "ttft_ms" => ("ttft_ms", true),
        "ttfa_ms" => ("ttfa_ms", true),
        "tok_per_watt" => ("tok_per_watt", false),
        "cache_hit_pct" => ("cache_hit_pct", false),
        "peak_vram_bytes" => ("peak_vram_bytes", true),
        _ => ("tg_tps", false),
    }
}
