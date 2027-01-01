//! Single-flight async benchmark coordinator, 250ms phase-tagged hardware sampler,
//! cancellation lifecycle, and offline demo runner.

use crate::adapters::hardware::HardwareProber;
use crate::adapters::RuntimeCoordinator;
use crate::bench::client::{
    build_pinned_client, execute_sse_request, probe_v1_models, validate_and_resolve_target,
    BenchClientError, SseMeasurement, SseRequestParams,
};
use crate::bench::prompts::{
    assemble_agent_turn, assemble_agent_turn_messages, assemble_prompt_messages,
    assemble_side_request, cold_nonce_tag, generate_agent_prefix_body, generate_synthetic_body,
    wrapper_char_len, PromptCalibrator,
};
use crate::bench::{
    current_hardware_identity, find_suite, BenchGpuInfo, BenchPoint, BenchPointSpec,
    BenchProgressEvent, BenchRun, BenchRunDetail, BenchRunRequest, BenchStatus, BenchSuiteDef,
    BenchTargetInfo, BenchTargetModel, BENCH_SCHEMA_VERSION, MAX_DEPTH, MAX_REPS,
    SUITE_AGENT_CACHE_ID, SUITE_CONTEXT_SWEEP_ID,
};
use crate::models::{ActiveModel, LiveRuntime};
use crate::store::UsageStore;
use chrono::Utc;
use futures_util::future::join_all;
use serde_json::json;
use std::collections::HashSet;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{broadcast, watch, OwnedSemaphorePermit, Semaphore};
use uuid::Uuid;

const PHASE_IDLE: u8 = 0;
const PHASE_PREFILL: u8 = 1;
const PHASE_DECODE: u8 = 2;

#[derive(Debug, Clone)]
pub struct BenchPolicy {
    pub allowed_targets: Vec<String>,
    pub max_run_duration_s: u64,
    pub demo: bool,
}

impl Default for BenchPolicy {
    fn default() -> Self {
        Self {
            allowed_targets: Vec::new(),
            max_run_duration_s: 900,
            demo: false,
        }
    }
}

#[derive(Debug)]
pub enum BenchStartError {
    BadRequest(String),
    Busy(Box<BenchStatus>),
    Internal(String),
}

#[derive(Debug, Clone)]
pub struct BenchStartAck {
    pub run_id: String,
    pub status: BenchStatus,
}

struct ResolvedRunPlan {
    run_id: String,
    suite: &'static BenchSuiteDef,
    target_url: String,
    pinned: crate::bench::client::ValidatedTarget,
    model: String,
    engine: String,
    engine_version: String,
    quant: String,
    kv_quant: String,
    flash_attn: Option<bool>,
    context_len: Option<i64>,
    kv_capacity: Option<i64>,
    speculative_mode: String,
    reasoning_mode: String,
    reps_override: Option<u32>,
    max_depth_override: Option<usize>,
    notes: String,
    tags: Vec<String>,
    api_key: Option<String>,
    concurrent_traffic: bool,
    engine_explicit: bool,
    engine_version_explicit: bool,
    quant_explicit: bool,
    kv_quant_explicit: bool,
    context_len_explicit: bool,
    // Request overrides + probed adapter metadata persisted into `BenchRun.extras` (issue #2).
    backend: String,
    driver_version: String,
    kv_quant_v: String,
    split_mode: String,
    tensor_parallel: Option<i64>,
    pipeline_parallel: Option<i64>,
    n_batch: Option<i64>,
    n_ubatch: Option<i64>,
    expert_slots: Option<i64>,
    expert_total: Option<i64>,
    ram_experts_mib: Option<i64>,
    params_total: Option<i64>,
    params_active: Option<i64>,
    model_size_bytes: Option<i64>,
    vram_parts: Option<crate::models::VramParts>,
}

/// Engine-native VRAM breakdown (e.g. Basalt) takes precedence; otherwise sum the
/// per-GPU parts across all GPUs rather than only GPU 0.
/// Sums `h.gpus` first because `sync_primary_gpu_fields()` copies `gpus[0]` into
/// `h.vram_parts`, which would otherwise short-circuit the multi-GPU sum.
fn sum_gpu_vram_parts(h: &crate::models::HardwareSnapshot) -> Option<crate::models::VramParts> {
    let mut experts = 0i64;
    let mut kv = 0i64;
    let mut other = 0i64;
    let mut any = false;
    for g in &h.gpus {
        if let Some(p) = &g.vram_parts {
            any = true;
            experts += p.experts;
            kv += p.kv;
            other += p.other;
        }
    }
    if any {
        return Some(crate::models::VramParts { experts, kv, other });
    }
    // Fall back to the top-level snapshot field (single-GPU or engine-native).
    h.vram_parts.clone()
}

impl ResolvedRunPlan {
    fn metadata_refresh_needed(&self) -> bool {
        // Engines whose adapters can report model footprint / offload metadata.
        let footprint_engine = matches!(
            self.engine.as_str(),
            "ollama" | "basalt" | "llama.cpp" | "ik_llama.cpp"
        );
        (!self.engine_explicit && (self.engine.trim().is_empty() || self.engine == "openai-compat"))
            || (!self.engine_version_explicit && self.engine_version.trim().is_empty())
            || (!self.quant_explicit && self.quant.trim().is_empty())
            || (!self.kv_quant_explicit && self.kv_quant.trim().is_empty())
            || (!self.context_len_explicit && self.context_len.is_none())
            || self.kv_capacity.is_none()
            // Post-warmup autoload can reveal footprint/offload metadata that the
            // initial probe missed; re-probe so it is not silently dropped.
            || (footprint_engine
                && (self.params_total.is_none() || self.model_size_bytes.is_none()))
            || (self.engine == "basalt" && (self.expert_slots.is_none() || self.vram_parts.is_none()))
    }

    fn matches_runtime(&self, active: &ActiveModel) -> bool {
        active.model == self.model
    }

    fn backfill_metadata(&mut self, active: &ActiveModel) {
        if !self.engine_explicit
            && (self.engine.trim().is_empty() || self.engine == "openai-compat")
        {
            self.engine = active.engine.clone();
            if !self.engine_version_explicit && active.engine != "ollama" {
                self.engine_version = active.version.trim().to_string();
            }
        }
        if !self.engine_version_explicit
            && self.engine_version.trim().is_empty()
            && active.engine != "ollama"
        {
            self.engine_version = active.version.trim().to_string();
        }
        if !self.quant_explicit && self.quant.trim().is_empty() {
            self.quant = active.quant.trim().to_string();
        }
        if !self.kv_quant_explicit && self.kv_quant.trim().is_empty() {
            self.kv_quant = active.kv.trim().to_string();
        }
        if self.kv_capacity.is_none() {
            self.kv_capacity = active
                .live
                .as_ref()
                .and_then(|live| live.kv_capacity)
                .filter(|&value| value > 0);
        }
        if !self.context_len_explicit && self.context_len.is_none() {
            self.context_len = self
                .kv_capacity
                .or_else(|| active.context.filter(|&value| value > 0));
        }
        // Issue #2: backfill adapter-reported footprint/offload metadata that may
        // only appear after the model autoloads on warmup. Fields explicitly set
        // via request overrides are non-empty and therefore left untouched.
        if self.expert_slots.is_none() {
            self.expert_slots = active.expert_slots;
        }
        if self.expert_total.is_none() {
            self.expert_total = active.expert_total;
        }
        if self.ram_experts_mib.is_none() {
            self.ram_experts_mib = active.ram_experts_mib;
        }
        if self.params_total.is_none() {
            self.params_total = active.params_total;
        }
        if self.params_active.is_none() {
            self.params_active = active.params_active;
        }
        if self.model_size_bytes.is_none() {
            self.model_size_bytes = active.model_size_bytes;
        }
        if self.vram_parts.is_none() {
            self.vram_parts = active.hardware.as_ref().and_then(sum_gpu_vram_parts);
        }
        // Issue #2: backfill backend/driver_version from the active model's
        // hardware snapshot (covers models autoloaded on warmup).
        // Each field has its own guard so explicit overrides on one don't
        // block backfill of the other.
        if let Some(hw) = active.hardware.as_ref() {
            if self.backend.is_empty() {
                if let Some(b) = hw.backend.as_ref() {
                    self.backend = b.clone();
                }
            }
            if self.driver_version.is_empty() {
                if let Some(d) = hw.driver_version.as_ref() {
                    self.driver_version = d.clone();
                }
            }
        }
    }
}

pub struct BenchCoordinator {
    store: Arc<UsageStore>,
    runtime_coord: Option<Arc<RuntimeCoordinator>>,
    hardware: Arc<HardwareProber>,
    policy: BenchPolicy,
    permit: Arc<Semaphore>,
    status_tx: watch::Sender<BenchStatus>,
    progress_tx: broadcast::Sender<BenchProgressEvent>,
    cancel_slot: Arc<Mutex<Option<watch::Sender<bool>>>>,
}

impl BenchCoordinator {
    pub fn new(
        store: Arc<UsageStore>,
        runtime_coord: Option<Arc<RuntimeCoordinator>>,
        hardware: Arc<HardwareProber>,
        policy: BenchPolicy,
    ) -> Self {
        let (status_tx, _) = watch::channel(BenchStatus::default());
        let (progress_tx, _) = broadcast::channel(256);
        Self {
            store,
            runtime_coord,
            hardware,
            policy,
            permit: Arc::new(Semaphore::new(1)),
            status_tx,
            progress_tx,
            cancel_slot: Arc::new(Mutex::new(None)),
        }
    }

    pub fn status(&self) -> BenchStatus {
        self.status_tx.borrow().clone()
    }

    pub fn subscribe_progress(&self) -> broadcast::Receiver<BenchProgressEvent> {
        self.progress_tx.subscribe()
    }

    pub fn request_cancel(&self) -> bool {
        let guard = self.cancel_slot.lock().ok();
        if let Some(Some(tx)) = guard.as_ref().map(|g| g.as_ref()) {
            let _ = tx.send(true);
            let mut st = self.status();
            if st.running {
                st.cancelling = true;
                st.phase = "cancelling".to_string();
                self.status_tx.send_replace(st.clone());
                let _ = self.progress_tx.send(BenchProgressEvent {
                    kind: "phase".to_string(),
                    status: st,
                    message: Some("Cancelling benchmark run...".to_string()),
                    completed_run_id: None,
                    error: None,
                });
            }
            return true;
        }
        false
    }

    /// Return `(fingerprint, label)` for the host running GHNT (or simulated demo rig).
    pub fn current_hardware_pair(&self, latest_rt: Option<&LiveRuntime>) -> (String, String) {
        let (fp, lbl, _, _, _, _) = self.current_hardware_full(latest_rt);
        (fp, lbl)
    }

    pub fn current_hardware_full(
        &self,
        latest_rt: Option<&LiveRuntime>,
    ) -> (String, String, Vec<BenchGpuInfo>, String, i64, String) {
        if self.policy.demo {
            let gpus = vec![
                BenchGpuInfo {
                    name: "NVIDIA GeForce RTX 5080".to_string(),
                    vram_bytes: Some(16 * 1024 * 1024 * 1024),
                },
                BenchGpuInfo {
                    name: "NVIDIA GeForce RTX 4090".to_string(),
                    vram_bytes: Some(24 * 1024 * 1024 * 1024),
                },
            ];
            let cpu = "AMD Ryzen 9 9950X".to_string();
            let ram = 64 * 1024 * 1024 * 1024;
            let os = "linux-x86_64".to_string();
            let fp = crate::bench::compute_hardware_fingerprint(&gpus, &cpu, ram, &os);
            let lbl = crate::bench::build_hardware_label(&gpus, &cpu, ram);
            return (fp, lbl, gpus, cpu, ram, os);
        }
        let host = self.hardware.host_info();
        let hw_snap = latest_rt
            .and_then(|rt| rt.hardware.clone())
            .unwrap_or_else(|| self.hardware.probe());
        current_hardware_identity(
            if hw_snap.has_any() {
                Some(&hw_snap)
            } else {
                None
            },
            &host,
        )
    }

    /// Enumerate live/configured runtime targets and their loaded models for UI selection.
    pub fn targets(&self, latest_rt: Option<&LiveRuntime>) -> Vec<BenchTargetInfo> {
        if self.policy.demo {
            let mut models_strata = Vec::new();
            let mut models_ollama = Vec::new();
            if let Some(rt) = latest_rt {
                for m in &rt.active_models {
                    let tm = model_to_target_model(m);
                    if m.router == "strata" {
                        models_strata.push(tm);
                    } else {
                        models_ollama.push(tm);
                    }
                }
            }
            return vec![
                BenchTargetInfo {
                    name: "strata".to_string(),
                    kind: "basalt".to_string(),
                    url: "http://127.0.0.1:8081".to_string(),
                    up: true,
                    models: models_strata,
                },
                BenchTargetInfo {
                    name: "ollama".to_string(),
                    kind: "ollama".to_string(),
                    url: "http://127.0.0.1:11434".to_string(),
                    up: true,
                    models: models_ollama,
                },
            ];
        }

        let runtimes = self
            .runtime_coord
            .as_ref()
            .map(|c| c.resolved_runtimes())
            .unwrap_or_default();

        runtimes
            .into_iter()
            .map(|(name, kind, url)| {
                let up = latest_rt
                    .and_then(|rt| rt.adapters.get(&name))
                    .map(|a| a.up)
                    .unwrap_or(false);
                let models = latest_rt
                    .map(|rt| {
                        rt.active_models
                            .iter()
                            .filter(|m| m.router == name || m.engine == kind)
                            .map(model_to_target_model)
                            .collect()
                    })
                    .unwrap_or_default();
                BenchTargetInfo {
                    name,
                    kind,
                    url: sanitize_target_url_for_display(&url),
                    up,
                    models,
                }
            })
            .collect()
    }

    /// Start a benchmark asynchronously in the background (HTTP `POST /api/bench/run`).
    pub async fn start_run(
        self: &Arc<Self>,
        req: BenchRunRequest,
        latest_rt: Option<LiveRuntime>,
    ) -> Result<BenchStartAck, BenchStartError> {
        let suite = find_suite(req.suite_id.trim()).ok_or_else(|| {
            BenchStartError::BadRequest(format!(
                "unknown benchmark suite '{}'; supported: quick, standard, context-sweep, agent-cache",
                req.suite_id
            ))
        })?;
        validate_request_bounds(&req)?;

        if self.policy.demo {
            let permit = self
                .permit
                .clone()
                .try_acquire_owned()
                .map_err(|_| BenchStartError::Busy(Box::new(self.status())))?;
            let run_id = Uuid::new_v4().to_string();
            let model = req
                .model
                .clone()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| "mistral-5-nano-mxfp4".to_string());
            let engine = req
                .engine
                .clone()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| {
                    if model.contains("qwen") {
                        "ollama".to_string()
                    } else if model.contains("llama") {
                        "vllm".to_string()
                    } else {
                        "basalt".to_string()
                    }
                });
            let init_status = BenchStatus {
                running: true,
                run_id: Some(run_id.clone()),
                suite_id: Some(suite.id.to_string()),
                model: Some(model.clone()),
                engine: Some(engine.clone()),
                phase: "warmup".to_string(),
                step_index: 0,
                step_total: suite.points.len(),
                point_label: "Warmup".to_string(),
                rep: 0,
                reps_total: 0,
                live_tps: None,
                peak_vram_bytes: None,
                gpu_temp_c: None,
                elapsed_ms: 0,
                started_ts: Some(Utc::now().timestamp()),
                cancelling: false,
            };
            let (cancel_tx, cancel_rx) = watch::channel(false);
            if let Ok(mut slot) = self.cancel_slot.lock() {
                *slot = Some(cancel_tx);
            }
            self.status_tx.send_replace(init_status.clone());
            let _ = self.progress_tx.send(BenchProgressEvent {
                kind: "started".to_string(),
                status: init_status.clone(),
                message: Some(format!("Starting {} benchmark on {}", suite.name, model)),
                completed_run_id: None,
                error: None,
            });

