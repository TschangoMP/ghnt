//! Community benchmark JSON importer (`ghnt_bench_v1` + `llama-bench -o json`).
//!
//! Security & privacy invariants:
//! - Hard 2 MiB payload cap, max 50 runs/request, max 64 points/run.
//! - Rejects non-finite (`NaN`/`Inf`), negative, or out-of-bounds numbers.
//! - Strips hostnames, IPv4 addresses, URLs, filesystem paths, and sensitive/content `extras` keys.
//! - Always forces `source = "imported_json"`, fresh UUID `id`, empty `session_key`, and
//!   recomputes canonical `import_hash` for deduplication.

use crate::bench::export::compute_import_hash;
use crate::bench::{
    build_hardware_label, compute_hardware_fingerprint, BenchGpuInfo, BenchPoint, BenchRun,
    BenchRunDetail, BENCH_SCHEMA_VERSION, MAX_IMPORT_BYTES, SUITE_LLAMA_BENCH_ID,
};
use chrono::Utc;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use uuid::Uuid;

pub const MAX_IMPORT_RUNS: usize = 50;
pub const MAX_IMPORT_POINTS: usize = 64;
const MAX_TPS: f64 = 1_000_000.0;
const MAX_DEPTH_IMPORT: i64 = 4_000_000;
const MAX_REPS_IMPORT: i64 = 100;
const MAX_EXTRAS_BYTES: usize = 8192;

#[derive(Debug)]
pub enum ImportError {
    TooLarge(String),
    Invalid(String),
}

impl std::fmt::Display for ImportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooLarge(m) | Self::Invalid(m) => f.write_str(m),
        }
    }
}

pub struct ParsedImport {
    pub runs: Vec<BenchRunDetail>,
    pub format: String,
}

/// Parse, validate, and sanitize raw JSON bytes from either `ghnt_bench_v1`
/// (single run, array, or `{"runs": [...]}`) or `llama-bench -o json`.
pub fn parse_import_bytes(bytes: &[u8]) -> Result<ParsedImport, ImportError> {
    if bytes.is_empty() {
        return Err(ImportError::Invalid("empty import payload".to_string()));
    }
    if bytes.len() > MAX_IMPORT_BYTES {
        return Err(ImportError::TooLarge(format!(
            "import payload exceeds {} MiB limit",
            MAX_IMPORT_BYTES / (1024 * 1024)
        )));
    }
    let val: Value = serde_json::from_slice(bytes)
        .map_err(|e| ImportError::Invalid(format!("invalid JSON: {e}")))?;

    if is_llama_bench_json(&val) {
        let runs = parse_llama_bench_array(val.as_array().unwrap())?;
        return Ok(ParsedImport {
            runs,
            format: "llama_bench_json".to_string(),
        });
    }

    let raw_items: Vec<&Value> = match &val {
        Value::Object(obj) => {
            if let Some(arr) = obj.get("runs").and_then(|v| v.as_array()) {
                arr.iter().collect()
            } else {
                vec![&val]
            }
        }
        Value::Array(arr) => arr.iter().collect(),
        _ => {
            return Err(ImportError::Invalid(
                "expected a ghnt_bench_v1 JSON object, array, or llama-bench -o json array"
                    .to_string(),
            ));
        }
    };

    if raw_items.is_empty() {
        return Err(ImportError::Invalid(
            "no benchmark runs found in JSON".to_string(),
        ));
    }
    if raw_items.len() > MAX_IMPORT_RUNS {
        return Err(ImportError::Invalid(format!(
            "too many runs in one import (max {MAX_IMPORT_RUNS})"
        )));
    }

    let mut runs = Vec::with_capacity(raw_items.len());
    for (idx, item) in raw_items.into_iter().enumerate() {
        let parsed = parse_ghnt_bench_run(item)
            .map_err(|e| ImportError::Invalid(format!("run #{}: {e}", idx + 1)))?;
        runs.push(parsed);
    }

    Ok(ParsedImport {
        runs,
        format: BENCH_SCHEMA_VERSION.to_string(),
    })
}

fn is_llama_bench_json(val: &Value) -> bool {
    let Some(arr) = val.as_array() else {
        return false;
    };
    let Some(first) = arr.first().and_then(|v| v.as_object()) else {
        return false;
    };
    first.contains_key("avg_ts")
        && (first.contains_key("n_prompt") || first.contains_key("n_gen"))
        && !first.contains_key("schema_version")
}

