//! CLI-only isolated coding-harness benchmark runner (`ghnt bench harness`).
//!
//! Security & privacy invariants:
//! - Strictly CLI-only (NEVER exposed via HTTP API).
//! - Runs the chosen harness CLI inside a fresh isolated temporary directory cleaned up on exit.
//! - Routes harness traffic through an ephemeral loopback proxy (`127.0.0.1:0`) collecting ONLY
//!   timing/token metadata (`RequestRecord`) in memory — ZERO prompt or completion text is ever
//!   written to disk or SQLite, and benchmark turns never pollute the regular `requests` table.

use crate::adapters::hardware::HardwareProber;
use crate::bench::client::validate_and_resolve_target;
use crate::bench::{
    current_hardware_identity, BenchPoint, BenchRun, BenchRunDetail, BENCH_SCHEMA_VERSION,
    SUITE_HARNESS_CLI_ID,
};
use crate::config::{GhntConfig, ProxyConfig};
use crate::models::RequestRecord;
use crate::proxy::build_proxy_router;
use crate::store::UsageStore;
use chrono::Utc;
use serde::Serialize;
use serde_json::json;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::net::TcpListener;
use tokio::sync::watch;
use uuid::Uuid;

pub const DEFAULT_TASK_ID: &str = "fix-math";
pub const DEFAULT_TASK_PROMPT: &str =
    "Fix the off-by-one bug in calc.py so that `python3 -m unittest test_calc.py` passes. Keep your final reply to one sentence.";

#[derive(Debug, Clone)]
pub struct HarnessBenchOptions {
    /// Harness preset (`opencode`, `vibe`, `claude`, `hermes`, `custom`)
    pub harness: String,
    /// Optional explicit command argv (overrides preset binary/args; required for `custom`)
    pub exec_argv: Vec<String>,
    /// Upstream OpenAI-compatible runtime name or loopback URL
    pub upstream: String,
    /// Optional model identifier
    pub model: Option<String>,
    /// Optional engine display override
    pub engine: Option<String>,
    pub engine_version: Option<String>,
    pub quant: Option<String>,
    pub kv_quant: Option<String>,
    pub context_len: Option<i64>,
    pub notes: Option<String>,
    /// Optional custom task prompt (defaults to built-in `fix-math` fixture prompt)
    pub prompt: Option<String>,
    /// Hard wall-clock timeout in seconds (clamped 10..=900)
    pub timeout_s: u64,
    /// Optional env var holding upstream Bearer API key (never persisted)
    pub upstream_api_key_env: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct HarnessDryRunPlan {
    pub dry_run: bool,
    pub harness: String,
    pub task: String,
    pub upstream: String,
    pub model: Option<String>,
    pub proxy_bind: String,
    pub workdir_template: String,
    pub command: Vec<String>,
    pub env_keys: Vec<String>,
    pub timeout_s: u64,
}

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn create() -> Result<Self, String> {
        let path = std::env::temp_dir().join(format!("ghnt-harness-{}", Uuid::new_v4()));
        fs::create_dir_all(&path)
            .map_err(|e| format!("failed creating isolated tempdir {}: {e}", path.display()))?;
        Ok(Self { path })
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn write_fixture_workspace(dir: &Path) -> Result<(), String> {
    let calc_py = r#"def sum_inclusive(start: int, end: int) -> int:
    """Return the sum of integers from start through end inclusive."""
    total = 0
    for i in range(start, end):  # BUG: off-by-one (excludes end)
        total += i
    return total
"#;
    let test_py = r#"import unittest
from calc import sum_inclusive


class TestCalc(unittest.TestCase):
    def test_basic(self):
        self.assertEqual(sum_inclusive(1, 5), 15)

    def test_single(self):
        self.assertEqual(sum_inclusive(4, 4), 4)


if __name__ == "__main__":
    unittest.main()
"#;
    fs::write(dir.join("calc.py"), calc_py).map_err(|e| format!("write fixture calc.py: {e}"))?;
    fs::write(dir.join("test_calc.py"), test_py)
        .map_err(|e| format!("write fixture test_calc.py: {e}"))?;
    Ok(())
}

/// Resolve the upstream URL from either a configured runtime name or an explicit loopback URL.
pub async fn resolve_upstream_url(cfg: &GhntConfig, raw: &str) -> Result<(String, String), String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        if let Some(rt) = cfg.runtimes.first() {
            return Ok((rt.url.trim_end_matches('/').to_string(), rt.kind.clone()));
        }
        return Err(
            "no --upstream provided and no runtimes configured in ghnt.toml (e.g. --upstream http://127.0.0.1:8081)"
                .to_string(),
        );
    }
    if let Some(rt) = cfg
        .runtimes
        .iter()
        .find(|r| r.name.eq_ignore_ascii_case(trimmed) || r.kind.eq_ignore_ascii_case(trimmed))
    {
        return Ok((rt.url.trim_end_matches('/').to_string(), rt.kind.clone()));
    }
    let validated = validate_and_resolve_target(trimmed, &cfg.bench.allowed_targets).await?;
    Ok((validated.base_url, "openai".to_string()))
}