            let this = self.clone();
            let rid = run_id.clone();
            tokio::spawn(async move {
                this.run_demo_task(permit, rid, suite, req, model, engine, cancel_rx)
                    .await;
            });
            return Ok(BenchStartAck {
                run_id,
                status: init_status,
            });
        }

        let plan = self.resolve_plan(suite, req, latest_rt.as_ref()).await?;
        let permit = self
            .permit
            .clone()
            .try_acquire_owned()
            .map_err(|_| BenchStartError::Busy(Box::new(self.status())))?;

        let init_status = BenchStatus {
            running: true,
            run_id: Some(plan.run_id.clone()),
            suite_id: Some(plan.suite.id.to_string()),
            model: Some(plan.model.clone()),
            engine: Some(plan.engine.clone()),
            phase: "warmup".to_string(),
            step_index: 0,
            step_total: plan.suite.points.len(),
            point_label: "Warmup".to_string(),
            rep: 0,
            reps_total: 0,
            live_tps: None,
            peak_vram_bytes: None,
            gpu_temp_c: None,
            elapsed_ms: 0,
            started_ts: Some(Utc::now().timestamp()),
            cancelling: false,
        };
        let (cancel_tx, cancel_rx) = watch::channel(false);
        if let Ok(mut slot) = self.cancel_slot.lock() {
            *slot = Some(cancel_tx);
        }
        self.status_tx.send_replace(init_status.clone());
        let _ = self.progress_tx.send(BenchProgressEvent {
            kind: "started".to_string(),
            status: init_status.clone(),
            message: Some(format!(
                "Starting {} benchmark on {}",
                suite.name, plan.model
            )),
            completed_run_id: None,
            error: None,
        });

        let run_id = plan.run_id.clone();
        let this = self.clone();
        tokio::spawn(async move {
            let _ = this
                .execute_live_task(permit, plan, latest_rt, cancel_rx)
                .await;
        });

        Ok(BenchStartAck {
            run_id,
            status: init_status,
        })
    }

    /// Execute a benchmark synchronously to completion (CLI `ghnt bench run`).
    pub async fn run_sync(
        self: &Arc<Self>,
        req: BenchRunRequest,
        latest_rt: Option<LiveRuntime>,
        cancel_rx: watch::Receiver<bool>,
    ) -> Result<BenchRunDetail, String> {
        let suite = find_suite(req.suite_id.trim()).ok_or_else(|| {
            format!(
                "unknown suite '{}'; supported: quick, standard, context-sweep, agent-cache",
                req.suite_id
            )
        })?;
        validate_request_bounds(&req).map_err(|e| match e {
            BenchStartError::BadRequest(m) | BenchStartError::Internal(m) => m,
            BenchStartError::Busy(_) => "another benchmark is already running".to_string(),
        })?;

        let plan = self
            .resolve_plan(suite, req, latest_rt.as_ref())
            .await
            .map_err(|e| match e {
                BenchStartError::BadRequest(m) | BenchStartError::Internal(m) => m,
                BenchStartError::Busy(_) => "another benchmark is already running".to_string(),
            })?;
        let permit = self
            .permit
            .clone()
            .try_acquire_owned()
            .map_err(|_| "another benchmark is already running".to_string())?;

        self.execute_live_task(permit, plan, latest_rt, cancel_rx)
            .await
    }

    async fn resolve_plan(
        &self,
        suite: &'static BenchSuiteDef,
        req: BenchRunRequest,
        latest_rt: Option<&LiveRuntime>,
    ) -> Result<ResolvedRunPlan, BenchStartError> {
        let runtimes = self
            .runtime_coord
            .as_ref()
            .map(|c| c.resolved_runtimes())
            .unwrap_or_default();
        let engine_explicit = req
            .engine
            .as_deref()
            .map(str::trim)
            .is_some_and(|value| !value.is_empty());
        let engine_version_explicit = req
            .engine_version
            .as_deref()
            .map(str::trim)
            .is_some_and(|value| !value.is_empty());
        let quant_explicit = req
            .quant
            .as_deref()
            .map(str::trim)
            .is_some_and(|value| !value.is_empty());
        let kv_quant_explicit = req
            .kv_quant
            .as_deref()
            .map(str::trim)
            .is_some_and(|value| !value.is_empty());
        let context_len_explicit = req.context_len.is_some_and(|value| value > 0);

        let mut allowed_urls: Vec<String> = self.policy.allowed_targets.clone();
        for (_, _, u) in &runtimes {
            allowed_urls.push(u.clone());
        }

        let target_raw = req
            .target
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let (resolved_url, matched_name, matched_kind) = if let Some(t) = target_raw {
            if t.starts_with("http://") || t.starts_with("https://") {
                let found = runtimes
                    .iter()
                    .find(|(_, _, u)| u.trim_end_matches('/') == t.trim_end_matches('/'));
                (
                    t.trim_end_matches('/').to_string(),
                    found.map(|(n, _, _)| n.clone()),
                    found.map(|(_, k, _)| k.clone()),
                )
            } else if let Some((n, k, u)) = runtimes
                .iter()
                .find(|(n, k, _)| n.eq_ignore_ascii_case(t) || k.eq_ignore_ascii_case(t))
            {
                (u.clone(), Some(n.clone()), Some(k.clone()))
            } else {
                return Err(BenchStartError::BadRequest(format!(
                    "unknown target '{t}'; pass a discovered runtime name or http://127.0.0.1:<port>"
                )));
            }
        } else if let Some(rt) = latest_rt {
            // Pick the first runtime that has an active model, else first UP runtime, else first runtime.
            let first_with_model = rt.active_models.first().and_then(|m| {
                runtimes
                    .iter()
                    .find(|(n, k, _)| *n == m.router || *k == m.engine)
            });
            let picked = first_with_model
                .or_else(|| {
                    runtimes
                        .iter()
                        .find(|(n, _, _)| rt.adapters.get(n).is_some_and(|a| a.up))
                })
                .or_else(|| runtimes.first());
            match picked {
                Some((n, k, u)) => (u.clone(), Some(n.clone()), Some(k.clone())),
                None => {
                    return Err(BenchStartError::BadRequest(
                        "no local inference target discovered; specify target URL (e.g. http://127.0.0.1:11434)".to_string(),
                    ));
                }
            }
        } else if let Some((n, k, u)) = runtimes.first() {
            (u.clone(), Some(n.clone()), Some(k.clone()))
        } else {
            return Err(BenchStartError::BadRequest(
                "no local inference target discovered; specify target URL".to_string(),
            ));
        };

        let pinned = validate_and_resolve_target(&resolved_url, &allowed_urls)
            .await
            .map_err(BenchStartError::BadRequest)?;

        // Match live ActiveModel metadata if available
        let req_model = req
            .model
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        let matched_active: Option<&ActiveModel> = latest_rt.and_then(|rt| {
            if let Some(ref m_id) = req_model {
                rt.active_models.iter().find(|m| m.model == *m_id)
            } else {
                rt.active_models
                    .iter()
                    .find(|m| {
                        matched_name.as_deref() == Some(m.router.as_str())
                            || matched_kind.as_deref() == Some(m.engine.as_str())
                    })
                    .or_else(|| rt.active_models.first())
            }
        });

        let model = if let Some(m) = req_model {
            m
        } else if let Some(am) = matched_active {
            am.model.clone()
        } else {
            // Try probing GET /v1/models on the pinned target
            let client = build_pinned_client(&pinned).map_err(BenchStartError::Internal)?;
            let ids = probe_v1_models(&client, &pinned.base_url, req.api_key.as_deref()).await;
            ids.into_iter().next().ok_or_else(|| {
                BenchStartError::BadRequest(
                    "no model specified and target returned no models from /v1/models".to_string(),
                )
            })?
        };

        let engine = req
            .engine
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| matched_active.map(|m| m.engine.clone()))
            .or(matched_kind)
            .unwrap_or_else(|| "openai-compat".to_string());

        // Pitfall mitigation: ollama.rs puts parameter_size ("32B") in `entry.version`, not server version.
        let adapter_version = matched_active
            .filter(|m| m.engine != "ollama")
            .map(|m| m.version.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_default();

        let engine_version = req
            .engine_version
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or(adapter_version);

        let quant = req
            .quant
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| {
                matched_active
                    .map(|m| m.quant.trim().to_string())
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or_default();

        let kv_quant = req
            .kv_quant
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| {
                matched_active
                    .map(|m| m.kv.trim().to_string())
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or_default();

        // Pitfall mitigation: prefer `live.kv_capacity` over `active_models.context`
        // (llamacpp.rs puts n_ctx_train into `context`).
        let kv_capacity = matched_active
            .and_then(|m| m.live.as_ref().and_then(|l| l.kv_capacity))
            .filter(|&v| v > 0);
        let context_len = req
            .context_len
            .filter(|&v| v > 0)
            .or(kv_capacity)
            .or_else(|| matched_active.and_then(|m| m.context).filter(|&v| v > 0));

        let concurrent_traffic = matched_active
            .map(|m| m.queue_depth > 0 || m.active_slots > 0)
            .unwrap_or(false);

        let reasoning_mode = match req.reasoning_mode.as_deref().map(str::trim) {
            Some("no_think") => "no_think".to_string(),
            Some("thinking") => "thinking".to_string(),
            _ => "default".to_string(),
        };

        // Metadata overrides + probed adapter fields persisted into `BenchRun.extras` (issue #2).
        let opt_str = |v: &Option<String>| {
            v.as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_default()
        };
        let backend = {
            let from_req = opt_str(&req.backend);
            if !from_req.is_empty() {
                from_req
            } else {
                // Prefer the matched active model's hardware, then fall back to
                // the runtime's global hardware snapshot (covers autoloaded models
                // and custom loopback URLs).
                matched_active
                    .and_then(|m| m.hardware.as_ref())
                    .or_else(|| latest_rt.and_then(|rt| rt.hardware.as_ref()))
                    .and_then(|h| h.backend.clone())
                    .unwrap_or_default()
            }
        };
        let driver_version = {
            let from_req = opt_str(&req.driver_version);
            if !from_req.is_empty() {
                from_req
            } else {
                matched_active
                    .and_then(|m| m.hardware.as_ref())
                    .or_else(|| latest_rt.and_then(|rt| rt.hardware.as_ref()))
                    .and_then(|h| h.driver_version.clone())
                    .unwrap_or_default()
            }
        };
        let kv_quant_v = opt_str(&req.kv_quant_v);
        let split_mode = opt_str(&req.split_mode);
        let tensor_parallel = req.tensor_parallel;
        let pipeline_parallel = req.pipeline_parallel;
        let n_batch = req.n_batch;
        let n_ubatch = req.n_ubatch;
        let expert_slots = matched_active.and_then(|m| m.expert_slots);
        let expert_total = matched_active.and_then(|m| m.expert_total);
        let ram_experts_mib = matched_active.and_then(|m| m.ram_experts_mib);
        let params_total = matched_active.and_then(|m| m.params_total);
        let params_active = matched_active.and_then(|m| m.params_active);
        let model_size_bytes = matched_active.and_then(|m| m.model_size_bytes);
        let vram_parts = matched_active
            .and_then(|m| m.hardware.as_ref())
            .and_then(sum_gpu_vram_parts);

        Ok(ResolvedRunPlan {
            run_id: Uuid::new_v4().to_string(),
            suite,
            target_url: pinned.base_url.clone(),
            pinned,
            model,
            engine,
            engine_version,
            quant,
            kv_quant,
            flash_attn: req.flash_attn,
            context_len,
            kv_capacity,
            speculative_mode: req.speculative_mode.unwrap_or_default().trim().to_string(),
            reasoning_mode,
            reps_override: req.reps_override,
            max_depth_override: req.max_depth_override.or_else(|| {
                if suite.id == SUITE_CONTEXT_SWEEP_ID {
                    Some(32_768)
                } else {
                    None
                }
            }),
            notes: req.notes.unwrap_or_default().trim().to_string(),
            tags: req.tags.unwrap_or_default(),
            api_key: req.api_key,
            concurrent_traffic,
            engine_explicit,
            engine_version_explicit,
            quant_explicit,
            kv_quant_explicit,
            context_len_explicit,
            backend,
            driver_version,
            kv_quant_v,
            split_mode,
            tensor_parallel,
            pipeline_parallel,
            n_batch,
            n_ubatch,
            expert_slots,
            expert_total,
            ram_experts_mib,
            params_total,
            params_active,
            model_size_bytes,
            vram_parts,
        })
    }

    async fn execute_live_task(
        &self,
        _permit: OwnedSemaphorePermit,
        mut plan: ResolvedRunPlan,
        latest_rt: Option<LiveRuntime>,
        mut cancel_rx: watch::Receiver<bool>,
    ) -> Result<BenchRunDetail, String> {
        let run_start = Instant::now();
        let started_ts = Utc::now().timestamp();
        let deadline = Duration::from_secs(self.policy.max_run_duration_s.max(30));

        let client = match build_pinned_client(&plan.pinned) {
            Ok(c) => c,
            Err(e) => {
                self.finish_failed(&plan.run_id, &e);
                return Err(e);
            }
        };

        // Start 250ms phase-tagged HardwareProber sampler
        let phase_flag = Arc::new(AtomicU8::new(PHASE_IDLE));
        let sampler = HwSamplerHandle::spawn(self.hardware.clone(), phase_flag.clone());
        let sampler_samples = sampler.samples.clone();
        let cancel_peek = cancel_rx.clone();

        let (hw_fp, hw_label, gpus, cpu_model, ram_total_bytes, os_arch) =
            self.current_hardware_full(latest_rt.as_ref());

        let status_run_id = plan.run_id.clone();
        let status_suite_id = plan.suite.id.to_string();
        let status_model = plan.model.clone();
        let status_engine = Arc::new(Mutex::new(plan.engine.clone()));
        let status_step_total = plan.suite.points.len();

        // Helper to emit throttled status updates without borrowing `cancel_rx` or `sampler`
        let emit_status = |phase: &str,
                           step_idx: usize,
                           label: &str,
                           rep: u32,
                           reps_total: u32,
                           live_tps: Option<f64>,
                           kind: &str,
                           msg: Option<String>| {
            let (pv, gt) = latest_peak_from_samples(&sampler_samples);
            let st = BenchStatus {
                running: true,
                run_id: Some(status_run_id.clone()),
                suite_id: Some(status_suite_id.clone()),
                model: Some(status_model.clone()),
                engine: Some(status_engine.lock().unwrap().clone()),
                phase: phase.to_string(),
                step_index: step_idx,
                step_total: status_step_total,
                point_label: label.to_string(),
                rep,
                reps_total,
                live_tps,
                peak_vram_bytes: pv,
                gpu_temp_c: gt,
                elapsed_ms: run_start.elapsed().as_millis() as i64,
                started_ts: Some(started_ts),
                cancelling: *cancel_peek.borrow(),
            };
            self.status_tx.send_replace(st.clone());
            let _ = self.progress_tx.send(BenchProgressEvent {
                kind: kind.to_string(),
                status: st,
                message: msg,
                completed_run_id: None,
                error: None,
            });
        };

        // 1. Warmup pass (180s first-token timeout to tolerate router model autoload)
        emit_status(
            "warmup",
            0,
            "Warmup",
            1,
            1,
            None,
            "phase",
            Some("Warming up model...".to_string()),
        );
        let warm_tag = cold_nonce_tag(&format!("warmup-{}", &plan.run_id[..8]));
        let warm_prompt = assemble_prompt_messages(
            &warm_tag,
            &generate_synthetic_body(plan.suite.warmup_prompt_tokens * 4, 1),
            plan.suite.warmup_gen_tokens,
            false,
        );
        phase_flag.store(PHASE_PREFILL, Ordering::Release);
        let warm_res = execute_sse_request(
            &client,
            &SseRequestParams {
                base_url: &plan.target_url,
                model: &plan.model,
                prompt: warm_prompt.final_user(),
                messages: Some(&warm_prompt.messages),
                max_tokens: plan.suite.warmup_gen_tokens,
                temperature: 0.2,
                seed: 42,
                reasoning_mode: &plan.reasoning_mode,
                api_key: plan.api_key.as_deref(),
                first_token_timeout: Duration::from_secs(180),
                chunk_timeout: Duration::from_secs(60),
            },
            &mut cancel_rx,
            |_| {
                phase_flag.store(PHASE_DECODE, Ordering::Release);
            },
        )
        .await;
        phase_flag.store(PHASE_IDLE, Ordering::Release);

        if let Err(err) = warm_res {
            sampler.stop().await;
            return match err {
                BenchClientError::Cancelled => {
                    self.finish_cancelled(&plan.run_id, None);
                    Err("benchmark cancelled during warmup".to_string())
                }
                other => {
                    let msg = format!("warmup failed: {other}");
                    self.finish_failed(&plan.run_id, &msg);
                    Err(msg)
                }
            };
        }

        if plan.metadata_refresh_needed() {
            if let Some(runtime_coord) = &self.runtime_coord {
                let fresh_rt = runtime_coord.probe().await;
                let active = fresh_rt
                    .active_models
                    .iter()
                    .find(|active| plan.matches_runtime(active))
                    .cloned();
                if let Some(active) = active {
                    plan.backfill_metadata(&active);
                    *status_engine.lock().unwrap() = plan.engine.clone();
                }
            }
        }

        // 2. Prompt length calibration via structured two-point requests
        emit_status(
            "calibrating",
            0,
            "Calibrating",
            1,
            1,
            None,
            "phase",
            Some("Calibrating prompt tokenizer...".to_string()),
        );
        phase_flag.store(PHASE_PREFILL, Ordering::Release);
        let mut calibrator = self
            .calibrate_prompt_length(&client, &plan, &mut cancel_rx)
            .await;
        phase_flag.store(PHASE_IDLE, Ordering::Release);

        // 3. Measure suite points
        let mut points: Vec<BenchPoint> = Vec::new();
        let mut skipped_points: Vec<serde_json::Value> = Vec::new();
        let mut last_cold_prefix_by_depth: std::collections::HashMap<usize, (String, String)> =
            std::collections::HashMap::new();
        let mut cancelled = false;
        let mut hard_error: Option<String> = None;

        // Shared synthetic 8K-12K coding-agent prefix when running `agent-cache`
        let is_agent_cache = plan.suite.id == SUITE_AGENT_CACHE_ID;
        let agent_effective_depth: usize = if is_agent_cache {
            let mut d = plan
                .max_depth_override
                .unwrap_or(12_288)
                .clamp(2048, 32_768);
            if let Some(cap) = plan.kv_capacity {
                let max_fit = (cap - 768).max(2048) as usize;
                if d > max_fit {
                    d = max_fit;
                }
            }
            d
        } else {
            0
        };
        let agent_shared: Option<(String, String)> = if is_agent_cache {
            let tag = format!("[bench-agent:{}] ", &plan.run_id[..12]);
            let wrap = assemble_agent_turn(&tag, "", 192, "cold").len();
            let body_chars = calibrator.target_body_chars(agent_effective_depth, wrap);
            let body = generate_agent_prefix_body(body_chars, 7001);
            Some((tag, body))
        } else {
            None
        };

        for (idx, spec) in plan.suite.points.iter().enumerate() {
            if *cancel_rx.borrow() {
                cancelled = true;
                break;
            }
            if run_start.elapsed() >= deadline {
                skipped_points.push(json!({
                    "label": spec.label,
                    "reason": "run duration cap reached"
                }));
                break;
            }
            let eff_target_depth = if is_agent_cache {
                agent_effective_depth
            } else {
                spec.target_depth
            };
            if !is_agent_cache {
                if let Some(max_d) = plan.max_depth_override {
                    if eff_target_depth > max_d {
                        skipped_points.push(json!({
                            "label": spec.label,
                            "reason": format!("exceeds max_depth_override ({max_d})")
                        }));
                        continue;
                    }
                }
            }
            // Auto-skip depths exceeding live KV capacity (leaving room for generation + safety margin).
            if let Some(cap) = plan.kv_capacity {
                let needed = eff_target_depth as i64 + spec.gen_tokens as i64 + 256;
                if needed > cap {
                    skipped_points.push(json!({
                        "label": spec.label,
                        "reason": format!("exceeds live kv_capacity ({cap})")
                    }));
                    continue;
                }
            }

            // Concurrent points are a single batch of N streams: forcing reps=1 keeps
            // reps_override from flattening multiple batches into one aggregate.
            let reps = if spec.cold_vs_warm != "cold" || is_agent_cache || spec.concurrency > 1 {
                1
            } else {
                plan.reps_override
                    .map(|r| r.clamp(1, MAX_REPS))
                    .unwrap_or(spec.reps)
            };

            let mut rep_measures: Vec<(SseMeasurement, PointHwSummary)> = Vec::new();
            let mut overflow_hit = false;

            for rep in 1..=reps {
                if *cancel_rx.borrow() {
                    cancelled = true;
                    break;
                }
                if run_start.elapsed() >= deadline {
                    break;
                }

                // For `agent-cache` parked turn: send an unrelated short side request first to
                // expose whether the engine parks/retains or evicts the 12K KV state.
                if is_agent_cache && spec.cold_vs_warm == "parked" {
                    emit_status(
                        "prefill",
                        idx + 1,
                        "Side request (eviction probe)",
                        1,
                        1,
                        None,
                        "phase",
                        Some("Sending unrelated side request before parked turn...".to_string()),
                    );
                    let side_nonce = Uuid::new_v4().to_string();
                    let side_prompt = assemble_side_request(&side_nonce[..12]);
                    phase_flag.store(PHASE_PREFILL, Ordering::Release);
                    let side_res = execute_sse_request(
                        &client,
                        &SseRequestParams {
                            base_url: &plan.target_url,
                            model: &plan.model,
                            prompt: &side_prompt,
                            messages: None,
                            max_tokens: 32,
                            temperature: 0.2,
                            seed: 42,
                            reasoning_mode: &plan.reasoning_mode,
                            api_key: plan.api_key.as_deref(),
                            first_token_timeout: Duration::from_secs(90),
                            chunk_timeout: Duration::from_secs(45),
                        },
                        &mut cancel_rx,
                        |_| {},
                    )
                    .await;
                    phase_flag.store(PHASE_IDLE, Ordering::Release);
                    if let Err(BenchClientError::Cancelled) = side_res {
                        cancelled = true;
                        break;
                    }
                }

                let prompt = if let Some((ref tag, ref body)) = agent_shared {
                    assemble_agent_turn_messages(tag, body, spec.gen_tokens, spec.cold_vs_warm)
                } else {
                    let is_warm = spec.cold_vs_warm == "warm";
                    let (prefix_tag, body) = if is_warm {
                        if let Some(pair) = last_cold_prefix_by_depth.get(&eff_target_depth) {
                            pair.clone()
                        } else {
                            // Seed one unmeasured cold pass if no matching depth ran immediately before.
                            let seed_tag = cold_nonce_tag(&Uuid::new_v4().to_string()[..12]);
                            let wrap = wrapper_char_len(&seed_tag, spec.gen_tokens, false);
                            let body_chars = calibrator.target_body_chars(eff_target_depth, wrap);
                            let body = generate_synthetic_body(
                                body_chars,
                                (eff_target_depth as u64).wrapping_mul(31) + 99,
                            );
                            let seed_prompt = assemble_prompt_messages(&seed_tag, &body, 8, false);
                            phase_flag.store(PHASE_PREFILL, Ordering::Release);
                            let _ = execute_sse_request(
                                &client,
                                &SseRequestParams {
                                    base_url: &plan.target_url,
                                    model: &plan.model,
                                    prompt: seed_prompt.final_user(),
                                    messages: Some(&seed_prompt.messages),
                                    max_tokens: 8,
                                    temperature: 0.2,
                                    seed: 42,
                                    reasoning_mode: &plan.reasoning_mode,
                                    api_key: plan.api_key.as_deref(),
                                    first_token_timeout: Duration::from_secs(120),
                                    chunk_timeout: Duration::from_secs(60),
                                },
                                &mut cancel_rx,
                                |_| {},
                            )
                            .await;
                            phase_flag.store(PHASE_IDLE, Ordering::Release);
                            (seed_tag, body)
                        }
                    } else {
                        let nonce = Uuid::new_v4().to_string();
                        let tag = cold_nonce_tag(&nonce[..12]);
                        let wrap = wrapper_char_len(&tag, spec.gen_tokens, false);
                        let body_chars = calibrator.target_body_chars(eff_target_depth, wrap);
                        let body = generate_synthetic_body(
                            body_chars,
                            (eff_target_depth as u64).wrapping_mul(131) + rep as u64,
                        );
                        (tag, body)
                    };

                    if !is_warm {
                        last_cold_prefix_by_depth
                            .insert(eff_target_depth, (prefix_tag.clone(), body.clone()));
                    }
                    assemble_prompt_messages(&prefix_tag, &body, spec.gen_tokens, is_warm)
                };

                emit_status(
                    "prefill",
                    idx + 1,
                    spec.label,
                    rep,
                    reps,
                    None,
                    "phase",
                    None,
                );
                let hw_mark = sampler.mark();
                phase_flag.store(PHASE_PREFILL, Ordering::Release);
                let mut last_tick = Instant::now() - Duration::from_secs(1);

                let meas_results: Vec<Result<SseMeasurement, BenchClientError>> =
                    if spec.concurrency <= 1 {
                        let meas = execute_sse_request(
                            &client,
                            &SseRequestParams {
                                base_url: &plan.target_url,
                                model: &plan.model,
                                prompt: prompt.final_user(),
                                messages: Some(&prompt.messages),
                                max_tokens: spec.gen_tokens,
                                temperature: 0.2,
                                seed: 42,
                                reasoning_mode: &plan.reasoning_mode,
                                api_key: plan.api_key.as_deref(),
                                first_token_timeout: Duration::from_secs(120),
                                chunk_timeout: Duration::from_secs(60),
                            },
                            &mut cancel_rx,
                            |u| {
                                phase_flag.store(PHASE_DECODE, Ordering::Release);
                                if last_tick.elapsed() >= Duration::from_millis(300) {
                                    last_tick = Instant::now();
                                    emit_status(
                                        u.phase,
                                        idx + 1,
                                        spec.label,
                                        rep,
                                        reps,
                                        u.live_tps,
                                        "tick",
                                        None,
                                    );
                                }
                            },
                        )
                        .await;
                        vec![meas]
                    } else {
                        // Concurrent multi-stream execution: spawn N parallel requests,
                        // each with a unique prompt nonce to avoid cache sharing.
                        let mut futures = Vec::new();
                        for stream_idx in 0..spec.concurrency {
                            let nonce = Uuid::new_v4().to_string();
                            let tag = cold_nonce_tag(&nonce[..12]);
                            let wrap = wrapper_char_len(&tag, spec.gen_tokens, false);
                            let body_chars = calibrator.target_body_chars(eff_target_depth, wrap);
                            let body = generate_synthetic_body(
                                body_chars,
                                (eff_target_depth as u64).wrapping_mul(131)
                                    + rep as u64
                                    + stream_idx as u64 * 7919,
                            );
                            let stream_prompt =
                                assemble_prompt_messages(&tag, &body, spec.gen_tokens, false);
                            let mut stream_cancel_rx = cancel_rx.clone();
                            let client = client.clone();
                            let base_url = plan.target_url.clone();
                            let model = plan.model.clone();
                            let reasoning_mode = plan.reasoning_mode.clone();
                            let api_key = plan.api_key.clone();
                            let gen_tokens = spec.gen_tokens;
                            // Transition to DECODE on the first stream chunk so the
                            // hardware sampler resumes GPU probing during decode;
                            // a no-op callback would leave PHASE_PREFILL set forever
                            // and skip all GPU samples for c > 1 points.
                            let phase_flag = phase_flag.clone();
                            futures.push(async move {
                                let params = SseRequestParams {
                                    base_url: &base_url,
                                    model: &model,
                                    prompt: stream_prompt.final_user(),
                                    messages: Some(&stream_prompt.messages),
                                    max_tokens: gen_tokens,
                                    temperature: 0.2,
                                    seed: 42,
                                    reasoning_mode: &reasoning_mode,
                                    api_key: api_key.as_deref(),
                                    first_token_timeout: Duration::from_secs(120),
                                    chunk_timeout: Duration::from_secs(60),
                                };
                                execute_sse_request(
                                    &client,
                                    &params,
                                    &mut stream_cancel_rx,
                                    move |_| {
                                        phase_flag.store(PHASE_DECODE, Ordering::Release);
                                    },
                                )
                                .await
                            });
                        }
                        join_all(futures).await
                    };
                phase_flag.store(PHASE_IDLE, Ordering::Release);
                let pt_hw = sampler.slice_since(hw_mark);

                for meas in meas_results {
                    match meas {
                        Ok(m) => {
                            if let Some(pt) = m.prompt_tokens.filter(|&x| x > 0) {
                                calibrator.refine(prompt.total_chars, pt as usize);
                            }
                            rep_measures.push((m, pt_hw.clone()));
                        }
                        Err(BenchClientError::Cancelled) => {
                            cancelled = true;
                            break;
                        }
                        Err(BenchClientError::ContextOverflow(msg)) => {
                            skipped_points.push(json!({
                                "label": spec.label,
                                "reason": format!("context overflow: {msg}")
                            }));
                            overflow_hit = true;
                            break;
                        }
                        Err(other) => {
                            hard_error = Some(format!("{} rep {rep} failed: {other}", spec.label));
                            break;
                        }
                    }
                }
                if cancelled || hard_error.is_some() || overflow_hit {
                    break;
                }
            }

            if !rep_measures.is_empty() {
                let mut point = aggregate_point(idx as i64, spec, &rep_measures);
                if is_agent_cache {
                    point.target_depth = eff_target_depth as i64;
                }
                points.push(point);
                emit_status(
                    "prefill",
                    idx + 1,
                    spec.label,
                    reps,
                    reps,
                    None,
                    "point_done",
                    Some(format!("Completed {}", spec.label)),
                );
            }

            if cancelled || hard_error.is_some() || overflow_hit {
                if overflow_hit {
                    // Gracefully stop sweep at deeper contexts after hitting model's limit.
                    break;
                }
                break;
            }
        }

        let hw_totals = sampler.stop().await;

        // Cancelled-run persistence policy:
        // - 0 completed points -> discard cleanly (no junk row).
        // - >=1 completed points -> save with status = 'cancelled' (excluded from Best Of).
        if cancelled && points.is_empty() {
            self.finish_cancelled(&plan.run_id, None);
            return Err("benchmark cancelled before any point completed".to_string());
        }
        if let Some(ref err) = hard_error {
            if points.is_empty() {
                self.finish_failed(&plan.run_id, err);
                return Err(err.clone());
            }
        }

        let status_str = if cancelled {
            "cancelled"
        } else if hard_error.is_some() {
            "failed"
        } else {
            "completed"
        };

        let detail = build_run_detail(
            &plan,
            status_str,
            "synthetic_runner",
            "client_sse",
            started_ts,
            run_start.elapsed().as_millis() as i64,
            hw_fp,
            hw_label,
            gpus,
            cpu_model,
            ram_total_bytes,
            os_arch,
            points,
            &hw_totals,
            skipped_points,
            hard_error.as_deref(),
        );

        emit_status(
            "saving",
            plan.suite.points.len(),
            "Saving",
            1,
            1,
            None,
            "phase",
            None,
        );
        if let Err(e) = self.store.insert_bench_run(&detail) {
            self.finish_failed(&plan.run_id, &e);
            return Err(e);
        }

        if cancelled {
            self.finish_cancelled(&plan.run_id, Some(plan.run_id.clone()));
        } else if let Some(ref err) = hard_error {
            self.finish_failed(&plan.run_id, err);
        } else {
            self.finish_completed(&plan.run_id);
        }

        Ok(detail)
    }

    async fn calibrate_prompt_length(
        &self,
        client: &reqwest::Client,
        plan: &ResolvedRunPlan,
        cancel_rx: &mut watch::Receiver<bool>,
    ) -> PromptCalibrator {
        // 2-point linear calibration via two tiny structured `max_tokens = 1` requests.
        let t1 = cold_nonce_tag(&format!("c1-{}", &plan.run_id[..6]));
        let t2 = cold_nonce_tag(&format!("c2-{}", &plan.run_id[..6]));
        let p1 = assemble_prompt_messages(&t1, &generate_synthetic_body(520, 17), 16, false);
        let p2 = assemble_prompt_messages(&t2, &generate_synthetic_body(2200, 19), 16, false);

        let r1 = execute_sse_request(
            client,
            &SseRequestParams {
                base_url: &plan.target_url,
                model: &plan.model,
                prompt: p1.final_user(),
                messages: Some(&p1.messages),
                max_tokens: 1,
                temperature: 0.2,
                seed: 42,
                reasoning_mode: &plan.reasoning_mode,
                api_key: plan.api_key.as_deref(),
                first_token_timeout: Duration::from_secs(60),
                chunk_timeout: Duration::from_secs(30),
            },
            cancel_rx,
            |_| {},
        )
        .await;
        let r2 = execute_sse_request(
            client,
            &SseRequestParams {
                base_url: &plan.target_url,
                model: &plan.model,
                prompt: p2.final_user(),
                messages: Some(&p2.messages),
                max_tokens: 1,
                temperature: 0.2,
                seed: 42,
                reasoning_mode: &plan.reasoning_mode,
                api_key: plan.api_key.as_deref(),
                first_token_timeout: Duration::from_secs(60),
                chunk_timeout: Duration::from_secs(30),
            },
            cancel_rx,
            |_| {},
        )
        .await;

        if let (Ok(m1), Ok(m2)) = (r1, r2) {
            if let (Some(tok1), Some(tok2)) = (m1.prompt_tokens, m2.prompt_tokens) {
                if tok1 > 0 && tok2 > tok1 {
                    if let Some(cal) = PromptCalibrator::fit_two_point(
                        p1.total_chars,
                        tok1 as usize,
                        p2.total_chars,
                        tok2 as usize,
                    ) {
                        return cal;
                    }
                }
            }
        }
        PromptCalibrator::default()
    }

    /// ~4s simulated demo benchmark so `ghnt demo` showcases live SSE progress + cancellation + save.
    #[allow(clippy::too_many_arguments)]
    async fn run_demo_task(
        &self,
        _permit: OwnedSemaphorePermit,
        run_id: String,
        suite: &'static BenchSuiteDef,
        req: BenchRunRequest,
        model: String,
        engine: String,
        mut cancel_rx: watch::Receiver<bool>,
    ) {
        let start = Instant::now();
        let started_ts = Utc::now().timestamp();
        let (hw_fp, hw_label, gpus, cpu, ram, os) = self.current_hardware_full(None);

        let base_tg: f64 = if model.contains("llama-3.3-70b") {
            45.2
        } else if model.contains("qwen") {
            95.6
        } else {
            91.4
        };
        let base_pp: f64 = if model.contains("llama-3.3-70b") {
            1180.0
        } else if model.contains("qwen") {
            2860.0
        } else {
            2480.0
        };
        let quant = req
            .quant
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| {
                if model.contains("mxfp4") {
                    "MXFP4".to_string()
                } else if model.contains("fp8") {
                    "FP8".to_string()
                } else {
                    "Q4_K_M".to_string()
                }
            });
        let kv_quant = req
            .kv_quant
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "fp8".to_string());
        let reasoning_mode = req
            .reasoning_mode
            .clone()
            .unwrap_or_else(|| "default".to_string());
        let vram = 14_800 * 1024 * 1024i64;

        let mut points = Vec::new();
        let mut cancelled = false;

        let max_d = req.max_depth_override.or_else(|| {
            if suite.id == SUITE_CONTEXT_SWEEP_ID {
                Some(32_768)
            } else {
                None
            }
        });
        let active_specs: Vec<&BenchPointSpec> = suite
            .points
            .iter()
            .filter(|sp| max_d.is_none_or(|md| sp.target_depth <= md))
            .collect();

        for (idx, spec) in active_specs.iter().enumerate() {
            let is_warm = spec.cold_vs_warm == "warm";
            let is_parked = spec.cold_vs_warm == "parked";
            let depth_scale: f64 = match spec.target_depth {
                0..=512 => 1.0,
                513..=2048 => 0.96,
                2049..=4096 => 0.93,
                4097..=8192 => 0.89,
                8193..=16384 => 0.82,
                16385..=32768 => 0.72,
                32769..=65536 => 0.59,
                _ => 0.46,
            };
            let tg: f64 = ((base_tg * depth_scale) * 10.0).round() / 10.0;
            let pp: f64 = (base_pp
                * if is_warm {
                    1.35
                } else if is_parked {
                    1.24
                } else {
                    depth_scale
                })
            .round();

            for (phase, ms, live) in [
                ("prefill", 220u64, None),
                (
                    if reasoning_mode == "no_think" {
                        "generating"
                    } else {
                        "thinking"
                    },
                    260u64,
                    Some(tg * 0.98),
                ),
                ("generating", 280u64, Some(tg)),
            ] {
                if *cancel_rx.borrow() {
                    cancelled = true;
                    break;
                }
                let st = BenchStatus {
                    running: true,
                    run_id: Some(run_id.clone()),
                    suite_id: Some(suite.id.to_string()),
                    model: Some(model.clone()),
                    engine: Some(engine.clone()),
                    phase: phase.to_string(),
                    step_index: idx + 1,
                    step_total: active_specs.len(),
                    point_label: spec.label.to_string(),
                    rep: 1,
                    reps_total: spec.reps,
                    live_tps: live,
                    peak_vram_bytes: Some(vram),
                    gpu_temp_c: Some(61),
                    elapsed_ms: start.elapsed().as_millis() as i64,
                    started_ts: Some(started_ts),
                    cancelling: false,
                };
                self.status_tx.send_replace(st.clone());
                let _ = self.progress_tx.send(BenchProgressEvent {
                    kind: "tick".to_string(),
                    status: st,
                    message: None,
                    completed_run_id: None,
                    error: None,
                });
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_millis(ms)) => {}
                    _ = cancel_rx.changed() => {
                        if *cancel_rx.borrow() {
                            cancelled = true;
                            break;
                        }
                    }
                }
            }
            if cancelled {
                break;
            }
            let ttft_ms = if is_warm {
                142
            } else if is_parked {
                215
            } else {
                ((spec.target_depth as f64 / pp) * 1000.0).round() as i64
            };
            // Simulate concurrency degradation for c > 1 points so point-level metrics
            // and extras agree: per-stream throughput drops, TTFT rises under load.
            let load_factor = if spec.concurrency > 1 {
                1.0 + (spec.concurrency as f64 - 1.0) * 0.15
            } else {
                1.0
            };
            let eff_tg = tg / load_factor.sqrt();
            let eff_ttft_ms = (ttft_ms as f64 * load_factor) as i64;
            let ttfa_ms = if reasoning_mode == "no_think" {
                Some(eff_ttft_ms + 15)
            } else {
                Some(eff_ttft_ms + 980)
            };
            let power_w = 216.0;
            let cache_pct = if is_warm {
                97.4
            } else if is_parked {
                94.8
            } else {
                0.0
            };
            points.push(BenchPoint {
                seq: idx as i64,
                label: spec.label.to_string(),
                target_depth: spec.target_depth as i64,
                prompt_depth: spec.target_depth as i64 + 6,
                gen_tokens: spec.gen_tokens as i64,
                cold_vs_warm: spec.cold_vs_warm.to_string(),
                reps: spec.reps as i64,
                pp_tps: Some(pp),
                pp_stddev: if spec.reps > 1 { Some(32.0) } else { None },
                tg_tps: Some(eff_tg),
                tg_stddev: if spec.reps > 1 { Some(0.9) } else { None },
                ttft_ms: Some(eff_ttft_ms),
                ttfa_ms,
                cache_hit_pct: Some(cache_pct),
                peak_vram_bytes: Some(vram),
                avg_power_w: Some(power_w),
                tok_per_watt: Some(((eff_tg / power_w) * 100.0).round() / 100.0),
                duration_ms: Some(3200),
                finish: "stop".to_string(),
                extras: {
                    let mut extras = json!({
                        "itl_p50_ms": ((1000.0 / eff_tg) * 10.0).round() / 10.0,
                        "itl_p95_ms": ((1000.0 / eff_tg * 1.18) * 10.0).round() / 10.0,
                        "tpot_ms": ((1000.0 / eff_tg) * 10.0).round() / 10.0,
                        "ttfa_truncated": false,
                    });
                    if spec.concurrency > 1 {
                        let aggregate_tg = eff_tg * spec.concurrency as f64;
                        extras["concurrency"] = json!(spec.concurrency);
                        extras["stream_count"] = json!(spec.concurrency);
                        extras["aggregate_tg_tps"] = json!((aggregate_tg * 10.0).round() / 10.0);
                        extras["aggregate_pp_tps"] = json!((pp * spec.concurrency as f64) as i64);
                        extras["per_stream_tg_tps"] = json!((eff_tg * 10.0).round() / 10.0);
                        extras["ttft_under_load_ms"] = json!(eff_ttft_ms);
                    }
                    extras
                },
            });
        }

        if cancelled && points.is_empty() {
            self.finish_cancelled(&run_id, None);
            return;
        }

        let cold_pts: Vec<&BenchPoint> =
            points.iter().filter(|p| p.cold_vs_warm == "cold").collect();
        let warm_pt = points.iter().find(|p| p.cold_vs_warm == "warm");
        let pp_tps = mean_opt(cold_pts.iter().filter_map(|p| p.pp_tps));
        let tg_tps = mean_opt(cold_pts.iter().filter_map(|p| p.tg_tps));
        let ttft_ms = median_i64(cold_pts.iter().filter_map(|p| p.ttft_ms).collect());
        let ttfa_ms = median_i64(cold_pts.iter().filter_map(|p| p.ttfa_ms).collect());
        let avg_power = mean_opt(points.iter().filter_map(|p| p.avg_power_w));
        let tok_w = match (tg_tps, avg_power) {
            (Some(t), Some(w)) if w > 1.0 => Some(((t / w) * 100.0).round() / 100.0),
            _ => None,
        };

        let detail = BenchRunDetail {
            run: BenchRun {
                id: run_id.clone(),
                schema_version: BENCH_SCHEMA_VERSION.to_string(),
                ts: started_ts,
                status: if cancelled { "cancelled" } else { "completed" }.to_string(),
                source: "synthetic_runner".to_string(),
                timing_source: "demo_sim".to_string(),
                suite_id: suite.id.to_string(),
                suite_version: suite.version,
                import_hash: None,
                model,
                quant,
                kv_quant,
                flash_attn: req.flash_attn,
                context_len: req.context_len.or(Some(262_144)),
                engine,
                engine_version: req
                    .engine_version
                    .clone()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| "demo-0.2".to_string()),
                speculative_mode: req
                    .speculative_mode
                    .clone()
                    .unwrap_or_default()
                    .trim()
                    .to_string(),
                harness: suite.locked_harness.to_string(),
                session_key: String::new(),
                hardware_fingerprint: hw_fp,
                hardware_label: hw_label,
                gpus,
                cpu_model: cpu,
                ram_total_bytes: ram,
                os_arch: os,
                pp_tps,
                pp_stddev: Some(32.0),
                tg_tps,
                tg_stddev: Some(0.9),
                ttft_ms,
                ttfa_ms,
                cache_hit_pct: warm_pt.and_then(|p| p.cache_hit_pct),
                warm_ttft_ms: warm_pt.and_then(|p| p.ttft_ms),
                peak_vram_bytes: Some(vram),
                peak_ram_bytes: Some(48_200 * 1024 * 1024),
                peak_temp_c: Some(61),
                avg_power_w: avg_power,
                tok_per_watt: tok_w,
                duration_ms: Some(start.elapsed().as_millis() as i64),
                notes: req.notes.unwrap_or_default(),
                tags: req.tags.unwrap_or_default(),
                extras: {
                    let mut metadata = json!({});
                    if let Some(v) = req
                        .backend
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        metadata["backend"] = json!(v);
                    }
                    if let Some(v) = req
                        .driver_version
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        metadata["driver_version"] = json!(v);
                    }
                    if let Some(v) = req
                        .kv_quant_v
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        metadata["kv_quant_v"] = json!(v);
                    }
                    if let Some(v) = req
                        .split_mode
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        metadata["split_mode"] = json!(v);
                    }
                    if let Some(v) = req.tensor_parallel {
                        metadata["tensor_parallel"] = json!(v);
                    }
                    if let Some(v) = req.pipeline_parallel {
                        metadata["pipeline_parallel"] = json!(v);
                    }
                    if let Some(v) = req.n_batch {
                        metadata["n_batch"] = json!(v);
                    }
                    if let Some(v) = req.n_ubatch {
                        metadata["n_ubatch"] = json!(v);
                    }
                    json!({
                        "reasoning_mode": reasoning_mode,
                        "temperature": 0.2,
                        "seed": 42,
                        "validity_warnings": [],
                        "metadata": metadata,
                    })
                },
            },
            points,
        };
        let _ = self.store.insert_bench_run(&detail);
        if cancelled {
            self.finish_cancelled(&run_id, Some(run_id.clone()));
        } else {
            self.finish_completed(&run_id);
        }
    }

    fn clear_cancel_slot(&self) {
        if let Ok(mut slot) = self.cancel_slot.lock() {
            *slot = None;
        }
    }

    fn finish_completed(&self, run_id: &str) {
        self.clear_cancel_slot();
        let idle = BenchStatus::default();
        self.status_tx.send_replace(idle.clone());
        let _ = self.progress_tx.send(BenchProgressEvent {
            kind: "completed".to_string(),
            status: idle,
            message: Some("Benchmark completed".to_string()),
            completed_run_id: Some(run_id.to_string()),
            error: None,
        });
    }

    fn finish_cancelled(&self, _run_id: &str, saved_id: Option<String>) {
        self.clear_cancel_slot();
        let idle = BenchStatus::default();
        self.status_tx.send_replace(idle.clone());
        let _ = self.progress_tx.send(BenchProgressEvent {
            kind: "cancelled".to_string(),
            status: idle,
            message: Some(if saved_id.is_some() {
                "Benchmark cancelled (partial results saved)".to_string()
            } else {
                "Benchmark cancelled".to_string()
            }),
            completed_run_id: saved_id,
            error: None,
        });
    }

    fn finish_failed(&self, _run_id: &str, err: &str) {
        self.clear_cancel_slot();
        let idle = BenchStatus::default();
        self.status_tx.send_replace(idle.clone());
        let _ = self.progress_tx.send(BenchProgressEvent {
            kind: "failed".to_string(),
            status: idle,
            message: None,
            completed_run_id: None,
            error: Some(err.to_string()),
        });
    }
}