fn parse_ghnt_bench_run(val: &Value) -> Result<BenchRunDetail, String> {
    let obj = val
        .as_object()
        .ok_or_else(|| "run must be a JSON object".to_string())?;

    let schema = str_field(obj, "schema_version").unwrap_or_else(|| BENCH_SCHEMA_VERSION.into());
    if schema != BENCH_SCHEMA_VERSION {
        return Err(format!(
            "unsupported schema_version '{schema}' (expected '{BENCH_SCHEMA_VERSION}')"
        ));
    }

    let model = sanitize_short_text(
        &str_field(obj, "model").ok_or_else(|| "missing required 'model' field".to_string())?,
        160,
    );
    if model.is_empty() {
        return Err("'model' cannot be empty".to_string());
    }

    let suite_id = sanitize_identifier(
        &str_field(obj, "suite_id").unwrap_or_else(|| "standard".to_string()),
        48,
    );
    if suite_id.is_empty() {
        return Err("'suite_id' cannot be empty".to_string());
    }
    let suite_version = opt_i64(obj.get("suite_version"), 1, 100)?.unwrap_or(1);

    let now_ts = Utc::now().timestamp();
    let ts = opt_i64(obj.get("ts"), 946_684_800, now_ts + 86_400 * 365)?.unwrap_or(now_ts);

    let timing_source = sanitize_identifier(
        &str_field(obj, "timing_source").unwrap_or_else(|| "client_sse".to_string()),
        32,
    );
    let engine = sanitize_identifier(
        &str_field(obj, "engine").unwrap_or_else(|| "unknown".to_string()),
        48,
    );
    let engine_version =
        sanitize_short_text(&str_field(obj, "engine_version").unwrap_or_default(), 48);
    let quant = sanitize_short_text(&str_field(obj, "quant").unwrap_or_default(), 40);
    let kv_quant = sanitize_short_text(&str_field(obj, "kv_quant").unwrap_or_default(), 32);
    let flash_attn = obj.get("flash_attn").and_then(|v| v.as_bool());
    let context_len = opt_i64(obj.get("context_len"), 1, 16_777_216)?;
    let speculative_mode =
        sanitize_short_text(&str_field(obj, "speculative_mode").unwrap_or_default(), 48);
    let harness = {
        let raw = sanitize_short_text(&str_field(obj, "harness").unwrap_or_default(), 48);
        if raw.is_empty() {
            "none".to_string()
        } else {
            raw
        }
    };

    // Accept both portable nested `hardware: { ... }` and flat top-level hardware fields
    let hw_obj = obj.get("hardware").and_then(|v| v.as_object());
    let gpus_val = hw_obj
        .and_then(|h| h.get("gpus"))
        .or_else(|| obj.get("gpus"));
    let mut gpus: Vec<BenchGpuInfo> = Vec::new();
    if let Some(arr) = gpus_val.and_then(|v| v.as_array()) {
        for g in arr.iter().take(16) {
            if let Some(go) = g.as_object() {
                let name = sanitize_short_text(&str_field(go, "name").unwrap_or_default(), 96);
                if !name.is_empty() {
                    let vram_bytes =
                        opt_i64(go.get("vram_bytes"), 0, 16 * 1024 * 1024 * 1024 * 1024)?;
                    gpus.push(BenchGpuInfo { name, vram_bytes });
                }
            }
        }
    }
    let cpu_model = sanitize_short_text(
        &hw_obj
            .and_then(|h| str_field(h, "cpu_model"))
            .or_else(|| str_field(obj, "cpu_model"))
            .unwrap_or_default(),
        120,
    );
    let ram_total_bytes = opt_i64(
        hw_obj
            .and_then(|h| h.get("ram_total_bytes"))
            .or_else(|| obj.get("ram_total_bytes")),
        0,
        64 * 1024 * 1024 * 1024 * 1024,
    )?
    .unwrap_or(0);
    let os_arch = sanitize_short_text(
        &hw_obj
            .and_then(|h| str_field(h, "os_arch"))
            .or_else(|| str_field(obj, "os_arch"))
            .unwrap_or_default(),
        48,
    );
    let raw_hw_label = hw_obj
        .and_then(|h| str_field(h, "label"))
        .or_else(|| str_field(obj, "hardware_label"))
        .unwrap_or_default();
    let hardware_label = {
        let cleaned = sanitize_short_text(&raw_hw_label, 140);
        if cleaned.is_empty() {
            build_hardware_label(&gpus, &cpu_model, ram_total_bytes)
        } else {
            cleaned
        }
    };
    let hardware_fingerprint = {
        let raw_fp = hw_obj
            .and_then(|h| str_field(h, "fingerprint"))
            .or_else(|| str_field(obj, "hardware_fingerprint"))
            .unwrap_or_default();
        let cleaned = sanitize_identifier(&raw_fp, 32);
        if cleaned.len() >= 8 {
            cleaned
        } else if !gpus.is_empty() || !cpu_model.is_empty() || ram_total_bytes > 0 {
            compute_hardware_fingerprint(&gpus, &cpu_model, ram_total_bytes, &os_arch)
        } else {
            compute_hardware_fingerprint(&[], &hardware_label, 0, &os_arch)
        }
    };

    // Parse & validate points
    let raw_points = obj
        .get("points")
        .and_then(|v| v.as_array())
        .ok_or_else(|| "missing required 'points' array".to_string())?;
    if raw_points.is_empty() {
        return Err("'points' array cannot be empty".to_string());
    }
    if raw_points.len() > MAX_IMPORT_POINTS {
        return Err(format!("too many points in run (max {MAX_IMPORT_POINTS})"));
    }

    let mut points = Vec::with_capacity(raw_points.len());
    for (idx, pv) in raw_points.iter().enumerate() {
        let po = pv
            .as_object()
            .ok_or_else(|| format!("point #{idx} must be an object"))?;
        let label = sanitize_short_text(
            &str_field(po, "label").unwrap_or_else(|| format!("p{idx}")),
            48,
        );
        let target_depth = opt_i64(po.get("target_depth"), 0, MAX_DEPTH_IMPORT)?.unwrap_or(0);
        let prompt_depth =
            opt_i64(po.get("prompt_depth"), 0, MAX_DEPTH_IMPORT)?.unwrap_or(target_depth);
        let gen_tokens = opt_i64(po.get("gen_tokens"), 0, MAX_DEPTH_IMPORT)?.unwrap_or(0);
        let cold_vs_warm = match str_field(po, "cold_vs_warm").as_deref() {
            Some("warm") => "warm".to_string(),
            Some("parked") => "parked".to_string(),
            _ => "cold".to_string(),
        };
        let reps = opt_i64(po.get("reps"), 1, MAX_REPS_IMPORT)?.unwrap_or(1);
        let pp_tps = opt_f64(po.get("pp_tps"), 0.0, MAX_TPS)?;
        let pp_stddev = opt_f64(po.get("pp_stddev"), 0.0, MAX_TPS)?;
        let tg_tps = opt_f64(po.get("tg_tps"), 0.0, MAX_TPS)?;
        let tg_stddev = opt_f64(po.get("tg_stddev"), 0.0, MAX_TPS)?;
        let ttft_ms = opt_i64(po.get("ttft_ms"), 0, 86_400_000)?;
        let ttfa_ms = opt_i64(po.get("ttfa_ms"), 0, 86_400_000)?;
        let cache_hit_pct = opt_f64(po.get("cache_hit_pct"), 0.0, 100.0)?;
        let peak_vram_bytes =
            opt_i64(po.get("peak_vram_bytes"), 0, 16 * 1024 * 1024 * 1024 * 1024)?;
        let avg_power_w = opt_f64(po.get("avg_power_w"), 0.0, 20_000.0)?;
        let tok_per_watt = opt_f64(po.get("tok_per_watt"), 0.0, 10_000.0)?;
        let duration_ms = opt_i64(po.get("duration_ms"), 0, 86_400_000)?;
        let finish = sanitize_short_text(
            &str_field(po, "finish").unwrap_or_else(|| "stop".into()),
            32,
        );
        let p_extras = sanitize_extras_value(po.get("extras"));

        if pp_tps.is_none() && tg_tps.is_none() && ttft_ms.is_none() {
            return Err(format!(
                "point #{idx} must include at least one metric (pp_tps, tg_tps, or ttft_ms)"
            ));
        }

        points.push(BenchPoint {
            seq: idx as i64,
            label,
            target_depth,
            prompt_depth,
            gen_tokens,
            cold_vs_warm,
            reps,
            pp_tps,
            pp_stddev,
            tg_tps,
            tg_stddev,
            ttft_ms,
            ttfa_ms,
            cache_hit_pct,
            peak_vram_bytes,
            avg_power_w,
            tok_per_watt,
            duration_ms,
            finish,
            extras: p_extras,
        });
    }

    // Accept both portable nested `summary: { ... }` and flat top-level summary fields
    let sum_obj = obj.get("summary").and_then(|v| v.as_object());
    let get_sum = |k: &str| sum_obj.and_then(|s| s.get(k)).or_else(|| obj.get(k));

    let pp_tps = opt_f64(get_sum("pp_tps"), 0.0, MAX_TPS)?
        .or_else(|| mean_opt(points.iter().filter_map(|p| p.pp_tps)));
    let pp_stddev = opt_f64(get_sum("pp_stddev"), 0.0, MAX_TPS)?;
    let tg_tps = opt_f64(get_sum("tg_tps"), 0.0, MAX_TPS)?
        .or_else(|| mean_opt(points.iter().filter_map(|p| p.tg_tps)));
    let tg_stddev = opt_f64(get_sum("tg_stddev"), 0.0, MAX_TPS)?;
    let ttft_ms = opt_i64(get_sum("ttft_ms"), 0, 86_400_000)?
        .or_else(|| mean_i64_opt(points.iter().filter_map(|p| p.ttft_ms)));
    let ttfa_ms = opt_i64(get_sum("ttfa_ms"), 0, 86_400_000)?;
    let cache_hit_pct = opt_f64(get_sum("cache_hit_pct"), 0.0, 100.0)?;
    let warm_ttft_ms = opt_i64(get_sum("warm_ttft_ms"), 0, 86_400_000)?;
    let peak_vram_bytes = opt_i64(
        get_sum("peak_vram_bytes"),
        0,
        16 * 1024 * 1024 * 1024 * 1024,
    )?
    .or_else(|| points.iter().filter_map(|p| p.peak_vram_bytes).max());
    let peak_ram_bytes = opt_i64(get_sum("peak_ram_bytes"), 0, 64 * 1024 * 1024 * 1024 * 1024)?;
    let peak_temp_c = opt_i64(get_sum("peak_temp_c"), 0, 150)?;
    let avg_power_w = opt_f64(get_sum("avg_power_w"), 0.0, 20_000.0)?;
    let tok_per_watt = opt_f64(get_sum("tok_per_watt"), 0.0, 10_000.0)?;
    let duration_ms = opt_i64(get_sum("duration_ms"), 0, 86_400_000)?;

    let notes = sanitize_short_text(&str_field(obj, "notes").unwrap_or_default(), 240);
    let mut tags: Vec<String> = Vec::new();
    if let Some(arr) = obj.get("tags").and_then(|v| v.as_array()) {
        for t in arr.iter().take(12) {
            if let Some(s) = t.as_str() {
                let clean = sanitize_short_text(s, 32);
                if !clean.is_empty() {
                    tags.push(clean);
                }
            }
        }
    }
    let extras = sanitize_extras_value(obj.get("extras"));

    let mut detail = BenchRunDetail {
        run: BenchRun {
            id: Uuid::new_v4().to_string(),
            schema_version: BENCH_SCHEMA_VERSION.to_string(),
            ts,
            status: "completed".to_string(),
            source: "imported_json".to_string(),
            timing_source,
            suite_id,
            suite_version,
            import_hash: None,
            model,
            quant,
            kv_quant,
            flash_attn,
            context_len,
            engine,
            engine_version,
            speculative_mode,
            harness,
            session_key: String::new(),
            hardware_fingerprint,
            hardware_label,
            gpus,
            cpu_model,
            ram_total_bytes,
            os_arch,
            pp_tps,
            pp_stddev,
            tg_tps,
            tg_stddev,
            ttft_ms,
            ttfa_ms,
            cache_hit_pct,
            warm_ttft_ms,
            peak_vram_bytes,
            peak_ram_bytes,
            peak_temp_c,
            avg_power_w,
            tok_per_watt,
            duration_ms,
            notes,
            tags,
            extras,
        },
        points,
    };
    detail.run.import_hash = Some(compute_import_hash(&detail));
    Ok(detail)
}