/// Build the argv vector for a named harness preset or explicit `--exec` override.
pub fn build_harness_argv(
    harness: &str,
    exec_argv: &[String],
    prompt: &str,
    model: Option<&str>,
) -> Result<(String, Vec<String>), String> {
    let name = harness.trim().to_ascii_lowercase();
    if name.is_empty() {
        return Err("--cmd harness name cannot be empty".to_string());
    }
    if !exec_argv.is_empty() {
        let mut argv = exec_argv.to_vec();
        // Allow `{prompt}` placeholder substitution in custom argv without shell interpolation
        for arg in &mut argv {
            if arg == "{prompt}" {
                *arg = prompt.to_string();
            }
        }
        return Ok((name, argv));
    }

    let argv = match name.as_str() {
        "opencode" => {
            let mut v = vec!["opencode".to_string(), "run".to_string()];
            if let Some(m) = model.filter(|s| !s.trim().is_empty()) {
                v.push("-m".to_string());
                v.push(m.trim().to_string());
            }
            v.push(prompt.to_string());
            v
        }
        "vibe" => vec![
            "vibe".to_string(),
            "--trust".to_string(),
            "-p".to_string(),
            prompt.to_string(),
        ],
        "claude" => vec!["claude".to_string(), "-p".to_string(), prompt.to_string()],
        "hermes" => vec![
            "hermes".to_string(),
            "chat".to_string(),
            "-q".to_string(),
            prompt.to_string(),
        ],
        other => {
            return Err(format!(
                "unknown harness preset '{other}'; use opencode|vibe|claude|hermes or pass -- <command...>"
            ));
        }
    };
    Ok((name, argv))
}

pub async fn build_dry_run_plan(
    cfg: &GhntConfig,
    opts: &HarnessBenchOptions,
) -> Result<HarnessDryRunPlan, String> {
    let (upstream, _engine) = resolve_upstream_url(cfg, &opts.upstream).await?;
    // Enforce SSRF validation on resolved URL too
    let _ = validate_and_resolve_target(&upstream, &cfg.bench.allowed_targets).await?;
    let prompt = opts
        .prompt
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(DEFAULT_TASK_PROMPT);
    let (harness, command) = build_harness_argv(
        &opts.harness,
        &opts.exec_argv,
        prompt,
        opts.model.as_deref(),
    )?;
    let timeout_s = opts.timeout_s.clamp(10, 900);
    Ok(HarnessDryRunPlan {
        dry_run: true,
        harness,
        task: DEFAULT_TASK_ID.to_string(),
        upstream,
        model: opts.model.clone(),
        proxy_bind: "http://127.0.0.1:<ephemeral>/v1".to_string(),
        workdir_template: format!("{}/ghnt-harness-<uuid>", std::env::temp_dir().display()),
        command,
        env_keys: vec![
            "OPENAI_BASE_URL".into(),
            "OPENAI_API_BASE".into(),
            "OPENAI_API_KEY".into(),
            "ANTHROPIC_BASE_URL".into(),
            "MISTRAL_API_KEY".into(),
            "GHNT_BENCH_PROXY_URL".into(),
            "GHNT_BENCH_MODEL".into(),
        ],
        timeout_s,
    })
}