fn validate_request_bounds(req: &BenchRunRequest) -> Result<(), BenchStartError> {
    if let Some(r) = req.reps_override {
        if r == 0 || r > MAX_REPS {
            return Err(BenchStartError::BadRequest(format!(
                "reps_override must be between 1 and {MAX_REPS}"
            )));
        }
    }
    if let Some(d) = req.max_depth_override {
        if !(128..=MAX_DEPTH).contains(&d) {
            return Err(BenchStartError::BadRequest(format!(
                "max_depth_override must be between 128 and {MAX_DEPTH}"
            )));
        }
    }
    if let Some(ref notes) = req.notes {
        if notes.len() > 512 {
            return Err(BenchStartError::BadRequest(
                "notes must be 512 characters or fewer".to_string(),
            ));
        }
    }
    Ok(())
}

fn model_to_target_model(m: &ActiveModel) -> BenchTargetModel {
    let version = if m.engine == "ollama" {
        String::new()
    } else {
        m.version.clone()
    };
    let kv_cap = m
        .live
        .as_ref()
        .and_then(|l| l.kv_capacity)
        .filter(|&v| v > 0);
    BenchTargetModel {
        id: m.model.clone(),
        engine: m.engine.clone(),
        quant: m.quant.clone(),
        kv_quant: m.kv.clone(),
        context_len: kv_cap.or(m.context),
        kv_capacity: kv_cap,
        version,
        state: m.state.clone(),
    }
}