/// Convert `llama-bench -o json` output array into normalized `BenchRunDetail`s.
fn parse_llama_bench_array(arr: &[Value]) -> Result<Vec<BenchRunDetail>, ImportError> {
    if arr.is_empty() {
        return Err(ImportError::Invalid(
            "empty llama-bench JSON array".to_string(),
        ));
    }
    if arr.len() > 256 {
        return Err(ImportError::Invalid(
            "llama-bench JSON array exceeds 256 entries".to_string(),
        ));
    }

    // The group key also covers batching/offload/footprint config so entries that
    // differ only in those fields are not merged into one run (issue #2).
    type GroupKey = (
        (String, String, String, String, Option<bool>, String, String),
        String,
    );
    let mut groups: BTreeMap<GroupKey, Vec<&Map<String, Value>>> = BTreeMap::new();

    for (idx, item) in arr.iter().enumerate() {
        let obj = item.as_object().ok_or_else(|| {
            ImportError::Invalid(format!("llama-bench entry #{idx} is not an object"))
        })?;

        let raw_file = str_field(obj, "model_filename").unwrap_or_default();
        let raw_type = str_field(obj, "model_type").unwrap_or_default();
        let model = extract_gguf_model_name(&raw_file, &raw_type);
        if model.is_empty() {
            return Err(ImportError::Invalid(format!(
                "llama-bench entry #{idx} missing model_filename / model_type"
            )));
        }
        let quant = extract_quant_from_name(&raw_file, &raw_type);
        let kv_quant = sanitize_short_text(&str_field(obj, "type_k").unwrap_or_default(), 24);
        let kv_quant_v = sanitize_short_text(&str_field(obj, "type_v").unwrap_or_default(), 24);
        let flash_attn = obj
            .get("flash_attn")
            .and_then(|v| v.as_bool().or_else(|| v.as_i64().map(|n| n != 0)));
        let gpu_info = sanitize_short_text(&str_field(obj, "gpu_info").unwrap_or_default(), 120);
        let build = str_field(obj, "build_number")
            .or_else(|| {
                obj.get("build_number")
                    .and_then(|v| v.as_i64())
                    .map(|n| format!("b{n}"))
            })
            .or_else(|| str_field(obj, "build_commit").map(|c| c.chars().take(8).collect()))
            .unwrap_or_default();

        let config_extra = [
            int_field(obj, "n_batch"),
            int_field(obj, "n_ubatch"),
            int_field(obj, "n_gpu_layers"),
            int_field(obj, "model_n_params"),
            int_field(obj, "model_size"),
        ]
        .iter()
        .map(|v| v.map(|n| n.to_string()).unwrap_or_default())
        .chain(std::iter::once(
            str_field(obj, "split_mode").unwrap_or_default(),
        ))
        .collect::<Vec<_>>()
        .join("|");

        groups
            .entry((
                (
                    model, quant, kv_quant, kv_quant_v, flash_attn, gpu_info, build,
                ),
                config_extra,
            ))
            .or_default()
            .push(obj);
    }

    if groups.len() > MAX_IMPORT_RUNS {
        return Err(ImportError::Invalid(format!(
            "too many distinct llama-bench configurations in one file (max {MAX_IMPORT_RUNS})"
        )));
    }

    let now_ts = Utc::now().timestamp();
    let mut out = Vec::with_capacity(groups.len());

    for (((model, quant, kv_quant, kv_quant_v, flash_attn, gpu_info, build), _config), entries) in
        groups
    {
        let first = entries[0];
        let cpu_model = sanitize_short_text(&str_field(first, "cpu_info").unwrap_or_default(), 120);
        let backends = sanitize_short_text(&str_field(first, "backends").unwrap_or_default(), 48);
        let ts = first
            .get("test_time")
            .and_then(|v| v.as_str())
            .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
            .map(|dt| dt.timestamp())
            .unwrap_or(now_ts);

        let gpus: Vec<BenchGpuInfo> = if gpu_info.is_empty() {
            Vec::new()
        } else {
            gpu_info
                .split(',')
                .map(|part| sanitize_short_text(part, 96))
                .filter(|s| !s.is_empty())
                .map(|name| BenchGpuInfo {
                    name,
                    vram_bytes: None,
                })
                .collect()
        };
        let hardware_label = build_hardware_label(&gpus, &cpu_model, 0);
        let hardware_fingerprint = compute_hardware_fingerprint(&gpus, &cpu_model, 0, "");

        // Merge pp and tg entries by depth (n_depth if present, else n_prompt / 0)
        struct DepthBucket {
            depth: i64,
            pp_depth: i64,
            gen_tokens: i64,
            pp_tps: Option<f64>,
            pp_stddev: Option<f64>,
            tg_tps: Option<f64>,
            tg_stddev: Option<f64>,
            reps: i64,
        }
        let mut by_depth: BTreeMap<i64, DepthBucket> = BTreeMap::new();
        let mut standalone_pp: Option<(i64, f64, Option<f64>, i64)> = None;
        let mut standalone_tg: Option<(i64, f64, Option<f64>, i64)> = None;

        for obj in &entries {
            let n_prompt = opt_i64(obj.get("n_prompt"), 0, MAX_DEPTH_IMPORT)
                .map_err(ImportError::Invalid)?
                .unwrap_or(0);
            let n_gen = opt_i64(obj.get("n_gen"), 0, MAX_DEPTH_IMPORT)
                .map_err(ImportError::Invalid)?
                .unwrap_or(0);
            let n_depth = opt_i64(obj.get("n_depth"), 0, MAX_DEPTH_IMPORT)
                .map_err(ImportError::Invalid)?
                .unwrap_or(0);
            let avg_ts = opt_f64(obj.get("avg_ts"), 0.0, MAX_TPS)
                .map_err(ImportError::Invalid)?
                .ok_or_else(|| ImportError::Invalid("llama-bench entry missing avg_ts".into()))?;
            let stddev_ts =
                opt_f64(obj.get("stddev_ts"), 0.0, MAX_TPS).map_err(ImportError::Invalid)?;
            let reps = obj
                .get("samples_ts")
                .and_then(|v| v.as_array())
                .map(|a| (a.len() as i64).clamp(1, MAX_REPS_IMPORT))
                .unwrap_or(5);

            if n_depth > 0 {
                let b = by_depth.entry(n_depth).or_insert(DepthBucket {
                    depth: n_depth,
                    pp_depth: n_depth,
                    gen_tokens: 0,
                    pp_tps: None,
                    pp_stddev: None,
                    tg_tps: None,
                    tg_stddev: None,
                    reps,
                });
                if n_prompt > 0 && n_gen == 0 {
                    b.pp_tps = Some(avg_ts);
                    b.pp_stddev = stddev_ts;
                } else if n_gen > 0 {
                    b.tg_tps = Some(avg_ts);
                    b.tg_stddev = stddev_ts;
                    b.gen_tokens = n_gen;
                }
            } else if n_prompt > 0 && n_gen == 0 {
                if standalone_pp.is_none() && entries.len() == 2 {
                    standalone_pp = Some((n_prompt, avg_ts, stddev_ts, reps));
                } else {
                    let b = by_depth.entry(n_prompt).or_insert(DepthBucket {
                        depth: n_prompt,
                        pp_depth: n_prompt,
                        gen_tokens: 0,
                        pp_tps: None,
                        pp_stddev: None,
                        tg_tps: None,
                        tg_stddev: None,
                        reps,
                    });
                    b.pp_tps = Some(avg_ts);
                    b.pp_stddev = stddev_ts;
                }
            } else if n_gen > 0 {
                if standalone_tg.is_none() && entries.len() == 2 {
                    standalone_tg = Some((n_gen, avg_ts, stddev_ts, reps));
                } else {
                    let key = if n_prompt > 0 { n_prompt } else { 0 };
                    let b = by_depth.entry(key).or_insert(DepthBucket {
                        depth: key,
                        pp_depth: n_prompt,
                        gen_tokens: n_gen,
                        pp_tps: None,
                        pp_stddev: None,
                        tg_tps: None,
                        tg_stddev: None,
                        reps,
                    });
                    b.tg_tps = Some(avg_ts);
                    b.tg_stddev = stddev_ts;
                    b.gen_tokens = n_gen;
                }
            }
        }

        let mut points: Vec<BenchPoint> = Vec::new();
        if let (Some((n_p, pp, pp_sd, reps_p)), Some((n_g, tg, tg_sd, reps_g))) =
            (standalone_pp, standalone_tg)
        {
            points.push(BenchPoint {
                seq: 0,
                label: format!("pp{n_p}/tg{n_g}"),
                target_depth: n_p,
                prompt_depth: n_p,
                gen_tokens: n_g,
                cold_vs_warm: "cold".to_string(),
                reps: reps_p.max(reps_g),
                pp_tps: Some(pp),
                pp_stddev: pp_sd,
                tg_tps: Some(tg),
                tg_stddev: tg_sd,
                ttft_ms: if pp > 0.0 {
                    Some(((n_p as f64 / pp) * 1000.0).round() as i64)
                } else {
                    None
                },
                ttfa_ms: None,
                cache_hit_pct: None,
                peak_vram_bytes: None,
                avg_power_w: None,
                tok_per_watt: None,
                duration_ms: None,
                finish: "stop".to_string(),
                extras: json!({}),
            });
        } else {
            if let Some((n_p, pp, pp_sd, reps_p)) = standalone_pp {
                by_depth.insert(
                    n_p,
                    DepthBucket {
                        depth: n_p,
                        pp_depth: n_p,
                        gen_tokens: 0,
                        pp_tps: Some(pp),
                        pp_stddev: pp_sd,
                        tg_tps: None,
                        tg_stddev: None,
                        reps: reps_p,
                    },
                );
            }
            if let Some((n_g, tg, tg_sd, reps_g)) = standalone_tg {
                let b = by_depth.entry(0).or_insert(DepthBucket {
                    depth: 0,
                    pp_depth: 0,
                    gen_tokens: n_g,
                    pp_tps: None,
                    pp_stddev: None,
                    tg_tps: None,
                    tg_stddev: None,
                    reps: reps_g,
                });
                b.tg_tps = Some(tg);
                b.tg_stddev = tg_sd;
                b.gen_tokens = n_g;
            }
            for (seq, (_, b)) in by_depth.into_iter().take(MAX_IMPORT_POINTS).enumerate() {
                let label = if b.depth > 0 && b.gen_tokens > 0 {
                    format!("pp{}/tg{}", b.depth, b.gen_tokens)
                } else if b.depth > 0 {
                    format!("pp{}", b.depth)
                } else {
                    format!("tg{}", b.gen_tokens)
                };
                points.push(BenchPoint {
                    seq: seq as i64,
                    label,
                    target_depth: b.depth,
                    prompt_depth: b.pp_depth,
                    gen_tokens: b.gen_tokens,
                    cold_vs_warm: "cold".to_string(),
                    reps: b.reps,
                    pp_tps: b.pp_tps,
                    pp_stddev: b.pp_stddev,
                    tg_tps: b.tg_tps,
                    tg_stddev: b.tg_stddev,
                    ttft_ms: match (b.pp_tps, b.pp_depth) {
                        (Some(pp), d) if pp > 0.0 && d > 0 => {
                            Some(((d as f64 / pp) * 1000.0).round() as i64)
                        }
                        _ => None,
                    },
                    ttfa_ms: None,
                    cache_hit_pct: None,
                    peak_vram_bytes: None,
                    avg_power_w: None,
                    tok_per_watt: None,
                    duration_ms: None,
                    finish: "stop".to_string(),
                    extras: json!({}),
                });
            }
        }

        if points.is_empty() {
            continue;
        }

        let pp_tps = mean_opt(points.iter().filter_map(|p| p.pp_tps));
        let tg_tps = mean_opt(points.iter().filter_map(|p| p.tg_tps));
        let ttft_ms = mean_i64_opt(points.iter().filter_map(|p| p.ttft_ms));
        let notes = "Imported from llama-bench".to_string();
        // Structured metadata (issue #2): compute backend + asymmetric KV value type.
        // `backends` is no longer stuffed into free-text `notes`.
        let mut lb_meta = serde_json::Map::new();
        if !backends.is_empty() {
            lb_meta.insert("backend".to_string(), json!(backends));
        }
        if !kv_quant_v.is_empty() {
            lb_meta.insert("kv_quant_v".to_string(), json!(kv_quant_v));
        }
        // Batching / offload / footprint config from llama-bench (issue #2).
        if let Some(v) = int_field(first, "n_batch") {
            lb_meta.insert("n_batch".to_string(), json!(v));
        }
        if let Some(v) = int_field(first, "n_ubatch") {
            lb_meta.insert("n_ubatch".to_string(), json!(v));
        }
        if let Some(v) = int_field(first, "n_gpu_layers") {
            lb_meta.insert("n_gpu_layers".to_string(), json!(v));
        }
        if let Some(split) = str_field(first, "split_mode").filter(|s| !s.is_empty()) {
            lb_meta.insert(
                "split_mode".to_string(),
                json!(sanitize_short_text(&split, 24)),
            );
        }
        if let Some(v) = int_field(first, "model_n_params") {
            lb_meta.insert("params_total".to_string(), json!(v));
        }
        if let Some(v) = int_field(first, "model_size") {
            lb_meta.insert("model_size_bytes".to_string(), json!(v));
        }
        let mut lb_extras = json!({ "imported_format": "llama_bench_json" });
        if !lb_meta.is_empty() {
            lb_extras["metadata"] = Value::Object(lb_meta);
        }

        let mut detail = BenchRunDetail {
            run: BenchRun {
                id: Uuid::new_v4().to_string(),
                schema_version: BENCH_SCHEMA_VERSION.to_string(),
                ts,
                status: "completed".to_string(),
                source: "imported_json".to_string(),
                timing_source: "engine_native".to_string(),
                suite_id: SUITE_LLAMA_BENCH_ID.to_string(),
                suite_version: 1,
                import_hash: None,
                model,
                quant,
                kv_quant,
                flash_attn,
                context_len: None,
                engine: "llamacpp".to_string(),
                engine_version: sanitize_short_text(&build, 32),
                speculative_mode: String::new(),
                harness: "none".to_string(),
                session_key: String::new(),
                hardware_fingerprint,
                hardware_label,
                gpus,
                cpu_model,
                ram_total_bytes: 0,
                os_arch: String::new(),
                pp_tps,
                pp_stddev: points.first().and_then(|p| p.pp_stddev),
                tg_tps,
                tg_stddev: points.first().and_then(|p| p.tg_stddev),
                ttft_ms,
                ttfa_ms: None,
                cache_hit_pct: None,
                warm_ttft_ms: None,
                peak_vram_bytes: None,
                peak_ram_bytes: None,
                peak_temp_c: None,
                avg_power_w: None,
                tok_per_watt: None,
                duration_ms: None,
                notes,
                tags: vec!["llama-bench".to_string()],
                extras: lb_extras,
            },
            points,
        };
        detail.run.import_hash = Some(compute_import_hash(&detail));
        out.push(detail);
    }

    if out.is_empty() {
        return Err(ImportError::Invalid(
            "llama-bench JSON contained no usable pp/tg measurements".to_string(),
        ));
    }
    Ok(out)
}