/// Run the harness CLI inside an isolated tempdir through an ephemeral loopback proxy and persist
/// ONLY the resulting aggregated benchmark metadata into SQLite (`bench_runs` + `bench_points`).
pub async fn run_harness_benchmark(
    cfg: &GhntConfig,
    store: &UsageStore,
    opts: &HarnessBenchOptions,
) -> Result<BenchRunDetail, String> {
    let (upstream, detected_engine) = resolve_upstream_url(cfg, &opts.upstream).await?;
    let _ = validate_and_resolve_target(&upstream, &cfg.bench.allowed_targets).await?;
    let engine = opts
        .engine
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&detected_engine)
        .to_string();

    let prompt = opts
        .prompt
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(DEFAULT_TASK_PROMPT);
    let (harness_name, argv) = build_harness_argv(
        &opts.harness,
        &opts.exec_argv,
        prompt,
        opts.model.as_deref(),
    )?;

    let timeout_s = opts.timeout_s.clamp(10, 900);
    let workdir = TempDirGuard::create()?;
    write_fixture_workspace(workdir.path())?;

    // Collect proxy metadata in-memory only (zero prompts/completions, zero writes to `requests`)
    let collected: Arc<Mutex<Vec<RequestRecord>>> = Arc::new(Mutex::new(Vec::new()));
    let collected_cb = collected.clone();

    let proxy_cfg = ProxyConfig {
        enabled: true,
        host: "127.0.0.1".to_string(),
        port: 0,
        upstream: upstream.clone(),
        default_client: harness_name.clone(),
        engine_label: engine.clone(),
        upstream_api_key_env: opts.upstream_api_key_env.clone(),
        timeout_s: timeout_s as f64,
        ..Default::default()
    };
    let router = build_proxy_router(
        &proxy_cfg,
        Arc::new(move |rec| {
            if let Ok(mut guard) = collected_cb.lock() {
                guard.push(rec);
            }
        }),
    )?;

    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|e| format!("bind ephemeral loopback proxy: {e}"))?;
    let proxy_addr = listener
        .local_addr()
        .map_err(|e| format!("proxy local_addr: {e}"))?;
    let proxy_root = format!("http://127.0.0.1:{}", proxy_addr.port());
    let proxy_v1 = format!("{proxy_root}/v1");

    let (shut_tx, mut shut_rx) = watch::channel(false);
    let proxy_task = tokio::spawn(async move {
        let sig = async move {
            while !*shut_rx.borrow() {
                if shut_rx.changed().await.is_err() {
                    break;
                }
            }
        };
        let _ = axum::serve(listener, router)
            .with_graceful_shutdown(sig)
            .await;
    });

    // Background 250ms hardware sampler
    let prober = Arc::new(HardwareProber::new(&cfg.hardware));
    let hw_samples: Arc<Mutex<Vec<crate::models::HardwareSnapshot>>> =
        Arc::new(Mutex::new(Vec::new()));
    let hw_prober = prober.clone();
    let hw_sink = hw_samples.clone();
    let mut hw_shut = shut_tx.subscribe();
    let hw_task = tokio::spawn(async move {
        loop {
            if *hw_shut.borrow() {
                break;
            }
            let p = hw_prober.clone();
            if let Ok(snap) = tokio::task::spawn_blocking(move || p.probe()).await {
                if snap.has_any() {
                    if let Ok(mut g) = hw_sink.lock() {
                        g.push(snap);
                    }
                }
            }
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_millis(250)) => {}
                _ = hw_shut.changed() => {
                    if *hw_shut.borrow() {
                        break;
                    }
                }
            }
        }
    });

    let started = Instant::now();
    let wd_path = workdir.path().to_path_buf();
    let argv_run = argv.clone();
    let proxy_v1_env = proxy_v1.clone();
    let proxy_root_env = proxy_root.clone();
    let model_env = opts.model.clone();
    let deadline = Duration::from_secs(timeout_s);

    let proc_res = tokio::task::spawn_blocking(move || -> Result<(Option<i32>, bool), String> {
        let mut cmd = Command::new(&argv_run[0]);
        cmd.args(&argv_run[1..])
            .current_dir(&wd_path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .env("OPENAI_BASE_URL", &proxy_v1_env)
            .env("OPENAI_API_BASE", &proxy_v1_env)
            .env("OPENAI_API_KEY", "ghnt-bench-ephemeral")
            .env("ANTHROPIC_BASE_URL", &proxy_root_env)
            .env("MISTRAL_API_KEY", "ghnt-bench-ephemeral")
            .env("GHNT_BENCH_PROXY_URL", &proxy_v1_env);
        if let Some(ref m) = model_env {
            if !m.trim().is_empty() {
                cmd.env("GHNT_BENCH_MODEL", m.trim());
            }
        }
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("failed to launch harness '{}': {e}", argv_run[0]))?;
        let t0 = Instant::now();
        loop {
            match child.try_wait() {
                Ok(Some(status)) => return Ok((status.code(), false)),
                Ok(None) => {
                    if t0.elapsed() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Ok((None, true));
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(e) => return Err(format!("harness process error: {e}")),
            }
        }
    })
    .await;

    let (exit_code, timed_out) = match proc_res {
        Ok(Ok(res)) => res,
        Ok(Err(e)) => {
            let _ = shut_tx.send(true);
            let _ = proxy_task.await;
            let _ = hw_task.await;
            return Err(e);
        }
        Err(e) => {
            let _ = shut_tx.send(true);
            let _ = proxy_task.await;
            let _ = hw_task.await;
            return Err(format!("harness task join error: {e}"));
        }
    };

    let wall_ms = started.elapsed().as_millis() as i64;
    let _ = shut_tx.send(true);
    let _ = proxy_task.await;
    let _ = hw_task.await;

    let records = collected.lock().map(|g| g.clone()).unwrap_or_default();
    if records.is_empty() {
        return Err(format!(
            "harness '{}' produced zero LLM requests through the ephemeral proxy ({proxy_v1}); verify it honors OPENAI_BASE_URL / ANTHROPIC_BASE_URL",
            harness_name
        ));
    }

    let timed: Vec<&RequestRecord> = records
        .iter()
        .filter(|r| r.decode_x10.is_some() || r.ttft_ms.is_some())
        .collect();
    if timed.is_empty() {
        return Err(
            "harness requests completed without measurable decode or TTFT timings".to_string(),
        );
    }

    let snaps = hw_samples.lock().map(|g| g.clone()).unwrap_or_default();
    let peak_vram_bytes = snaps.iter().filter_map(|s| s.vram_used).max();
    let peak_ram_bytes = snaps.iter().filter_map(|s| s.ram_used).max();
    let peak_temp_c = snaps.iter().filter_map(|s| s.gpu_temp).max();
    let power_vals: Vec<f64> = snaps
        .iter()
        .filter_map(|s| s.gpu_power)
        .filter(|w| *w > 0.0)
        .collect();
    let avg_power_w = if power_vals.is_empty() {
        None
    } else {
        Some(((power_vals.iter().sum::<f64>() / power_vals.len() as f64) * 10.0).round() / 10.0)
    };

    let last_hw = snaps.last().cloned().or_else(|| {
        let s = prober.probe();
        if s.has_any() {
            Some(s)
        } else {
            None
        }
    });
    let host = prober.host_info();
    let (hw_fp, hw_label, gpus, cpu_model, ram_total_bytes, os_arch) =
        current_hardware_identity(last_hw.as_ref(), &host);

    // Dominant model observed across turns (or CLI override)
    let mut model_counts: BTreeMap<String, usize> = BTreeMap::new();
    for r in &records {
        if !r.model.is_empty() {
            *model_counts.entry(r.model.clone()).or_insert(0) += 1;
        }
    }
    let observed_model = model_counts
        .into_iter()
        .max_by_key(|(_, c)| *c)
        .map(|(m, _)| m)
        .unwrap_or_else(|| "unknown".to_string());
    let model = opts
        .model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or(observed_model);

    // Group turns by depth band (matching session capture buckets)
    let mut by_band: BTreeMap<i64, Vec<&RequestRecord>> = BTreeMap::new();
    for r in &timed {
        let band = depth_band(r.input_tokens);
        by_band.entry(band).or_default().push(r);
    }

    let mut points = Vec::new();
    for (seq, (band, group)) in by_band.into_iter().enumerate() {
        let mut decs: Vec<f64> = group
            .iter()
            .filter_map(|r| r.decode_x10.filter(|&d| d > 0).map(|d| d as f64 / 10.0))
            .collect();
        let mut pps: Vec<f64> = group
            .iter()
            .filter_map(|r| {
                let fresh = (r.input_tokens - r.cached_tokens).max(0);
                let ttft = r.ttft_ms?;
                if fresh > 0 && ttft > 0 {
                    Some(fresh as f64 / (ttft as f64 / 1000.0))
                } else {
                    None
                }
            })
            .collect();
        let mut ttfts: Vec<f64> = group
            .iter()
            .filter_map(|r| r.ttft_ms.filter(|&t| t >= 0).map(|t| t as f64))
            .collect();
        let mut ttfas: Vec<f64> = group
            .iter()
            .filter_map(|r| r.ttfa_ms.filter(|&t| t >= 0).map(|t| t as f64))
            .collect();
        let inp_sum: i64 = group.iter().map(|r| r.input_tokens.max(0)).sum();
        let cached_sum: i64 = group.iter().map(|r| r.cached_tokens.max(0)).sum();
        let avg_prompt = (inp_sum as f64 / group.len() as f64).round() as i64;
        let avg_gen = (group.iter().map(|r| r.output_tokens.max(0)).sum::<i64>() as f64
            / group.len() as f64)
            .round() as i64;
        let cache_pct = if inp_sum > 0 {
            Some(((cached_sum as f64 / inp_sum as f64) * 1000.0).round() / 10.0)
        } else {
            None
        };
        let tg = median(&mut decs).map(|v| (v * 10.0).round() / 10.0);
        let pp = median(&mut pps).map(|v| v.round());
        let tpw = match (tg, avg_power_w) {
            (Some(t), Some(w)) if w > 1.0 => Some(((t / w) * 100.0).round() / 100.0),
            _ => None,
        };
        points.push(BenchPoint {
            seq: seq as i64,
            label: format!("~{}K ({}t)", (band / 1024).max(1), group.len()),
            target_depth: band,
            prompt_depth: avg_prompt,
            gen_tokens: avg_gen,
            cold_vs_warm: if cache_pct.unwrap_or(0.0) >= 25.0 {
                "warm".to_string()
            } else {
                "cold".to_string()
            },
            reps: group.len() as i64,
            pp_tps: pp,
            pp_stddev: None,
            tg_tps: tg,
            tg_stddev: None,
            ttft_ms: median(&mut ttfts).map(|v| v.round() as i64),
            ttfa_ms: median(&mut ttfas).map(|v| v.round() as i64),
            cache_hit_pct: cache_pct,
            peak_vram_bytes,
            avg_power_w,
            tok_per_watt: tpw,
            duration_ms: Some(
                group
                    .iter()
                    .filter_map(|r| r.duration_ms.filter(|&d| d > 0))
                    .sum(),
            ),
            finish: "stop".to_string(),
            extras: json!({ "turns": group.len() }),
        });
    }

    let mut all_decs: Vec<f64> = timed
        .iter()
        .filter_map(|r| r.decode_x10.filter(|&d| d > 0).map(|d| d as f64 / 10.0))
        .collect();
    let mut all_pps: Vec<f64> = timed
        .iter()
        .filter_map(|r| {
            let fresh = (r.input_tokens - r.cached_tokens).max(0);
            let ttft = r.ttft_ms?;
            if fresh > 0 && ttft > 0 {
                Some(fresh as f64 / (ttft as f64 / 1000.0))
            } else {
                None
            }
        })
        .collect();
    let mut all_ttfts: Vec<f64> = timed
        .iter()
        .filter_map(|r| r.ttft_ms.filter(|&t| t >= 0).map(|t| t as f64))
        .collect();
    let mut all_ttfas: Vec<f64> = timed
        .iter()
        .filter_map(|r| r.ttfa_ms.filter(|&t| t >= 0).map(|t| t as f64))
        .collect();

    let total_inp: i64 = records.iter().map(|r| r.input_tokens.max(0)).sum();
    let total_out: i64 = records.iter().map(|r| r.output_tokens.max(0)).sum();
    let total_cached: i64 = records.iter().map(|r| r.cached_tokens.max(0)).sum();
    let overall_cache = if total_inp > 0 {
        Some(((total_cached as f64 / total_inp as f64) * 1000.0).round() / 10.0)
    } else {
        None
    };

    let tg_tps = median(&mut all_decs).map(|v| (v * 10.0).round() / 10.0);
    let pp_tps = median(&mut all_pps).map(|v| v.round());
    let tok_per_watt = match (tg_tps, avg_power_w) {
        (Some(t), Some(w)) if w > 1.0 => Some(((t / w) * 100.0).round() / 100.0),
        _ => None,
    };

    let detail = BenchRunDetail {
        run: BenchRun {
            id: Uuid::new_v4().to_string(),
            schema_version: BENCH_SCHEMA_VERSION.to_string(),
            ts: Utc::now().timestamp(),
            status: "completed".to_string(),
            source: "harness_cli".to_string(),
            timing_source: "proxy_sse".to_string(),
            suite_id: SUITE_HARNESS_CLI_ID.to_string(),
            suite_version: 1,
            import_hash: None,
            model,
            quant: opts.quant.clone().unwrap_or_default().trim().to_string(),
            kv_quant: opts.kv_quant.clone().unwrap_or_default().trim().to_string(),
            flash_attn: None,
            context_len: opts.context_len.filter(|&v| v > 0),
            engine,
            engine_version: opts
                .engine_version
                .clone()
                .unwrap_or_default()
                .trim()
                .to_string(),
            speculative_mode: String::new(),
            harness: harness_name,
            session_key: String::new(),
            hardware_fingerprint: hw_fp,
            hardware_label: hw_label,
            gpus,
            cpu_model,
            ram_total_bytes,
            os_arch,
            pp_tps,
            pp_stddev: None,
            tg_tps,
            tg_stddev: None,
            ttft_ms: median(&mut all_ttfts).map(|v| v.round() as i64),
            ttfa_ms: median(&mut all_ttfas).map(|v| v.round() as i64),
            cache_hit_pct: overall_cache,
            warm_ttft_ms: None,
            peak_vram_bytes,
            peak_ram_bytes,
            peak_temp_c,
            avg_power_w,
            tok_per_watt,
            duration_ms: Some(wall_ms),
            notes: opts.notes.clone().unwrap_or_default().trim().to_string(),
            tags: vec![DEFAULT_TASK_ID.to_string()],
            extras: json!({
                "task": DEFAULT_TASK_ID,
                "exit_code": exit_code,
                "timed_out": timed_out,
                "total_turns": records.len(),
                "timed_turns": timed.len(),
                "total_input_tokens": total_inp,
                "total_output_tokens": total_out,
                "total_cached_tokens": total_cached,
            }),
        },
        points,
    };

    store.insert_bench_run(&detail)?;
    Ok(detail)
}