#[derive(Debug, Clone, Default)]
struct HwSample {
    phase: u8,
    vram_bytes: Option<i64>,
    ram_bytes: Option<i64>,
    ram_total_bytes: Option<i64>,
    temp_c: Option<i64>,
    power_w: Option<f64>,
    power_limit_w: Option<f64>,
    sm_clock_mhz: Option<i64>,
    pcie_rx_mb: Option<f64>,
    pcie_tx_mb: Option<f64>,
}

#[derive(Debug, Clone, Default)]
struct PointHwSummary {
    peak_vram_bytes: Option<i64>,
    decode_avg_power_w: Option<f64>,
}

#[derive(Debug, Clone, Default)]
struct RunHwSummary {
    vram_baseline_bytes: Option<i64>,
    peak_vram_bytes: Option<i64>,
    peak_ram_bytes: Option<i64>,
    ram_total_bytes: Option<i64>,
    peak_temp_c: Option<i64>,
    decode_avg_power_w: Option<f64>,
    power_limit_w: Option<f64>,
    sm_clock_mhz: Option<i64>,
    pcie_rx_mb: Option<f64>,
    pcie_tx_mb: Option<f64>,
}

struct HwSamplerHandle {
    samples: Arc<Mutex<Vec<HwSample>>>,
    stop_tx: watch::Sender<bool>,
    task: tokio::task::JoinHandle<()>,
}