fn extract_gguf_model_name(raw_file: &str, raw_type: &str) -> String {
    let base = raw_file.rsplit(['/', '\\']).next().unwrap_or("").trim();
    let trimmed = base
        .strip_suffix(".gguf")
        .or_else(|| base.strip_suffix(".GGUF"))
        .unwrap_or(base);
    if !trimmed.is_empty() {
        sanitize_short_text(trimmed, 140)
    } else {
        sanitize_short_text(raw_type, 140)
    }
}

fn extract_quant_from_name(raw_file: &str, raw_type: &str) -> String {
    for src in [raw_file, raw_type] {
        let up = src.to_ascii_uppercase();
        for tok in up.split(['-', '.', ' ', '/', '\\']) {
            if tok.starts_with('Q')
                && tok.len() >= 3
                && tok.chars().nth(1).is_some_and(|c| c.is_ascii_digit())
            {
                return tok.to_string();
            }
            if tok.starts_with("IQ")
                && tok.len() >= 4
                && tok.chars().nth(2).is_some_and(|c| c.is_ascii_digit())
            {
                return tok.to_string();
            }
            if matches!(
                tok,
                "MXFP4" | "NVFP4" | "FP16" | "BF16" | "FP8" | "F16" | "F32"
            ) {
                return tok.to_string();
            }
        }
    }
    String::new()
}