fn depth_band(tokens: i64) -> i64 {
    for b in [512, 2048, 4096, 8192, 16384, 32768, 65536, 131072] {
        if tokens <= b {
            return b;
        }
    }
    262_144
}

fn median(vals: &mut [f64]) -> Option<f64> {
    if vals.is_empty() {
        return None;
    }
    vals.sort_by(|a, b| a.total_cmp(b));
    let mid = vals.len() / 2;
    if vals.len().is_multiple_of(2) {
        Some((vals[mid - 1] + vals[mid]) / 2.0)
    } else {
        Some(vals[mid])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        body::Body,
        http::{header, StatusCode},
        response::Response,
        routing::post,
        Router,
    };

    #[tokio::test]
    async fn dry_run_builds_isolated_plan_without_executing_or_writing_db() {
        let cfg = GhntConfig::default();
        let opts = HarnessBenchOptions {
            harness: "vibe".to_string(),
            exec_argv: Vec::new(),
            upstream: "http://127.0.0.1:8081".to_string(),
            model: Some("mistral-5-nano-mxfp4".to_string()),
            engine: None,
            engine_version: None,
            quant: None,
            kv_quant: None,
            context_len: None,
            notes: None,
            prompt: None,
            timeout_s: 120,
            upstream_api_key_env: String::new(),
        };
        let plan = build_dry_run_plan(&cfg, &opts).await.expect("dry run plan");
        assert!(plan.dry_run);
        assert_eq!(plan.harness, "vibe");
        assert_eq!(plan.command[0], "vibe");
        assert_eq!(plan.upstream, "http://127.0.0.1:8081");
        assert!(plan.env_keys.contains(&"OPENAI_BASE_URL".to_string()));
    }

    #[tokio::test]
    async fn stub_harness_runs_through_ephemeral_proxy_and_stores_zero_prompts_in_sqlite() {
        // 1. Tiny mock OpenAI SSE upstream on 127.0.0.1:0
        let mock_app = Router::new().route(
            "/v1/chat/completions",
            post(|| async move {
                let sse = concat!(
                    "data: {\"id\":\"c1\",\"model\":\"stub-local-32b\",\"choices\":[{\"delta\":{\"reasoning_content\":\"SECRET_THINK_77\"}}]}\n\n",
                    "data: {\"id\":\"c1\",\"model\":\"stub-local-32b\",\"choices\":[{\"delta\":{\"content\":\"SECRET_REPLY_SENTINEL_8822\"}}]}\n\n",
                    "data: {\"id\":\"c1\",\"model\":\"stub-local-32b\",\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":1024,\"completion_tokens\":32,\"prompt_tokens_details\":{\"cached_tokens\":512}}}\n\n",
                    "data: [DONE]\n\n"
                );
                Response::builder()
                    .status(StatusCode::OK)
                    .header(header::CONTENT_TYPE, "text/event-stream")
                    .body(Body::from(sse))
                    .unwrap()
            }),
        );
        let up_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let up_port = up_listener.local_addr().unwrap().port();
        let up_handle = tokio::spawn(async move {
            let _ = axum::serve(up_listener, mock_app).await;
        });

        // 2. Temp SQLite store on disk so we can scan raw bytes/rows for zero prompt persistence
        let db_dir = TempDirGuard::create().unwrap();
        let db_path = db_dir.path().join("bench-harness-test.db");
        let mut cfg = GhntConfig {
            db_path: Some(db_path.clone()),
            ..Default::default()
        };
        cfg.hardware.enabled = false;
        let store = UsageStore::open(&cfg, false).unwrap();

        // 3. Stub harness command (python3 one-liner sending a sentinel prompt to OPENAI_BASE_URL)
        let py_stub = r#"import json, os, urllib.request
url = os.environ["OPENAI_BASE_URL"] + "/chat/completions"
body = json.dumps({
    "model": "stub-local-32b",
    "stream": True,
    "messages": [{"role": "user", "content": "SECRET_PROMPT_SENTINEL_9911"}],
}).encode()
req = urllib.request.Request(url, data=body, headers={"Content-Type": "application/json", "Authorization": "Bearer x"})
with urllib.request.urlopen(req, timeout=10) as resp:
    _ = resp.read()
"#;

        let opts = HarnessBenchOptions {
            harness: "opencode".to_string(),
            exec_argv: vec!["python3".into(), "-c".into(), py_stub.into()],
            upstream: format!("http://127.0.0.1:{up_port}"),
            model: Some("stub-local-32b".to_string()),
            engine: Some("basalt".to_string()),
            engine_version: None,
            quant: Some("Q4_K_M".to_string()),
            kv_quant: Some("fp8".to_string()),
            context_len: Some(32768),
            notes: Some("stub harness e2e".to_string()),
            prompt: None,
            timeout_s: 30,
            upstream_api_key_env: String::new(),
        };

        let detail = run_harness_benchmark(&cfg, &store, &opts)
            .await
            .expect("stub harness run succeeded");
        up_handle.abort();

        assert_eq!(detail.run.suite_id, SUITE_HARNESS_CLI_ID);
        assert_eq!(detail.run.source, "harness_cli");
        assert_eq!(detail.run.timing_source, "proxy_sse");
        assert_eq!(detail.run.harness, "opencode");
        assert_eq!(detail.run.model, "stub-local-32b");
        assert!(detail.run.ttft_ms.is_some());
        assert!(detail.run.cache_hit_pct.unwrap_or(0.0) >= 49.0);
        assert_eq!(detail.points.len(), 1);

        // Verify regular `requests` table was NOT polluted and zero prompt/reply text exists in SQLite
        assert_eq!(store.total_records(), 0);
        let raw_db = fs::read(&db_path).unwrap();
        let raw_text = String::from_utf8_lossy(&raw_db);
        assert!(!raw_text.contains("SECRET_PROMPT_SENTINEL_9911"));
        assert!(!raw_text.contains("SECRET_REPLY_SENTINEL_8822"));
        assert!(!raw_text.contains("SECRET_THINK_77"));
    }
}