impl HwSamplerHandle {
    fn spawn(prober: Arc<HardwareProber>, phase: Arc<AtomicU8>) -> Self {
        Self::spawn_with_probe(phase, Duration::from_millis(250), move |include_gpu| {
            if include_gpu {
                prober.probe()
            } else {
                prober.probe_host()
            }
        })
    }

    fn spawn_with_probe<F>(phase: Arc<AtomicU8>, poll_interval: Duration, probe: F) -> Self
    where
        F: Fn(bool) -> crate::models::HardwareSnapshot + Send + Sync + 'static,
    {
        let probe = Arc::new(probe);
        let samples: Arc<Mutex<Vec<HwSample>>> = Arc::new(Mutex::new(Vec::with_capacity(256)));
        let (stop_tx, mut stop_rx) = watch::channel(false);
        let samples_bg = samples.clone();
        let task = tokio::spawn(async move {
            let mut ticker = tokio::time::interval(poll_interval);
            loop {
                tokio::select! {
                    _ = ticker.tick() => {
                        let ph = phase.load(Ordering::Acquire);
                        let include_gpu = ph != PHASE_PREFILL;
                        let probe_bg = probe.clone();
                        if let Ok(snap) = tokio::task::spawn_blocking(move || probe_bg(include_gpu)).await {
                            let vram_sum: Option<i64> = if !snap.gpus.is_empty() {
                                let vals: Vec<i64> = snap.gpus.iter().filter_map(|g| g.vram_used).collect();
                                if vals.is_empty() { None } else { Some(vals.into_iter().sum()) }
                            } else {
                                snap.vram_used
                            };
                            let temp_max: Option<i64> = if !snap.gpus.is_empty() {
                                snap.gpus.iter().filter_map(|g| g.temp).max()
                            } else {
                                snap.gpu_temp
                            };
                            let power_sum: Option<f64> = if !snap.gpus.is_empty() {
                                let vals: Vec<f64> = snap.gpus.iter().filter_map(|g| g.power).collect();
                                if vals.is_empty() { None } else { Some(vals.into_iter().sum()) }
                            } else {
                                snap.gpu_power
                            };
                            let power_limit_sum: Option<f64> = if !snap.gpus.is_empty() {
                                let vals: Vec<f64> =
                                    snap.gpus.iter().filter_map(|g| g.power_limit).collect();
                                if vals.is_empty() {
                                    snap.gpu_power_limit
                                } else {
                                    Some(vals.into_iter().sum())
                                }
                            } else {
                                snap.gpu_power_limit
                            };
                            let sm_clock_max: Option<i64> = if !snap.gpus.is_empty() {
                                snap.gpus.iter().filter_map(|g| g.sm_clock).max().or(snap.sm_clock)
                            } else {
                                snap.sm_clock
                            };
                            let pcie_rx_max: Option<f64> = if !snap.gpus.is_empty() {
                                snap.gpus.iter().filter_map(|g| g.pcie_rx_mb).reduce(f64::max).or(snap.pcie_rx_mb)
                            } else {
                                snap.pcie_rx_mb
                            };
                            let pcie_tx_max: Option<f64> = if !snap.gpus.is_empty() {
                                snap.gpus.iter().filter_map(|g| g.pcie_tx_mb).reduce(f64::max).or(snap.pcie_tx_mb)
                            } else {
                                snap.pcie_tx_mb
                            };
                            if let Ok(mut buf) = samples_bg.lock() {
                                buf.push(HwSample {
                                    phase: ph,
                                    vram_bytes: vram_sum,
                                    ram_bytes: snap.ram_used,
                                    ram_total_bytes: snap.ram_total,
                                    temp_c: temp_max,
                                    power_w: power_sum,
                                    power_limit_w: power_limit_sum,
                                    sm_clock_mhz: sm_clock_max,
                                    pcie_rx_mb: pcie_rx_max,
                                    pcie_tx_mb: pcie_tx_max,
                                });
                            }
                        }
                    }
                    _ = stop_rx.changed() => {
                        if *stop_rx.borrow() {
                            break;
                        }
                    }
                }
            }
        });
        Self {
            samples,
            stop_tx,
            task,
        }
    }

    fn mark(&self) -> usize {
        self.samples.lock().map(|v| v.len()).unwrap_or(0)
    }

    fn slice_since(&self, start_idx: usize) -> PointHwSummary {
        let Ok(buf) = self.samples.lock() else {
            return PointHwSummary::default();
        };
        let slice = buf.get(start_idx..).unwrap_or(&[]);
        let peak_vram_bytes = slice.iter().filter_map(|s| s.vram_bytes).max();
        let decode_pwr: Vec<f64> = slice
            .iter()
            .filter(|s| s.phase == PHASE_DECODE)
            .filter_map(|s| s.power_w)
            .collect();
        let decode_avg_power_w = if !decode_pwr.is_empty() {
            mean_opt(decode_pwr.into_iter())
        } else {
            mean_opt(slice.iter().filter_map(|s| s.power_w))
        };
        PointHwSummary {
            peak_vram_bytes,
            decode_avg_power_w,
        }
    }

    async fn stop(self) -> RunHwSummary {
        let _ = self.stop_tx.send(true);
        let _ = self.task.await;
        let Ok(buf) = self.samples.lock() else {
            return RunHwSummary::default();
        };
        let vram_baseline_bytes = buf.first().and_then(|s| s.vram_bytes);
        let peak_vram_bytes = buf.iter().filter_map(|s| s.vram_bytes).max();
        let peak_ram_bytes = buf.iter().filter_map(|s| s.ram_bytes).max();
        let ram_total_bytes = buf.iter().filter_map(|s| s.ram_total_bytes).max();
        let peak_temp_c = buf.iter().filter_map(|s| s.temp_c).max();
        let decode_pwr: Vec<f64> = buf
            .iter()
            .filter(|s| s.phase == PHASE_DECODE)
            .filter_map(|s| s.power_w)
            .collect();
        let decode_avg_power_w = if !decode_pwr.is_empty() {
            mean_opt(decode_pwr.into_iter())
        } else {
            mean_opt(buf.iter().filter_map(|s| s.power_w))
        };
        fn max_f64<I: Iterator<Item = f64>>(mut it: I) -> Option<f64> {
            let mut acc: Option<f64> = None;
            for v in it.by_ref() {
                acc = Some(match acc {
                    Some(a) => a.max(v),
                    None => v,
                });
            }
            acc
        }
        let power_limit_w = max_f64(buf.iter().filter_map(|s| s.power_limit_w));
        let sm_clock_mhz = buf.iter().filter_map(|s| s.sm_clock_mhz).max();
        let pcie_rx_mb = max_f64(buf.iter().filter_map(|s| s.pcie_rx_mb));
        let pcie_tx_mb = max_f64(buf.iter().filter_map(|s| s.pcie_tx_mb));
        RunHwSummary {
            vram_baseline_bytes,
            peak_vram_bytes,
            peak_ram_bytes,
            ram_total_bytes,
            peak_temp_c,
            decode_avg_power_w,
            power_limit_w,
            sm_clock_mhz,
            pcie_rx_mb,
            pcie_tx_mb,
        }
    }
}

fn latest_peak_from_samples(samples: &Arc<Mutex<Vec<HwSample>>>) -> (Option<i64>, Option<i64>) {
    let Ok(buf) = samples.lock() else {
        return (None, None);
    };
    let pv = buf.iter().filter_map(|s| s.vram_bytes).max();
    let gt = buf.iter().rev().find_map(|s| s.temp_c);
    (pv, gt)
}

fn fresh_prefill_totals(
    spec: &BenchPointSpec,
    reps: &[(SseMeasurement, PointHwSummary)],
) -> (Option<f64>, Option<f64>) {
    let mut fresh_input_tokens = 0.0;
    let mut prefill_seconds = 0.0;
    let mut samples = 0usize;
    for (measurement, _) in reps {
        let (Some(prompt_tokens), Some(ttft_ms)) = (measurement.prompt_tokens, measurement.ttft_ms)
        else {
            continue;
        };
        if prompt_tokens <= 0 || ttft_ms <= 0 {
            continue;
        }
        // Cold nonces make zero cache reuse a safe fallback when an engine omits usage details.
        let cached_tokens = measurement
            .cached_tokens
            .or_else(|| (spec.cold_vs_warm == "cold").then_some(0));
        let Some(cached_tokens) = cached_tokens else {
            continue;
        };
        let fresh_tokens = (prompt_tokens - cached_tokens).max(0);
        if fresh_tokens == 0 {
            continue;
        }
        fresh_input_tokens += fresh_tokens as f64;
        prefill_seconds += ttft_ms as f64 / 1000.0;
        samples += 1;
    }
    if samples == 0 {
        (None, None)
    } else {
        (Some(fresh_input_tokens), Some(prefill_seconds))
    }
}