fn str_field(obj: &Map<String, Value>, key: &str) -> Option<String> {
    obj.get(key).and_then(|v| v.as_str()).map(|s| s.to_string())
}

/// Integer field accessor tolerant of both JSON numbers and numeric strings
/// (llama-bench emits ints, but imported files in the wild vary).
fn int_field(obj: &Map<String, Value>, key: &str) -> Option<i64> {
    obj.get(key).and_then(|v| {
        v.as_i64()
            .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
    })
}

fn opt_f64(val: Option<&Value>, min: f64, max: f64) -> Result<Option<f64>, String> {
    match val {
        None | Some(Value::Null) => Ok(None),
        Some(v) => {
            let f = v
                .as_f64()
                .ok_or_else(|| format!("expected finite number, got {v}"))?;
            if !f.is_finite() || f < min || f > max {
                return Err(format!(
                    "numeric value {f} out of allowed bounds [{min}, {max}]"
                ));
            }
            Ok(Some(f))
        }
    }
}

fn opt_i64(val: Option<&Value>, min: i64, max: i64) -> Result<Option<i64>, String> {
    match val {
        None | Some(Value::Null) => Ok(None),
        Some(v) => {
            let n = if let Some(i) = v.as_i64() {
                i
            } else if let Some(f) = v.as_f64() {
                if !f.is_finite() {
                    return Err("non-finite numeric value".to_string());
                }
                f.round() as i64
            } else {
                return Err(format!("expected integer, got {v}"));
            };
            if n < min || n > max {
                return Err(format!(
                    "integer value {n} out of allowed bounds [{min}, {max}]"
                ));
            }
            Ok(Some(n))
        }
    }
}

fn mean_opt(iter: impl Iterator<Item = f64>) -> Option<f64> {
    let vals: Vec<f64> = iter.filter(|v| v.is_finite()).collect();
    if vals.is_empty() {
        None
    } else {
        Some(vals.iter().sum::<f64>() / vals.len() as f64)
    }
}

fn mean_i64_opt(iter: impl Iterator<Item = i64>) -> Option<i64> {
    let vals: Vec<i64> = iter.collect();
    if vals.is_empty() {
        None
    } else {
        Some((vals.iter().sum::<i64>() as f64 / vals.len() as f64).round() as i64)
    }
}

fn sanitize_identifier(raw: &str, max_len: usize) -> String {
    raw.trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':' | '/'))
        .take(max_len)
        .collect()
}

/// Strip URLs, filesystem paths, IPv4 addresses, and control characters from imported display strings.
pub fn sanitize_short_text(raw: &str, max_len: usize) -> String {
    let mut tokens: Vec<&str> = Vec::new();
    for tok in raw.split_whitespace() {
        let low = tok.to_ascii_lowercase();
        if low.starts_with("http://")
            || low.starts_with("https://")
            || low.starts_with("file://")
            || low.starts_with("/home/")
            || low.starts_with("/users/")
            || low.starts_with("/root/")
            || low.starts_with("/tmp/")
            || low.starts_with("/var/")
            || low.starts_with("/etc/")
            || (tok.len() >= 3
                && tok.as_bytes()[1] == b':'
                && (tok.as_bytes()[2] == b'\\' || tok.as_bytes()[2] == b'/'))
            || looks_like_ipv4(tok)
        {
            continue;
        }
        tokens.push(tok);
    }
    let joined = tokens.join(" ");
    joined
        .chars()
        .filter(|c| !c.is_control() && *c != '·')
        .take(max_len)
        .collect::<String>()
        .trim()
        .to_string()
}