fn aggregate_point(
    seq: i64,
    spec: &BenchPointSpec,
    reps: &[(SseMeasurement, PointHwSummary)],
) -> BenchPoint {
    let pp_vals: Vec<f64> = reps.iter().filter_map(|(m, _)| m.pp_tps).collect();
    let tg_vals: Vec<f64> = reps.iter().filter_map(|(m, _)| m.tg_tps).collect();
    let ttft_vals: Vec<i64> = reps.iter().filter_map(|(m, _)| m.ttft_ms).collect();
    let ttfa_vals: Vec<i64> = reps.iter().filter_map(|(m, _)| m.ttfa_ms).collect();
    let prompt_vals: Vec<i64> = reps.iter().filter_map(|(m, _)| m.prompt_tokens).collect();
    let gen_vals: Vec<i64> = reps
        .iter()
        .filter_map(|(m, _)| m.completion_tokens)
        .collect();
    let cache_vals: Vec<f64> = reps
        .iter()
        .filter_map(|(m, _)| match (m.prompt_tokens, m.cached_tokens) {
            (Some(p), Some(c)) if p > 0 => Some((c.max(0) as f64 / p as f64) * 100.0),
            _ => None,
        })
        .collect();
    let pwr_vals: Vec<f64> = reps
        .iter()
        .filter_map(|(_, hw)| hw.decode_avg_power_w)
        .collect();

    let pp_mean = mean_opt(pp_vals.iter().copied()).map(round1);
    let pp_sd = stddev_opt(&pp_vals).map(round1);
    let tg_mean = mean_opt(tg_vals.iter().copied()).map(round1);
    let tg_sd = stddev_opt(&tg_vals).map(round1);
    let avg_power_w = mean_opt(pwr_vals.iter().copied()).map(round1);
    let tok_per_watt = match (tg_mean, avg_power_w) {
        (Some(t), Some(w)) if w > 1.0 => Some(((t / w) * 100.0).round() / 100.0),
        _ => None,
    };

    let ttfa_truncated = reps.iter().any(|(m, _)| m.ttfa_truncated) && ttfa_vals.is_empty();
    let itl_p50 = mean_opt(reps.iter().filter_map(|(m, _)| m.itl_p50_ms)).map(round1);
    let itl_p95 = mean_opt(reps.iter().filter_map(|(m, _)| m.itl_p95_ms)).map(round1);
    let tpot_ms = mean_opt(reps.iter().filter_map(|(m, _)| m.tpot_ms)).map(round1);
    let native_pp = mean_opt(reps.iter().filter_map(|(m, _)| m.native_pp_tps)).map(round1);
    let native_tg = mean_opt(reps.iter().filter_map(|(m, _)| m.native_tg_tps)).map(round1);
    let (fresh_input_tokens, prefill_seconds) = fresh_prefill_totals(spec, reps);
    let reasoning_chunks = reps
        .iter()
        .map(|(measurement, _)| measurement.reasoning_chunks)
        .sum::<usize>();
    let answer_chunks = reps
        .iter()
        .map(|(measurement, _)| measurement.answer_chunks)
        .sum::<usize>();

    let finish = reps
        .last()
        .map(|(m, _)| m.finish.clone())
        .unwrap_or_else(|| "stop".to_string());
    let finish_length = reps
        .iter()
        .any(|(measurement, _)| measurement.finish == "length");

    // Concurrency metrics: when spec.concurrency > 1, each rep is a set of parallel
    // streams. Report aggregate throughput (sum), per-stream average, and worst-case
    // TTFT under load.
    let mut extras = json!({
        "ttfa_truncated": ttfa_truncated,
        "finish_length": finish_length,
        "itl_p50_ms": itl_p50,
        "itl_p95_ms": itl_p95,
        "tpot_ms": tpot_ms,
        "native_pp_tps": native_pp,
        "native_tg_tps": native_tg,
        "fresh_input_tokens": fresh_input_tokens,
        "prefill_seconds": prefill_seconds,
        "reasoning_chunks": reasoning_chunks,
        "answer_chunks": answer_chunks,
    });
    if spec.concurrency > 1 {
        let stream_count = reps.len();
        // Wall-clock aggregates: total tokens divided by the batch's elapsed time.
        // Summing per-stream tg_tps would overstate serial/queued servers, because
        // each stream's tg_tps is measured over its own decode span.
        let wall_s = reps
            .iter()
            .map(|(m, _)| m.duration_ms)
            .max()
            .unwrap_or(0)
            .max(1) as f64
            / 1000.0;
        let total_gen_tokens: i64 = reps.iter().filter_map(|(m, _)| m.completion_tokens).sum();
        let aggregate_tg_tps = total_gen_tokens as f64 / wall_s;
        let total_prompt_tokens: i64 = reps.iter().filter_map(|(m, _)| m.prompt_tokens).sum();
        let max_ttft_s = ttft_vals.iter().max().copied().unwrap_or(0).max(1) as f64 / 1000.0;
        let aggregate_pp_tps = total_prompt_tokens as f64 / max_ttft_s;
        let ttft_under_load_ms = ttft_vals.iter().max().copied();
        extras["concurrency"] = json!(spec.concurrency);
        extras["stream_count"] = json!(stream_count);
        extras["aggregate_tg_tps"] = json!(round1(aggregate_tg_tps));
        extras["aggregate_pp_tps"] = json!(round1(aggregate_pp_tps));
        extras["per_stream_tg_tps"] = json!(tg_mean);
        extras["ttft_under_load_ms"] = json!(ttft_under_load_ms);
    }

    BenchPoint {
        seq,
        label: spec.label.to_string(),
        target_depth: spec.target_depth as i64,
        prompt_depth: median_i64(prompt_vals).unwrap_or(spec.target_depth as i64),
        gen_tokens: median_i64(gen_vals).unwrap_or(spec.gen_tokens as i64),
        cold_vs_warm: spec.cold_vs_warm.to_string(),
        reps: reps.len() as i64,
        pp_tps: pp_mean,
        pp_stddev: pp_sd,
        tg_tps: tg_mean,
        tg_stddev: tg_sd,
        ttft_ms: median_i64(ttft_vals),
        ttfa_ms: median_i64(ttfa_vals),
        cache_hit_pct: mean_opt(cache_vals.into_iter()).map(round1),
        peak_vram_bytes: reps.iter().filter_map(|(_, hw)| hw.peak_vram_bytes).max(),
        avg_power_w,
        tok_per_watt,
        // Concurrent streams run in one wall-clock batch (max), sequential reps add up (sum).
        duration_ms: Some(if spec.concurrency > 1 {
            reps.iter().map(|(m, _)| m.duration_ms).max().unwrap_or(0)
        } else {
            reps.iter().map(|(m, _)| m.duration_ms).sum()
        }),
        finish,
        extras,
    }
}

/// Sanitize a runtime target URL before exposing it via `/api/bench/suites` or MCP:
/// strips userinfo/query/path and redacts non-loopback hosts/LAN IPs so private
/// infrastructure endpoints are never leaked over HTTP/MCP.
pub fn sanitize_target_url_for_display(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let Ok(parsed) = reqwest::Url::parse(trimmed) else {
        return String::new();
    };
    let scheme = parsed.scheme();
    if !matches!(scheme, "http" | "https") {
        return String::new();
    }
    let Some(host) = parsed.host_str() else {
        return format!("{scheme}://<redacted>");
    };
    if crate::proxy::is_loopback_host(host) {
        let host_fmt = if host.contains(':') && !host.starts_with('[') {
            format!("[{host}]")
        } else {
            host.to_string()
        };
        match parsed.port() {
            Some(p) => format!("{scheme}://{host_fmt}:{p}"),
            None => format!("{scheme}://{host_fmt}"),
        }
    } else {
        format!("{scheme}://<redacted>")
    }
}

fn token_weighted_cold_prefill(cold_pts: &[&BenchPoint]) -> Option<f64> {
    if cold_pts.is_empty() {
        return None;
    }
    let mut fresh_input_tokens = 0.0;
    let mut prefill_seconds = 0.0;
    for point in cold_pts {
        let fresh = point
            .extras
            .get("fresh_input_tokens")
            .and_then(|value| value.as_f64())?;
        let seconds = point
            .extras
            .get("prefill_seconds")
            .and_then(|value| value.as_f64())?;
        if fresh <= 0.0 || seconds <= 0.0 {
            return None;
        }
        fresh_input_tokens += fresh;
        prefill_seconds += seconds;
    }
    (prefill_seconds > 0.0).then(|| round1(fresh_input_tokens / prefill_seconds))
}

#[allow(clippy::too_many_arguments)]
fn build_run_detail(
    plan: &ResolvedRunPlan,
    status: &str,
    source: &str,
    timing_source: &str,
    started_ts: i64,
    duration_ms: i64,
    hw_fp: String,
    hw_label: String,
    gpus: Vec<BenchGpuInfo>,
    cpu_model: String,
    ram_total_bytes: i64,
    os_arch: String,
    points: Vec<BenchPoint>,
    hw: &RunHwSummary,
    skipped_points: Vec<serde_json::Value>,
    error_msg: Option<&str>,
) -> BenchRunDetail {
    let cold_pts: Vec<&BenchPoint> = points.iter().filter(|p| p.cold_vs_warm == "cold").collect();
    let warm_pt = points.iter().find(|p| p.cold_vs_warm == "warm");
    let parked_pt = points.iter().find(|p| p.cold_vs_warm == "parked");

    let pp_vals: Vec<f64> = cold_pts.iter().filter_map(|p| p.pp_tps).collect();
    let tg_vals: Vec<f64> = cold_pts.iter().filter_map(|p| p.tg_tps).collect();
    let weighted_pp_tps = token_weighted_cold_prefill(&cold_pts);
    let pp_tps = weighted_pp_tps.or_else(|| mean_opt(pp_vals.iter().copied()).map(round1));
    let pp_tps_method = if weighted_pp_tps.is_some() {
        "token_weighted_cold"
    } else {
        "mean_cold_points"
    };
    let tg_tps = mean_opt(tg_vals.iter().copied()).map(round1);
    let pp_stddev = mean_opt(cold_pts.iter().filter_map(|p| p.pp_stddev)).map(round1);
    let tg_stddev = mean_opt(cold_pts.iter().filter_map(|p| p.tg_stddev)).map(round1);
    let ttft_ms = median_i64(cold_pts.iter().filter_map(|p| p.ttft_ms).collect());
    let ttfa_ms = median_i64(cold_pts.iter().filter_map(|p| p.ttfa_ms).collect());

    let avg_power_w = hw
        .decode_avg_power_w
        .or_else(|| mean_opt(points.iter().filter_map(|p| p.avg_power_w)))
        .map(round1);
    let tok_per_watt = match (tg_tps, avg_power_w) {
        (Some(t), Some(w)) if w > 1.0 => Some(((t / w) * 100.0).round() / 100.0),
        _ => None,
    };

    let mut warnings: Vec<&'static str> = Vec::new();
    let mut seen_w: HashSet<&'static str> = HashSet::new();
    if plan.concurrent_traffic && seen_w.insert("concurrent_traffic") {
        warnings.push("concurrent_traffic");
    }
    if hw.peak_temp_c.is_some_and(|t| t >= 83) && seen_w.insert("thermal_throttle") {
        warnings.push("thermal_throttle");
    }
    if let (Some(total), Some(peak)) = (hw.ram_total_bytes, hw.peak_ram_bytes) {
        if total > 0 && (total - peak) < 2 * 1024 * 1024 * 1024 && seen_w.insert("low_ram_headroom")
        {
            warnings.push("low_ram_headroom");
        }
    }

    let ttfa_truncated = points.iter().any(|p| {
        p.extras
            .get("ttfa_truncated")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
    });
    let reasoning_budget_warning = plan.reasoning_mode == "default"
        && points.iter().any(|point| {
            let truncated = point
                .extras
                .get("ttfa_truncated")
                .and_then(|value| value.as_bool())
                .unwrap_or(false);
            let reasoning_observed = point
                .extras
                .get("reasoning_chunks")
                .and_then(|value| value.as_u64())
                .unwrap_or(0)
                > 0;
            let length_limited = point
                .extras
                .get("finish_length")
                .and_then(|value| value.as_bool())
                .unwrap_or(false)
                || point.finish == "length";
            truncated || (reasoning_observed && length_limited)
        });
    if reasoning_budget_warning && seen_w.insert("reasoning_budget") {
        warnings.push("reasoning_budget");
    }
    let reasoning_chunks = points
        .iter()
        .filter_map(|point| {
            point
                .extras
                .get("reasoning_chunks")
                .and_then(|value| value.as_u64())
        })
        .sum::<u64>();
    let answer_chunks = points
        .iter()
        .filter_map(|point| {
            point
                .extras
                .get("answer_chunks")
                .and_then(|value| value.as_u64())
        })
        .sum::<u64>();
    let itl_p50_ms = mean_opt(
        cold_pts
            .iter()
            .filter_map(|p| p.extras.get("itl_p50_ms").and_then(|v| v.as_f64())),
    )
    .map(round1);
    let itl_p95_ms = mean_opt(
        cold_pts
            .iter()
            .filter_map(|p| p.extras.get("itl_p95_ms").and_then(|v| v.as_f64())),
    )
    .map(round1);
    let tpot_ms = mean_opt(
        cold_pts
            .iter()
            .filter_map(|p| p.extras.get("tpot_ms").and_then(|v| v.as_f64())),
    )
    .map(round1);

    let mut extras = json!({
        "reasoning_mode": plan.reasoning_mode,
        "pp_tps_method": pp_tps_method,
        "ttfa_truncated": ttfa_truncated,
        "reasoning_chunks": reasoning_chunks,
        "answer_chunks": answer_chunks,
        "itl_p50_ms": itl_p50_ms,
        "itl_p95_ms": itl_p95_ms,
        "tpot_ms": tpot_ms,
        "vram_baseline_bytes": hw.vram_baseline_bytes,
        "validity_warnings": warnings,
        "skipped_points": skipped_points,
        "temperature": 0.2,
        "seed": 42,
    });
    // Issue #2 metadata: request overrides + probed adapter/hardware fields, namespaced
    // under `extras.metadata` so they persist, export, and stay out of the way of core metrics.
    {
        let mut meta = serde_json::Map::new();
        if !plan.backend.trim().is_empty() {
            meta.insert("backend".into(), json!(plan.backend.trim()));
        }
        if !plan.driver_version.trim().is_empty() {
            meta.insert("driver_version".into(), json!(plan.driver_version.trim()));
        }
        if !plan.kv_quant_v.trim().is_empty() {
            meta.insert("kv_quant_v".into(), json!(plan.kv_quant_v.trim()));
        }
        if !plan.split_mode.trim().is_empty() {
            meta.insert("split_mode".into(), json!(plan.split_mode.trim()));
        }
        if let Some(v) = plan.tensor_parallel {
            meta.insert("tensor_parallel".into(), json!(v));
        }
        if let Some(v) = plan.pipeline_parallel {
            meta.insert("pipeline_parallel".into(), json!(v));
        }
        if let Some(v) = plan.n_batch {
            meta.insert("n_batch".into(), json!(v));
        }
        if let Some(v) = plan.n_ubatch {
            meta.insert("n_ubatch".into(), json!(v));
        }
        if let Some(v) = plan.expert_slots {
            meta.insert("expert_slots".into(), json!(v));
        }
        if let Some(v) = plan.expert_total {
            meta.insert("expert_total".into(), json!(v));
        }
        if let Some(v) = plan.ram_experts_mib {
            meta.insert("ram_experts_mib".into(), json!(v));
        }
        if let Some(v) = plan.params_total {
            meta.insert("params_total".into(), json!(v));
        }
        if let Some(v) = plan.params_active {
            meta.insert("params_active".into(), json!(v));
        }
        if let Some(v) = plan.model_size_bytes {
            meta.insert("model_size_bytes".into(), json!(v));
        }
        if let Some(ref vp) = plan.vram_parts {
            meta.insert(
                "vram_parts".into(),
                json!({ "experts": vp.experts, "kv": vp.kv, "other": vp.other }),
            );
        }
        if let Some(v) = hw.power_limit_w {
            meta.insert("power_limit_w".into(), json!(v));
        }
        if let Some(v) = hw.sm_clock_mhz {
            meta.insert("sm_clock_mhz".into(), json!(v));
        }
        if let Some(v) = hw.pcie_rx_mb {
            meta.insert("pcie_rx_mb".into(), json!(v));
        }
        if let Some(v) = hw.pcie_tx_mb {
            meta.insert("pcie_tx_mb".into(), json!(v));
        }
        if !meta.is_empty() {
            extras["metadata"] = serde_json::Value::Object(meta);
        }
    }
    if let Some(parked) = parked_pt {
        let cold_ttft = cold_pts.first().and_then(|p| p.ttft_ms);
        let warm_ttft = warm_pt.and_then(|p| p.ttft_ms);
        let parked_ttft = parked.ttft_ms;
        let warm_speedup_x = match (cold_ttft, warm_ttft) {
            (Some(c), Some(w)) if w > 0 => Some(((c as f64 / w as f64) * 10.0).round() / 10.0),
            _ => None,
        };
        let kv_evicted = parked.cache_hit_pct.map(|p| p < 50.0).unwrap_or_else(|| {
            match (warm_ttft, parked_ttft) {
                (Some(w), Some(pk)) if w > 0 => pk > w.saturating_mul(2),
                _ => false,
            }
        });
        extras["agent_cache"] = json!({
            "cold_ttft_ms": cold_ttft,
            "warm_ttft_ms": warm_ttft,
            "parked_ttft_ms": parked_ttft,
            "warm_speedup_x": warm_speedup_x,
            "parked_cache_hit_pct": parked.cache_hit_pct,
            "kv_evicted": kv_evicted,
        });
    }
    if let Some(err) = error_msg {
        extras["error"] = json!(crate::bench::export::sanitize_inline_text(err));
    }

    BenchRunDetail {
        run: BenchRun {
            id: plan.run_id.clone(),
            schema_version: BENCH_SCHEMA_VERSION.to_string(),
            ts: started_ts,
            status: status.to_string(),
            source: source.to_string(),
            timing_source: timing_source.to_string(),
            suite_id: plan.suite.id.to_string(),
            suite_version: plan.suite.version,
            import_hash: None,
            model: plan.model.clone(),
            quant: plan.quant.clone(),
            kv_quant: plan.kv_quant.clone(),
            flash_attn: plan.flash_attn,
            context_len: plan.context_len,
            engine: plan.engine.clone(),
            engine_version: plan.engine_version.clone(),
            speculative_mode: plan.speculative_mode.clone(),
            harness: plan.suite.locked_harness.to_string(),
            session_key: String::new(),
            hardware_fingerprint: hw_fp,
            hardware_label: hw_label,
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
            cache_hit_pct: warm_pt.and_then(|p| p.cache_hit_pct),
            warm_ttft_ms: warm_pt.and_then(|p| p.ttft_ms),
            peak_vram_bytes: hw
                .peak_vram_bytes
                .or_else(|| points.iter().filter_map(|p| p.peak_vram_bytes).max()),
            peak_ram_bytes: hw.peak_ram_bytes,
            peak_temp_c: hw.peak_temp_c,
            avg_power_w,
            tok_per_watt,
            duration_ms: Some(duration_ms),
            notes: plan.notes.clone(),
            tags: plan.tags.clone(),
            extras,
        },
        points,
    }
}

fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

fn mean_opt(iter: impl Iterator<Item = f64>) -> Option<f64> {
    let mut sum = 0.0;
    let mut n = 0usize;
    for v in iter {
        if v.is_finite() {
            sum += v;
            n += 1;
        }
    }
    if n == 0 {
        None
    } else {
        Some(sum / n as f64)
    }
}

fn stddev_opt(vals: &[f64]) -> Option<f64> {
    if vals.len() < 2 {
        return None;
    }
    let m = mean_opt(vals.iter().copied())?;
    let var = vals.iter().map(|v| (v - m).powi(2)).sum::<f64>() / (vals.len() - 1) as f64;
    Some(var.sqrt())
}

fn median_i64(mut vals: Vec<i64>) -> Option<i64> {
    if vals.is_empty() {
        return None;
    }
    vals.sort_unstable();
    let mid = vals.len() / 2;
    if vals.len() % 2 == 1 {
        Some(vals[mid])
    } else {
        Some((vals[mid - 1] + vals[mid]) / 2)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{GhntConfig, HardwareConfig};
    use axum::body::Body;
    use axum::extract::State;
    use axum::http::HeaderMap;
    use axum::response::Response;
    use axum::routing::post;
    use axum::{Json, Router};
    use std::sync::atomic::{AtomicUsize, Ordering as AOrd};

    #[derive(Clone)]
    struct MockState {
        mode: String,
        nonces: Arc<Mutex<Vec<String>>>,
        prompts_seen: Arc<Mutex<Vec<String>>>,
        messages_seen: Arc<Mutex<Vec<Vec<serde_json::Value>>>>,
        call_count: Arc<AtomicUsize>,
    }

    async fn mock_completions(
        State(st): State<MockState>,
        headers: HeaderMap,
        Json(body): Json<serde_json::Value>,
    ) -> Response {
        assert_eq!(
            headers.get("x-ghnt-client").and_then(|v| v.to_str().ok()),
            Some("ghnt-bench")
        );
        let messages = body["messages"].as_array().cloned().unwrap_or_default();
        st.messages_seen.lock().unwrap().push(messages.clone());
        let prompt = messages
            .iter()
            .map(|message| message["content"].as_str().unwrap_or(""))
            .collect::<String>();
        st.prompts_seen.lock().unwrap().push(prompt.clone());
        if let Some(rest) = prompt.strip_prefix("[bench-nonce:") {
            if let Some(end) = rest.find(']') {
                st.nonces.lock().unwrap().push(rest[..end].to_string());
            }
        }
        let n = st.call_count.fetch_add(1, AOrd::SeqCst);
        let prompt_toks = 40 + (prompt.len() as i64 / 5);
        let max_toks = body["max_tokens"].as_i64().unwrap_or(16);

        if st.mode == "overflow_at_8k" && prompt_toks > 6000 {
            return Response::builder()
                .status(400)
                .header("content-type", "application/json")
                .body(Body::from(
                    r#"{"error":"prompt exceeds maximum context length n_ctx=6144"}"#,
                ))
                .unwrap();
        }

        let is_agent_cached = st.mode == "agent_cache"
            && prompt.starts_with("[bench-agent:")
            && (prompt.contains("Turn 2") || prompt.contains("Turn 3"));
        let cached_toks = if is_agent_cached {
            (prompt_toks as f64 * 0.95) as i64
        } else {
            0
        };

        let mode = st.mode.clone();
        let (tx, rx) = tokio::sync::mpsc::channel::<Result<String, std::io::Error>>(32);
        tokio::spawn(async move {
            if mode == "slow_cancel" && n >= 3 {
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
            if mode == "reasoning_truncated" && max_toks >= 64 {
                for i in 0..8 {
                    tokio::time::sleep(Duration::from_millis(4)).await;
                    let chunk = json!({
                        "choices": [{"index": 0, "delta": {"reasoning_content": format!("step{i} ")}, "finish_reason": null}]
                    });
                    if tx.send(Ok(format!("data: {chunk}\n\n"))).await.is_err() {
                        return;
                    }
                }
                let fin = json!({
                    "choices": [{"index": 0, "delta": {}, "finish_reason": "length"}],
                    "usage": {"prompt_tokens": prompt_toks, "completion_tokens": max_toks}
                });
                let _ = tx.send(Ok(format!("data: {fin}\n\n"))).await;
                let _ = tx.send(Ok("data: [DONE]\n\n".to_string())).await;
                return;
            }

            // Normal reasoning + answer stream (cold is slower than cached warm/parked)
            tokio::time::sleep(Duration::from_millis(if is_agent_cached { 4 } else { 14 })).await;
            let r1 = json!({
                "choices": [{"index": 0, "delta": {"reasoning_content": "thinking "}, "finish_reason": null}]
            });
            if tx.send(Ok(format!("data: {r1}\n\n"))).await.is_err() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(8)).await;
            for i in 0..6 {
                tokio::time::sleep(Duration::from_millis(3)).await;
                let a = json!({
                    "choices": [{"index": 0, "delta": {"content": format!("word{i} ")}, "finish_reason": null}]
                });
                if tx.send(Ok(format!("data: {a}\n\n"))).await.is_err() {
                    return;
                }
            }
            let fin = json!({
                "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}],
                "usage": {
                    "prompt_tokens": prompt_toks,
                    "completion_tokens": max_toks.min(64),
                    "prompt_tokens_details": {"cached_tokens": cached_toks}
                }
            });
            let _ = tx.send(Ok(format!("data: {fin}\n\n"))).await;
            let _ = tx.send(Ok("data: [DONE]\n\n".to_string())).await;
        });

        let stream = tokio_stream::wrappers::ReceiverStream::new(rx);
        Response::builder()
            .status(200)
            .header("content-type", "text/event-stream")
            .body(Body::from_stream(stream))
            .unwrap()
    }

    async fn spawn_mock_openai(mode: &str) -> (String, MockState) {
        let st = MockState {
            mode: mode.to_string(),
            nonces: Arc::new(Mutex::new(Vec::new())),
            prompts_seen: Arc::new(Mutex::new(Vec::new())),
            messages_seen: Arc::new(Mutex::new(Vec::new())),
            call_count: Arc::new(AtomicUsize::new(0)),
        };
        let app = Router::new()
            .route("/v1/chat/completions", post(mock_completions))
            .with_state(st.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        (format!("http://127.0.0.1:{}", addr.port()), st)
    }

    #[tokio::test]
    async fn live_runner_measures_reasoning_ttfa_nonces_and_busy_lock() {
        let (url, mock) = spawn_mock_openai("normal").await;
        let cfg = GhntConfig {
            in_memory: true,
            hardware: HardwareConfig {
                enabled: false,
                nvidia_smi: false,
                host_proc: false,
            },
            ..Default::default()
        };
        let store = Arc::new(UsageStore::open(&cfg, true).unwrap());
        let hw = Arc::new(HardwareProber::new(&cfg.hardware));
        let coord = Arc::new(BenchCoordinator::new(
            store.clone(),
            None,
            hw,
            BenchPolicy::default(),
        ));

        let req = BenchRunRequest {
            suite_id: "quick".to_string(),
            target: Some(url.clone()),
            model: Some("test-model-32b".to_string()),
            quant: Some("Q4_K_M".to_string()),
            kv_quant: Some("fp8".to_string()),
            reps_override: Some(2),
            ..Default::default()
        };
        let (_cancel_tx, cancel_rx) = watch::channel(false);
        let detail = coord.run_sync(req, None, cancel_rx).await.unwrap();

        assert_eq!(detail.run.status, "completed");
        assert_eq!(detail.run.harness, "none");
        assert_eq!(detail.points.len(), 2);
        assert!(detail.run.tg_tps.unwrap() > 0.0);
        assert!(detail.run.pp_tps.unwrap() > 0.0);
        assert!(detail.run.ttft_ms.unwrap() > 0);
        assert!(detail.run.ttfa_ms.unwrap() >= detail.run.ttft_ms.unwrap());

        // Cold reps must have unique byte-0 nonces
        let nonces = mock.nonces.lock().unwrap().clone();
        let unique: HashSet<_> = nonces.iter().cloned().collect();
        assert_eq!(nonces.len(), unique.len(), "cold nonces must be unique");

        let messages = mock.messages_seen.lock().unwrap().clone();
        let structured: Vec<_> = messages
            .iter()
            .filter(|messages| {
                messages.len() == 2
                    && messages[0]["role"] == "system"
                    && messages[1]["role"] == "user"
            })
            .collect();
        assert!(
            structured.len() >= 2,
            "live benchmark requests must use system + user messages"
        );
        assert!(structured.iter().all(|messages| messages[0]["content"]
            .as_str()
            .is_some_and(|content| content.starts_with("[bench-nonce:"))));
        assert_eq!(
            detail.run.extras["pp_tps_method"],
            json!("token_weighted_cold")
        );

        // Persisted in store
        let loaded = store.get_bench_run(&detail.run.id).unwrap().unwrap();
        assert_eq!(loaded.points.len(), 2);
    }

    #[tokio::test]
    async fn live_runner_flags_ttfa_truncated_when_reasoning_exhausts_budget() {
        let (url, _mock) = spawn_mock_openai("reasoning_truncated").await;
        let cfg = GhntConfig {
            in_memory: true,
            hardware: HardwareConfig {
                enabled: false,
                nvidia_smi: false,
                host_proc: false,
            },
            ..Default::default()
        };
        let store = Arc::new(UsageStore::open(&cfg, true).unwrap());
        let hw = Arc::new(HardwareProber::new(&cfg.hardware));
        let coord = Arc::new(BenchCoordinator::new(
            store,
            None,
            hw,
            BenchPolicy::default(),
        ));

        let req = BenchRunRequest {
            suite_id: "quick".to_string(),
            target: Some(url),
            model: Some("thinker-9b".to_string()),
            reps_override: Some(1),
            ..Default::default()
        };
        let (_tx, rx) = watch::channel(false);
        let detail = coord.run_sync(req, None, rx).await.unwrap();
        assert_eq!(detail.run.extras["ttfa_truncated"], json!(true));
        assert!(detail.points[0].ttfa_ms.is_none());
        assert_eq!(detail.points[0].extras["ttfa_truncated"], json!(true));
        assert!(
            detail.points[0].extras["reasoning_chunks"]
                .as_u64()
                .unwrap()
                > 0
        );
        assert_eq!(detail.points[0].extras["answer_chunks"], json!(0));
        assert!(detail.run.extras["validity_warnings"]
            .as_array()
            .unwrap()
            .contains(&json!("reasoning_budget")));
    }

    #[tokio::test]
    async fn single_flight_returns_busy_and_cancel_discards_zero_point_run() {
        let (url, _mock) = spawn_mock_openai("slow_cancel").await;
        let cfg = GhntConfig {
            in_memory: true,
            hardware: HardwareConfig {
                enabled: false,
                nvidia_smi: false,
                host_proc: false,
            },
            ..Default::default()
        };
        let store = Arc::new(UsageStore::open(&cfg, true).unwrap());
        let hw = Arc::new(HardwareProber::new(&cfg.hardware));
        let coord = Arc::new(BenchCoordinator::new(
            store.clone(),
            None,
            hw,
            BenchPolicy::default(),
        ));

        let req = BenchRunRequest {
            suite_id: "quick".to_string(),
            target: Some(url.clone()),
            model: Some("slow-model".to_string()),
            reps_override: Some(1),
            ..Default::default()
        };
        let ack = coord.start_run(req.clone(), None).await.unwrap();
        assert!(ack.status.running);

        // Concurrent second run must fail with Busy (409)
        let second = coord.start_run(req, None).await;
        assert!(matches!(second, Err(BenchStartError::Busy(_))));

        // Cancel quickly while first point is still running -> 0 completed points -> discarded!
        tokio::time::sleep(Duration::from_millis(80)).await;
        assert!(coord.request_cancel());
        for _ in 0..40 {
            if !coord.status().running {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(!coord.status().running);
        assert!(store.get_bench_run(&ack.run_id).unwrap().is_none());
    }

    #[tokio::test]
    async fn context_sweep_stops_gracefully_on_http_400_context_overflow() {
        let (url, _mock) = spawn_mock_openai("overflow_at_8k").await;
        let cfg = GhntConfig {
            in_memory: true,
            hardware: HardwareConfig {
                enabled: false,
                nvidia_smi: false,
                host_proc: false,
            },
            ..Default::default()
        };
        let store = Arc::new(UsageStore::open(&cfg, true).unwrap());
        let hw = Arc::new(HardwareProber::new(&cfg.hardware));
        let coord = Arc::new(BenchCoordinator::new(
            store,
            None,
            hw,
            BenchPolicy::default(),
        ));

        let req = BenchRunRequest {
            suite_id: "context-sweep".to_string(),
            target: Some(url),
            model: Some("ctx-capped-8b".to_string()),
            reps_override: Some(1),
            ..Default::default()
        };
        let (_tx, rx) = watch::channel(false);
        let detail = coord.run_sync(req, None, rx).await.unwrap();
        assert_eq!(detail.run.status, "completed");
        assert_eq!(detail.points.len(), 2);
        assert_eq!(detail.points[0].target_depth, 512);
        assert_eq!(detail.points[1].target_depth, 4096);
        let skipped = detail.run.extras["skipped_points"].as_array().unwrap();
        assert!(!skipped.is_empty());
        assert_eq!(skipped[0]["label"], "pp8192");
    }

    #[tokio::test]
    async fn agent_cache_runs_cold_warm_side_and_parked_with_sim_harness() {
        let (url, mock) = spawn_mock_openai("agent_cache").await;
        let cfg = GhntConfig {
            in_memory: true,
            hardware: HardwareConfig {
                enabled: false,
                nvidia_smi: false,
                host_proc: false,
            },
            ..Default::default()
        };
        let store = Arc::new(UsageStore::open(&cfg, true).unwrap());
        let hw = Arc::new(HardwareProber::new(&cfg.hardware));
        let coord = Arc::new(BenchCoordinator::new(
            store,
            None,
            hw,
            BenchPolicy::default(),
        ));

        let req = BenchRunRequest {
            suite_id: "agent-cache".to_string(),
            target: Some(url),
            model: Some("agent-model-32b".to_string()),
            max_depth_override: Some(2048),
            ..Default::default()
        };
        let (_tx, rx) = watch::channel(false);
        let detail = coord.run_sync(req, None, rx).await.unwrap();
        assert_eq!(detail.run.status, "completed");
        assert_eq!(detail.run.harness, "sim:agent-cache");
        assert_eq!(detail.points.len(), 3);
        assert_eq!(detail.points[0].cold_vs_warm, "cold");
        assert_eq!(detail.points[1].cold_vs_warm, "warm");
        assert_eq!(detail.points[2].cold_vs_warm, "parked");
        assert!(detail.points[1].cache_hit_pct.unwrap_or(0.0) > 80.0);
        assert!(detail.points[2].cache_hit_pct.unwrap_or(0.0) > 80.0);
        assert_eq!(detail.run.extras["agent_cache"]["kv_evicted"], json!(false));

        let messages = mock.messages_seen.lock().unwrap().clone();
        let agent_messages: Vec<_> = messages
            .iter()
            .filter(|messages| {
                messages.len() == 2
                    && messages[0]["role"] == "system"
                    && messages[0]["content"]
                        .as_str()
                        .is_some_and(|content| content.starts_with("[bench-agent:"))
            })
            .collect();
        assert_eq!(agent_messages.len(), 3);
        assert!(agent_messages
            .windows(2)
            .all(|pair| pair[0][0]["content"] == pair[1][0]["content"]));
        assert!(agent_messages
            .iter()
            .enumerate()
            .all(|(turn, messages)| messages[1]["content"]
                .as_str()
                .is_some_and(|content| content.contains(&format!("Turn {}", turn + 1)))));

        let prompts = mock.prompts_seen.lock().unwrap().clone();
        let idx_t1 = prompts
            .iter()
            .position(|p| p.contains("User (Turn 1)"))
            .unwrap();
        let idx_t2 = prompts
            .iter()
            .position(|p| p.contains("User (Turn 2)"))
            .unwrap();
        let idx_side = prompts
            .iter()
            .position(|p| p.starts_with("[bench-side:"))
            .unwrap();
        let idx_t3 = prompts
            .iter()
            .position(|p| p.contains("User (Turn 3)"))
            .unwrap();
        assert!(idx_t1 < idx_t2 && idx_t2 < idx_side && idx_side < idx_t3);

        let prefix_len = prompts[idx_t1].find("\n\nUser (Turn 1)").unwrap();
        assert_eq!(
            &prompts[idx_t1][..prefix_len],
            &prompts[idx_t2][..prefix_len]
        );
        assert_eq!(
            &prompts[idx_t1][..prefix_len],
            &prompts[idx_t3][..prefix_len]
        );
    }

    #[tokio::test]
    async fn hardware_sampler_skips_gpu_probes_during_prefill() {
        let phase = Arc::new(AtomicU8::new(PHASE_PREFILL));
        let calls = Arc::new(Mutex::new(Vec::new()));
        let calls_bg = calls.clone();
        let sampler = HwSamplerHandle::spawn_with_probe(
            phase.clone(),
            Duration::from_millis(10),
            move |include_gpu| {
                calls_bg.lock().unwrap().push(include_gpu);
                crate::models::HardwareSnapshot::default()
            },
        );

        tokio::time::sleep(Duration::from_millis(50)).await;
        phase.store(PHASE_DECODE, Ordering::Release);
        tokio::time::sleep(Duration::from_millis(50)).await;
        sampler.stop().await;

        let calls = calls.lock().unwrap().clone();
        assert!(calls.contains(&false), "prefill must use host-only probes");
        assert!(calls.contains(&true), "decode must retain GPU probes");
    }

    fn prefill_measurement(
        prompt_tokens: i64,
        cached_tokens: Option<i64>,
        ttft_ms: i64,
        pp_tps: f64,
    ) -> SseMeasurement {
        SseMeasurement {
            prompt_tokens: Some(prompt_tokens),
            completion_tokens: Some(1),
            cached_tokens,
            ttft_ms: Some(ttft_ms),
            ttfa_ms: None,
            ttfa_truncated: false,
            tg_tps: Some(1.0),
            pp_tps: Some(pp_tps),
            itl_p50_ms: None,
            itl_p95_ms: None,
            tpot_ms: None,
            duration_ms: ttft_ms,
            finish: "stop".to_string(),
            native_pp_tps: None,
            native_tg_tps: None,
            reasoning_chunks: 0,
            answer_chunks: 1,
        }
    }

    #[test]
    fn prefill_headline_uses_token_weighted_cold_totals() {
        let spec = |depth| BenchPointSpec {
            label: "cold",
            target_depth: depth,
            gen_tokens: 128,
            cold_vs_warm: "cold",
            reps: 1,
            concurrency: 1,
        };
        let first = aggregate_point(
            0,
            &spec(512),
            &[(
                prefill_measurement(1_000, Some(0), 1_000, 1_000.0),
                PointHwSummary::default(),
            )],
        );
        let second = aggregate_point(
            1,
            &spec(8192),
            &[(
                prefill_measurement(10_000, Some(1_000), 3_000, 3_000.0),
                PointHwSummary::default(),
            )],
        );

        assert_eq!(first.extras["fresh_input_tokens"], json!(1_000.0));
        assert_eq!(first.extras["prefill_seconds"], json!(1.0));
        assert_eq!(second.extras["fresh_input_tokens"], json!(9_000.0));
        assert_eq!(second.extras["prefill_seconds"], json!(3.0));
        assert_eq!(
            token_weighted_cold_prefill(&[&first, &second]),
            Some(2_500.0)
        );

        let warm_spec = BenchPointSpec {
            cold_vs_warm: "warm",
            ..spec(8192)
        };
        let warm = aggregate_point(
            2,
            &warm_spec,
            &[(
                prefill_measurement(10_000, None, 100, 100_000.0),
                PointHwSummary::default(),
            )],
        );
        assert!(warm.extras["fresh_input_tokens"].is_null());

        let mut length_limited_rep = prefill_measurement(1_000, Some(0), 1_000, 1_000.0);
        length_limited_rep.finish = "length".to_string();
        length_limited_rep.reasoning_chunks = 1;
        let mixed = aggregate_point(
            3,
            &spec(512),
            &[
                (length_limited_rep, PointHwSummary::default()),
                (
                    prefill_measurement(1_000, Some(0), 1_000, 1_000.0),
                    PointHwSummary::default(),
                ),
            ],
        );
        assert!(mixed.extras["finish_length"].as_bool().unwrap());
    }

    fn metadata_test_plan() -> ResolvedRunPlan {
        ResolvedRunPlan {
            run_id: "metadata-test".to_string(),
            suite: crate::bench::find_suite("quick").unwrap(),
            target_url: "http://127.0.0.1:8080".to_string(),
            pinned: crate::bench::client::ValidatedTarget {
                base_url: "http://127.0.0.1:8080".to_string(),
                host: "127.0.0.1".to_string(),
                pinned_addrs: Vec::new(),
            },
            model: "test-model".to_string(),
            engine: "openai-compat".to_string(),
            engine_version: String::new(),
            quant: String::new(),
            kv_quant: String::new(),
            flash_attn: None,
            context_len: None,
            kv_capacity: None,
            speculative_mode: String::new(),
            reasoning_mode: "default".to_string(),
            reps_override: None,
            max_depth_override: None,
            notes: String::new(),
            tags: Vec::new(),
            api_key: None,
            concurrent_traffic: false,
            engine_explicit: false,
            engine_version_explicit: false,
            quant_explicit: false,
            kv_quant_explicit: false,
            context_len_explicit: false,
            backend: String::new(),
            driver_version: String::new(),
            kv_quant_v: String::new(),
            split_mode: String::new(),
            tensor_parallel: None,
            pipeline_parallel: None,
            n_batch: None,
            n_ubatch: None,
            expert_slots: None,
            expert_total: None,
            ram_experts_mib: None,
            params_total: None,
            params_active: None,
            model_size_bytes: None,
            vram_parts: None,
        }
    }

    fn metadata_test_active() -> ActiveModel {
        let mut active = ActiveModel::new("test-model", "strata", "basalt");
        active.version = "0.12.0".to_string();
        active.quant = "MXFP4".to_string();
        active.kv = "fp8".to_string();
        active.context = Some(262_144);
        active.params_total = Some(35_000_000_000);
        active.params_active = Some(3_000_000_000);
        active.model_size_bytes = Some(20_000_000_000);
        active.expert_slots = Some(8);
        active.expert_total = Some(8);
        active.ram_experts_mib = Some(4096);
        active.hardware = Some(crate::models::HardwareSnapshot {
            vram_parts: Some(crate::models::VramParts {
                experts: 7000,
                kv: 2000,
                other: 5000,
            }),
            ..Default::default()
        });
        active.live = Some(crate::models::LivePhase {
            kv_capacity: Some(131_072),
            ..Default::default()
        });
        active
    }

    #[test]
    fn metadata_backfill_uses_live_model_fields() {
        let mut plan = metadata_test_plan();
        let active = metadata_test_active();
        assert!(plan.metadata_refresh_needed());

        plan.backfill_metadata(&active);

        assert_eq!(plan.engine, "basalt");
        assert_eq!(plan.engine_version, "0.12.0");
        assert_eq!(plan.quant, "MXFP4");
        assert_eq!(plan.kv_quant, "fp8");
        assert_eq!(plan.context_len, Some(131_072));
        assert_eq!(plan.kv_capacity, Some(131_072));
        assert_eq!(plan.params_total, Some(35_000_000_000));
        assert_eq!(plan.params_active, Some(3_000_000_000));
        assert_eq!(plan.model_size_bytes, Some(20_000_000_000));
        assert_eq!(plan.expert_slots, Some(8));
        assert_eq!(plan.expert_total, Some(8));
        assert_eq!(plan.ram_experts_mib, Some(4096));
        assert_eq!(plan.vram_parts.as_ref().map(|p| p.experts), Some(7000));
        assert!(!plan.metadata_refresh_needed());
    }

    #[test]
    fn metadata_backfill_preserves_explicit_request_flags() {
        let mut plan = metadata_test_plan();
        plan.engine = "custom-engine".to_string();
        plan.engine_explicit = true;
        plan.engine_version = "custom-version".to_string();
        plan.engine_version_explicit = true;
        plan.quant = "Q4_K_M".to_string();
        plan.quant_explicit = true;
        plan.kv_quant = "q8_0".to_string();
        plan.kv_quant_explicit = true;
        plan.context_len = Some(4096);
        plan.context_len_explicit = true;
        plan.kv_capacity = Some(8192);

        plan.backfill_metadata(&metadata_test_active());

        assert_eq!(plan.engine, "custom-engine");
        assert_eq!(plan.engine_version, "custom-version");
        assert_eq!(plan.quant, "Q4_K_M");
        assert_eq!(plan.kv_quant, "q8_0");
        assert_eq!(plan.context_len, Some(4096));
        assert_eq!(plan.kv_capacity, Some(8192));
    }

    #[test]
    fn metadata_backfill_does_not_use_ollama_parameter_size_as_version() {
        let mut plan = metadata_test_plan();
        let mut active = metadata_test_active();
        active.engine = "ollama".to_string();
        active.version = "32B".to_string();

        plan.backfill_metadata(&active);

        assert_eq!(plan.engine, "ollama");
        assert!(plan.engine_version.is_empty());
    }

    #[test]
    fn build_run_detail_persists_issue2_metadata_into_extras() {
        let mut plan = metadata_test_plan();
        plan.backend = "CUDA".to_string();
        plan.driver_version = "550.54.14".to_string();
        plan.kv_quant_v = "q4_0".to_string();
        plan.split_mode = "layer".to_string();
        plan.tensor_parallel = Some(2);
        plan.pipeline_parallel = Some(1);
        plan.n_batch = Some(512);
        plan.n_ubatch = Some(256);
        plan.expert_slots = Some(8);
        plan.expert_total = Some(8);
        plan.ram_experts_mib = Some(4096);
        plan.params_total = Some(35_000_000_000);
        plan.params_active = Some(3_000_000_000);
        plan.model_size_bytes = Some(20_000_000_000);
        plan.vram_parts = Some(crate::models::VramParts {
            experts: 7000,
            kv: 2000,
            other: 5000,
        });

        let hw = RunHwSummary {
            power_limit_w: Some(360.0),
            sm_clock_mhz: Some(2640),
            pcie_rx_mb: Some(12.5),
            pcie_tx_mb: Some(9.5),
            ..Default::default()
        };

        let detail = build_run_detail(
            &plan,
            "completed",
            "synthetic_runner",
            "client_sse",
            1_798_286_400,
            1000,
            "fp".to_string(),
            "label".to_string(),
            vec![],
            "cpu".to_string(),
            0,
            "os".to_string(),
            vec![],
            &hw,
            vec![],
            None,
        );
        let meta = &detail.run.extras["metadata"];
        assert_eq!(meta["backend"], json!("CUDA"));
        assert_eq!(meta["driver_version"], json!("550.54.14"));
        assert_eq!(meta["kv_quant_v"], json!("q4_0"));
        assert_eq!(meta["split_mode"], json!("layer"));
        assert_eq!(meta["tensor_parallel"], json!(2));
        assert_eq!(meta["pipeline_parallel"], json!(1));
        assert_eq!(meta["n_batch"], json!(512));
        assert_eq!(meta["n_ubatch"], json!(256));
        assert_eq!(meta["expert_slots"], json!(8));
        assert_eq!(meta["expert_total"], json!(8));
        assert_eq!(meta["ram_experts_mib"], json!(4096));
        assert_eq!(meta["params_total"], json!(35_000_000_000i64));
        assert_eq!(meta["params_active"], json!(3_000_000_000i64));
        assert_eq!(meta["model_size_bytes"], json!(20_000_000_000i64));
        assert_eq!(meta["vram_parts"]["experts"], json!(7000));
        assert_eq!(meta["vram_parts"]["kv"], json!(2000));
        assert_eq!(meta["power_limit_w"], json!(360.0));
        assert_eq!(meta["sm_clock_mhz"], json!(2640));
        assert_eq!(meta["pcie_rx_mb"], json!(12.5));
        assert_eq!(meta["pcie_tx_mb"], json!(9.5));
    }

    #[test]
    fn build_run_detail_omits_empty_metadata() {
        let plan = metadata_test_plan();
        let hw = RunHwSummary::default();
        let detail = build_run_detail(
            &plan,
            "completed",
            "synthetic_runner",
            "client_sse",
            1_798_286_400,
            1000,
            "fp".to_string(),
            "label".to_string(),
            vec![],
            "cpu".to_string(),
            0,
            "os".to_string(),
            vec![],
            &hw,
            vec![],
            None,
        );
        assert!(detail.run.extras.get("metadata").is_none());
    }

    #[test]
    fn sanitize_target_url_preserves_loopback_and_redacts_lan_and_userinfo() {
        assert_eq!(
            sanitize_target_url_for_display("http://127.0.0.1:8081/v1"),
            "http://127.0.0.1:8081"
        );
        assert_eq!(
            sanitize_target_url_for_display("http://user:pass@localhost:11434/api"),
            "http://localhost:11434"
        );
        assert_eq!(
            sanitize_target_url_for_display("http://[::1]:8000"),
            "http://[::1]:8000"
        );
        assert_eq!(
            sanitize_target_url_for_display("http://192.168.1.50:8081"),
            "http://<redacted>"
        );
        assert_eq!(
            sanitize_target_url_for_display("https://secret:tok@gpu-box.internal:8443/v1"),
            "https://<redacted>"
        );
    }
}