fn looks_like_ipv4(tok: &str) -> bool {
    let clean = tok.trim_matches(|c: char| !c.is_ascii_digit() && c != '.');
    let parts: Vec<&str> = clean.split('.').collect();
    parts.len() == 4
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.parse::<u8>().is_ok())
}

fn sanitize_extras_value(val: Option<&Value>) -> Value {
    let Some(Value::Object(map)) = val else {
        return json!({});
    };
    let clean = sanitize_extras_map(map, 0);
    let out = Value::Object(clean);
    if serde_json::to_string(&out).is_ok_and(|s| s.len() <= MAX_EXTRAS_BYTES) {
        out
    } else {
        json!({})
    }
}

fn sanitize_extras_map(map: &Map<String, Value>, depth: usize) -> Map<String, Value> {
    let mut out = Map::new();
    if depth >= 3 {
        return out;
    }
    for (k, v) in map {
        let low = k.to_ascii_lowercase();
        if low.contains("url")
            || low.contains("host")
            || low == "ip"
            || low.ends_with("_ip")
            || low.contains("ip_address")
            || low.contains("ip_addr")
            || low.contains("path")
            || low.contains("dir")
            || low.contains("key")
            || low.contains("token")
            || low.contains("secret")
            || low.contains("prompt")
            || low.contains("completion")
            || low.contains("message")
            || low.contains("content")
        {
            continue;
        }
        let clean_v = match v {
            Value::Null | Value::Bool(_) => v.clone(),
            Value::Number(n) => {
                if n.as_f64().is_some_and(f64::is_finite) {
                    v.clone()
                } else {
                    continue;
                }
            }
            Value::String(s) => Value::String(sanitize_short_text(s, 160)),
            Value::Array(arr) => Value::Array(
                arr.iter()
                    .take(16)
                    .filter_map(|item| match item {
                        Value::String(s) => Some(Value::String(sanitize_short_text(s, 80))),
                        Value::Number(n) if n.as_f64().is_some_and(f64::is_finite) => {
                            Some(item.clone())
                        }
                        Value::Bool(_) => Some(item.clone()),
                        _ => None,
                    })
                    .collect(),
            ),
            Value::Object(sub) => Value::Object(sanitize_extras_map(sub, depth + 1)),
        };
        out.insert(sanitize_identifier(k, 48), clean_v);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bench::export::to_portable_json;

    #[test]
    fn rejects_oversized_negative_and_malformed_imports() {
        let huge = vec![b' '; MAX_IMPORT_BYTES + 16];
        assert!(matches!(
            parse_import_bytes(&huge),
            Err(ImportError::TooLarge(_))
        ));

        assert!(matches!(
            parse_import_bytes(b"{not json"),
            Err(ImportError::Invalid(_))
        ));

        // Negative throughput rejected
        let neg = json!({
            "schema_version": "ghnt_bench_v1",
            "model": "qwen3-32b",
            "suite_id": "standard",
            "points": [{ "label": "pp512", "target_depth": 512, "tg_tps": -12.5 }]
        });
        assert!(matches!(
            parse_import_bytes(neg.to_string().as_bytes()),
            Err(ImportError::Invalid(_))
        ));

        // Out-of-bounds cache_hit_pct (>100) rejected
        let bad_pct = json!({
            "schema_version": "ghnt_bench_v1",
            "model": "qwen3-32b",
            "suite_id": "standard",
            "points": [{ "label": "pp512", "target_depth": 512, "tg_tps": 80.0, "cache_hit_pct": 140.0 }]
        });
        assert!(matches!(
            parse_import_bytes(bad_pct.to_string().as_bytes()),
            Err(ImportError::Invalid(_))
        ));
    }

    #[test]
    fn strips_hostnames_paths_ips_and_sensitive_extras_on_import() {
        let dirty = json!({
            "schema_version": "ghnt_bench_v1",
            "id": "attacker-fixed-id",
            "ts": 1798286400,
            "suite_id": "standard",
            "model": "mistral-5-nano-mxfp4",
            "engine": "basalt",
            "hardware": {
                "label": "RTX 5080 16GB http://192.168.1.50:8081 /home/secret/rig",
                "gpus": [{ "name": "NVIDIA GeForce RTX 5080", "vram_bytes": 17179869184_i64 }]
            },
            "notes": "ran on 192.168.1.50 from /home/alice/models/foo.gguf cleanly",
            "extras": {
                "reasoning_mode": "no_think",
                "target_url": "http://10.0.0.5:8080",
                "hostname": "secret-host",
                "db_path": "/home/alice/ghnt.db",
                "prompt": "never store prompts",
                "metadata": {
                    "backend": "CUDA",
                    "pipeline_parallel": 2,
                    "ip_address": "10.1.2.3"
                }
            },
            "points": [
                {
                    "seq": 0,
                    "label": "pp512",
                    "target_depth": 512,
                    "prompt_depth": 518,
                    "gen_tokens": 256,
                    "cold_vs_warm": "cold",
                    "reps": 3,
                    "pp_tps": 2400.0,
                    "tg_tps": 88.5,
                    "ttft_ms": 215
                }
            ]
        });

        let parsed = parse_import_bytes(dirty.to_string().as_bytes()).expect("valid import");
        assert_eq!(parsed.format, "ghnt_bench_v1");
        assert_eq!(parsed.runs.len(), 1);
        let r = &parsed.runs[0];
        assert_eq!(r.run.source, "imported_json");
        assert_ne!(r.run.id, "attacker-fixed-id");
        assert!(r.run.import_hash.is_some());

        let exported = to_portable_json(r).to_string();
        assert!(!exported.contains("192.168.1.50"));
        assert!(!exported.contains("/home/secret"));
        assert!(!exported.contains("/home/alice"));
        assert!(!exported.contains("secret-host"));
        assert!(!exported.contains("never store prompts"));
        assert!(r.run.notes.contains("cleanly"));
        assert_eq!(r.run.extras["reasoning_mode"], "no_think");
        // `pipeline_parallel` must survive sanitization (regression: the old
        // substring "ip" filter silently dropped it); real IP keys are still stripped.
        assert_eq!(r.run.extras["metadata"]["pipeline_parallel"], 2);
        assert_eq!(r.run.extras["metadata"]["backend"], "CUDA");
        assert!(r.run.extras["metadata"].get("ip_address").is_none());
    }

    #[test]
    fn parses_llama_bench_json_and_strips_model_path() {
        let llama_bench = json!([
            {
                "build_commit": "abcdef1234567890",
                "build_number": 5120,
                "cpu_info": "AMD Ryzen 9 9950X",
                "gpu_info": "NVIDIA GeForce RTX 5080",
                "backends": "CUDA",
                "model_filename": "/home/alice/models/Qwen3-32B-Q4_K_M.gguf",
                "model_type": "qwen3 32B Q4_K_M",
                "type_k": "q8_0",
                "type_v": "q4_0",
                "flash_attn": 1,
                "n_batch": 2048,
                "n_ubatch": 512,
                "n_gpu_layers": 99,
                "split_mode": "layer",
                "model_n_params": 32000000000_i64,
                "model_size": 20000000000_i64,
                "n_prompt": 512,
                "n_gen": 0,
                "avg_ts": 1950.4,
                "stddev_ts": 22.1,
                "samples_ts": [1940.0, 1960.8]
            },
            {
                "build_commit": "abcdef1234567890",
                "build_number": 5120,
                "cpu_info": "AMD Ryzen 9 9950X",
                "gpu_info": "NVIDIA GeForce RTX 5080",
                "backends": "CUDA",
                "model_filename": "/home/alice/models/Qwen3-32B-Q4_K_M.gguf",
                "model_type": "qwen3 32B Q4_K_M",
                "type_k": "q8_0",
                "type_v": "q4_0",
                "flash_attn": 1,
                "n_batch": 2048,
                "n_ubatch": 512,
                "n_gpu_layers": 99,
                "split_mode": "layer",
                "model_n_params": 32000000000_i64,
                "model_size": 20000000000_i64,
                "n_prompt": 0,
                "n_gen": 128,
                "avg_ts": 74.6,
                "stddev_ts": 0.9,
                "samples_ts": [74.0, 75.2]
            }
        ]);

        let parsed =
            parse_import_bytes(llama_bench.to_string().as_bytes()).expect("llama-bench ok");
        assert_eq!(parsed.format, "llama_bench_json");
        assert_eq!(parsed.runs.len(), 1);
        let d = &parsed.runs[0];
        assert_eq!(d.run.suite_id, SUITE_LLAMA_BENCH_ID);
        assert_eq!(d.run.engine, "llamacpp");
        assert_eq!(d.run.engine_version, "b5120");
        assert_eq!(d.run.model, "Qwen3-32B-Q4_K_M");
        assert_eq!(d.run.quant, "Q4_K_M");
        assert_eq!(d.run.kv_quant, "q8_0");
        assert_eq!(d.run.flash_attn, Some(true));
        assert!(!d.run.model.contains("/home/alice"));
        assert_eq!(d.points.len(), 1);
        assert_eq!(d.points[0].label, "pp512/tg128");
        assert!((d.run.pp_tps.unwrap() - 1950.4).abs() < 0.01);
        assert!((d.run.tg_tps.unwrap() - 74.6).abs() < 0.01);
        let meta = &d.run.extras["metadata"];
        assert_eq!(meta["backend"], json!("CUDA"));
        assert_eq!(meta["kv_quant_v"], json!("q4_0"));
        assert_eq!(meta["n_batch"], json!(2048));
        assert_eq!(meta["n_ubatch"], json!(512));
        assert_eq!(meta["n_gpu_layers"], json!(99));
        assert_eq!(meta["split_mode"], json!("layer"));
        assert_eq!(meta["params_total"], json!(32_000_000_000i64));
        assert_eq!(meta["model_size_bytes"], json!(20_000_000_000i64));
    }

    #[test]
    fn llama_bench_groups_distinct_batch_configs_separately() {
        let entry = |n_batch: i64| {
            json!({
                "build_number": 5120,
                "model_filename": "Qwen3-32B-Q4_K_M.gguf",
                "model_type": "qwen3 32B Q4_K_M",
                "type_k": "q8_0",
                "n_batch": n_batch,
                "n_prompt": 0,
                "n_gen": 128,
                "avg_ts": 74.6
            })
        };
        let parsed = parse_import_bytes(
            json!([entry(2048), entry(2048), entry(4096)])
                .to_string()
                .as_bytes(),
        )
        .expect("llama-bench ok");
        // Two distinct n_batch configs -> two runs, not one merged group.
        assert_eq!(parsed.runs.len(), 2);
        let batches: Vec<i64> = parsed
            .runs
            .iter()
            .map(|r| r.run.extras["metadata"]["n_batch"].as_i64().unwrap())
            .collect();
        assert!(batches.contains(&2048));
        assert!(batches.contains(&4096));
    }
}
