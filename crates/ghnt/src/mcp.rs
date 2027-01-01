//! Model Context Protocol (MCP) server for GHNT.
//!
//! Shares one zero-dependency JSON-RPC 2.0 core across:
//! - Stdio transport (`ghnt mcp`) for local coding agents (Claude Code, Cursor, OpenCode, Codex)
//! - Streamable HTTP transport (`POST /mcp` on `ghnt serve`, loopback-guarded)
//!
//! Privacy invariant: strictly metadata-only (prompt and completion text are never stored or returned).
//! Safety invariant: read-only by default; benchmark execution (`ghnt_bench_action`) is hidden and
//! refused unless explicitly opted in (`--allow-bench` / `[mcp] allow_bench = true`) and allowed by
//! server policy (never bypasses `--read-only`, `--no-bench-trigger`, or non-loopback restrictions).

use crate::adapters::hardware::HardwareProber;
use crate::adapters::RuntimeCoordinator;
use crate::bench::export::{
    sanitize_bench_detail, sanitize_bench_run, sanitize_point, to_reddit_markdown,
};
use crate::bench::runner::{BenchCoordinator, BenchStartError};
use crate::bench::{
    builtin_suite_infos, BenchLeaderboardQuery, BenchListFilter, BenchRunDetail, BenchRunRequest,
    CaptureSessionRequest, SUITE_QUICK_ID, SUITE_STANDARD_ID,
};
use crate::demo::DemoRuntimeEngine;
use crate::models::{HardwareSnapshot, LiveRuntime, RecentWindowStats};
use crate::server::RuntimeEnvelope;
use crate::store::{classify_request_issue, CaptureSessionError, QueryFilter, UsageStore};
use chrono::Utc;
use serde_json::{json, Value};
use std::io::{BufRead, Write};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{mpsc, watch};

pub const MCP_PROTOCOL_LATEST: &str = "2025-03-26";
const SUPPORTED_PROTOCOL_VERSIONS: &[&str] = &["2025-03-26", "2024-11-05"];

const JSONRPC_PARSE_ERROR: i64 = -32700;
const JSONRPC_INVALID_REQUEST: i64 = -32600;
const JSONRPC_METHOD_NOT_FOUND: i64 = -32601;
const JSONRPC_INVALID_PARAMS: i64 = -32602;
const JSONRPC_INTERNAL_ERROR: i64 = -32603;

#[derive(Clone)]
pub enum RuntimeSource {
    /// Shares the live background poller inside `ghnt serve` with zero extra probe overhead.
    Watch(watch::Receiver<RuntimeEnvelope>),
    /// Standalone on-demand hardware/runtime probing for `ghnt mcp` stdio.
    Standalone {
        coordinator: Option<Arc<RuntimeCoordinator>>,
        hardware: Arc<HardwareProber>,
        probe_enabled: bool,
    },
    /// Synthetic demo telemetry for `ghnt mcp --demo`.
    Demo(Arc<Mutex<DemoRuntimeEngine>>),
}

#[derive(Clone)]
pub struct McpContext {
    pub store: Arc<UsageStore>,
    pub bench: Arc<BenchCoordinator>,
    pub runtime: RuntimeSource,
    pub allow_bench: bool,
    pub read_only: bool,
    pub demo: bool,
    pub proxy_url: Option<String>,
}

impl McpContext {
    pub fn bench_actions_enabled(&self) -> bool {
        self.allow_bench && !self.read_only
    }

    pub async fn snapshot_runtime(&self) -> (LiveRuntime, RecentWindowStats) {
        match &self.runtime {
            RuntimeSource::Watch(rx) => {
                let env = rx.borrow().clone();
                let now_ts = Utc::now().timestamp();
                let store = self.store.clone();
                let recent = tokio::task::spawn_blocking(move || {
                    store.recent_window_stats(Some(now_ts), 300)
                })
                .await
                .ok()
                .and_then(Result::ok)
                .unwrap_or(env.recent);
                (env.live_runtime, recent)
            }
            RuntimeSource::Standalone {
                coordinator,
                hardware,
                probe_enabled,
            } => {
                let rt = if !probe_enabled {
                    LiveRuntime::empty(Utc::now().timestamp())
                } else if let Some(coord) = coordinator {
                    coord.probe().await
                } else {
                    let hw_p = hardware.clone();
                    let hw = tokio::task::spawn_blocking(move || hw_p.probe())
                        .await
                        .unwrap_or_default();
                    let mut empty = LiveRuntime::empty(Utc::now().timestamp());
                    if hw.has_any() {
                        empty.hardware = Some(hw);
                    }
                    empty
                };
                let ts = rt.ts;
                let store = self.store.clone();
                let recent =
                    tokio::task::spawn_blocking(move || store.recent_window_stats(Some(ts), 300))
                        .await
                        .ok()
                        .and_then(Result::ok)
                        .unwrap_or_default();
                (rt, recent)
            }
            RuntimeSource::Demo(engine) => {
                let rt = {
                    let mut guard = engine.lock().unwrap_or_else(|e| e.into_inner());
                    let (rt, _) = guard.tick();
                    rt
                };
                let ts = rt.ts;
                let store = self.store.clone();
                let recent =
                    tokio::task::spawn_blocking(move || store.recent_window_stats(Some(ts), 300))
                        .await
                        .ok()
                        .and_then(Result::ok)
                        .unwrap_or_default();
                (rt, recent)
            }
        }
    }
}

/// Dispatch a raw JSON-RPC 2.0 payload (single message or batch array).
/// Returns `Ok(None)` when the payload only contained notifications (no response required).
pub async fn handle_jsonrpc_payload(ctx: &McpContext, raw: &str) -> Result<Option<Value>, Value> {
    let parsed: Value = serde_json::from_str(raw).map_err(|e| {
        jsonrpc_error(
            Value::Null,
            JSONRPC_PARSE_ERROR,
            format!("parse error: {e}"),
            None,
        )
    })?;

    match parsed {
        Value::Array(items) => {
            if items.is_empty() {
                return Err(jsonrpc_error(
                    Value::Null,
                    JSONRPC_INVALID_REQUEST,
                    "empty JSON-RPC batch".to_string(),
                    None,
                ));
            }
            let mut responses = Vec::new();
            for item in items {
                if let Some(resp) = handle_single_request(ctx, item).await {
                    responses.push(resp);
                }
            }
            if responses.is_empty() {
                Ok(None)
            } else {
                Ok(Some(Value::Array(responses)))
            }
        }
        other => Ok(handle_single_request(ctx, other).await),
    }
}

async fn handle_single_request(ctx: &McpContext, req: Value) -> Option<Value> {
    let Some(obj) = req.as_object() else {
        return Some(jsonrpc_error(
            Value::Null,
            JSONRPC_INVALID_REQUEST,
            "JSON-RPC request must be an object".to_string(),
            None,
        ));
    };

    let has_id = obj.contains_key("id");
    let id = obj.get("id").cloned().unwrap_or(Value::Null);

    if obj.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Some(jsonrpc_error(
            id,
            JSONRPC_INVALID_REQUEST,
            "jsonrpc field must be \"2.0\"".to_string(),
            None,
        ));
    }

    let Some(method) = obj.get("method").and_then(Value::as_str) else {
        return Some(jsonrpc_error(
            id,
            JSONRPC_INVALID_REQUEST,
            "missing string \"method\" field".to_string(),
            None,
        ));
    };

    // JSON-RPC notifications omit "id" and expect no response.
    if !has_id || method.starts_with("notifications/") {
        if !has_id {
            return None;
        }
        // If a client oddly includes an id on a notification method, acknowledge with empty object.
        return Some(jsonrpc_ok(id, json!({})));
    }

    let params = obj.get("params").cloned().unwrap_or_else(|| json!({}));

    let result = match method {
        "initialize" => Ok(handle_initialize(ctx, &params)),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(handle_tools_list(ctx)),
        "tools/call" => handle_tools_call(ctx, &params).await,
        "resources/list" => Ok(handle_resources_list()),
        "resources/read" => handle_resources_read(ctx, &params).await,
        "prompts/list" => Ok(handle_prompts_list()),
        "prompts/get" => handle_prompts_get(&params),
        other => Err((
            JSONRPC_METHOD_NOT_FOUND,
            format!("method not found: {other}"),
        )),
    };

    Some(match result {
        Ok(val) => jsonrpc_ok(id, val),
        Err((code, msg)) => jsonrpc_error(id, code, msg, None),
    })
}

fn jsonrpc_ok(id: Value, result: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result,
    })
}

fn jsonrpc_error(id: Value, code: i64, message: String, data: Option<Value>) -> Value {
    let mut err = json!({
        "code": code,
        "message": message,
    });
    if let Some(d) = data {
        err["data"] = d;
    }
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": err,
    })
}

fn handle_initialize(ctx: &McpContext, params: &Value) -> Value {
    let requested = params
        .get("protocolVersion")
        .and_then(Value::as_str)
        .unwrap_or(MCP_PROTOCOL_LATEST);
    let negotiated = if SUPPORTED_PROTOCOL_VERSIONS.contains(&requested) {
        requested
    } else {
        MCP_PROTOCOL_LATEST
    };

    let bench_note = if ctx.bench_actions_enabled() {
        "Benchmark execution (`ghnt_bench_action`) is ENABLED for running/cancelling local benchmarks and capturing sessions."
    } else {
        "Read-only mode is active (start with `--allow-bench` or `[mcp] allow_bench = true` to enable benchmark execution)."
    };

    json!({
        "protocolVersion": negotiated,
        "capabilities": {
            "tools": { "listChanged": false },
            "resources": { "subscribe": false, "listChanged": false },
            "prompts": { "listChanged": false }
        },
        "serverInfo": {
            "name": "ghnt",
            "version": env!("CARGO_PKG_VERSION")
        },
        "instructions": format!(
            "GHNT provides local LLM observability, multi-GPU hardware telemetry, Read/Think/Answer latency waterfalls, prefix-cache & reliability diagnostics, coding-agent session tracking, and standardized model benchmarks. Privacy invariant: strictly metadata-only (prompt and completion text are never stored or exposed). {bench_note}"
        )
    })
}

fn tool_annotations(read_only: bool) -> Value {
    json!({
        "readOnlyHint": read_only,
        "destructiveHint": false,
        "idempotentHint": read_only,
        "openWorldHint": false
    })
}

fn handle_tools_list(ctx: &McpContext) -> Value {
    let mut tools = vec![
        json!({
            "name": "ghnt_live_status",
            "description": "Inspect live multi-GPU hardware telemetry (VRAM used/free headroom, experts/KV breakdown, utilization, temp, power, host CPU/RAM), loaded local models, active inference slots, KV occupancy, rolling 60s/5m throughput, active benchmark state, and DB row counts.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "include_hw_history_minutes": {
                        "type": "integer",
                        "minimum": 0,
                        "maximum": 1440,
                        "description": "Optional: include downsampled GPU/CPU/VRAM history from hw_samples over the last N minutes (0 = omit)."
                    }
                },
                "additionalProperties": false
            },
            "annotations": tool_annotations(true)
        }),
        json!({
            "name": "ghnt_usage_summary",
            "description": "Query aggregated local LLM usage, latency percentiles (decode p50/p95, TTFT p50/p95, TTFA p50/p95), cache hit rate, reasoning share, error count, and local-vs-cloud economics with period-over-period comparison, optional ranked breakdown, and optional time-series buckets.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "range": {
                        "type": "string",
                        "enum": ["1h", "24h", "7d", "14d", "30d", "90d", "1y", "all"],
                        "default": "24h"
                    },
                    "since": { "type": "integer", "description": "Optional start unix timestamp (seconds)." },
                    "until": { "type": "integer", "description": "Optional end unix timestamp (seconds)." },
                    "model": { "type": "string", "description": "Exact model filter." },
                    "client": { "type": "string", "description": "Exact client/harness filter (e.g. opencode, claude, vibe)." },
                    "engine": { "type": "string", "description": "Exact inference engine filter (e.g. ollama, basalt, vllm, llamacpp)." },
                    "session": { "type": "string", "description": "Exact session_key filter." },
                    "status": { "type": "string", "enum": ["all", "ok", "err"], "default": "all" },
                    "cls": { "type": "string", "enum": ["all", "interactive", "non-interactive"], "default": "all" },
                    "group_by": {
                        "type": "string",
                        "enum": ["model", "client", "engine", "pair", "session"],
                        "description": "Optional ranked breakdown dimension."
                    },
                    "timeseries_bucket": {
                        "type": "string",
                        "enum": ["auto", "5m", "hour", "day"],
                        "description": "Optional time-series bucket granularity."
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 100,
                        "default": 20,
                        "description": "Max breakdown rows to return."
                    }
                },
                "additionalProperties": false
            },
            "annotations": tool_annotations(true)
        }),
        json!({
            "name": "ghnt_diagnose_performance",
            "description": "Run root-cause performance diagnostics for model and serving optimization: Read/Think/Answer latency anatomy, context-length scaling bands (0-8K through 128K+), prefix-cache-miss offenders, HTTP and silent failure breakdown (truncation/disconnect/zero-output), and automated optimization findings.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "range": {
                        "type": "string",
                        "enum": ["1h", "24h", "7d", "14d", "30d", "90d", "1y", "all"],
                        "default": "24h"
                    },
                    "since": { "type": "integer" },
                    "until": { "type": "integer" },
                    "model": { "type": "string" },
                    "client": { "type": "string" },
                    "engine": { "type": "string" },
                    "session": { "type": "string" },
                    "cls": { "type": "string", "enum": ["all", "interactive", "non-interactive"], "default": "all" },
                    "top_offenders": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 30,
                        "default": 10,
                        "description": "Max cache-miss offenders and recent failure samples to return."
                    }
                },
                "additionalProperties": false
            },
            "annotations": tool_annotations(true)
        }),
        json!({
            "name": "ghnt_inspect_sessions",
            "description": "List multi-turn coding-agent sessions (omit session_key) or inspect turn-by-turn prompt growth, prefix-cache hit/drop trajectory, TTFT/TTFA latency, decode speed, and truncations for one specific session_key.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_key": {
                        "type": "string",
                        "description": "Omit to list sessions; provide a session_key (or inferred:... ID) for turn-by-turn detail."
                    },
                    "range": {
                        "type": "string",
                        "enum": ["1h", "24h", "7d", "14d", "30d", "90d", "1y", "all"],
                        "default": "7d"
                    },
                    "since": { "type": "integer" },
                    "until": { "type": "integer" },
                    "model": { "type": "string" },
                    "client": { "type": "string" },
                    "engine": { "type": "string" },
                    "cls": { "type": "string", "enum": ["all", "interactive", "non-interactive"], "default": "all" },
                    "sort": {
                        "type": "string",
                        "enum": ["recent", "tokens", "turns", "cache_worst", "errors"],
                        "default": "recent",
                        "description": "Sort order when listing sessions."
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 250,
                        "description": "Max sessions (default 15) or max turns in detail mode (default 100)."
                    }
                },
                "additionalProperties": false
            },
            "annotations": tool_annotations(true)
        }),
        json!({
            "name": "ghnt_query_requests",
            "description": "Search, filter, and sort individual LLM request metadata rows (never prompt/reply text) to inspect slowest TTFT/TTFA turns, slowest decode outliers, largest prompts, or specific errors and traces.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "range": {
                        "type": "string",
                        "enum": ["1h", "24h", "7d", "14d", "30d", "90d", "1y", "all"],
                        "default": "24h"
                    },
                    "since": { "type": "integer" },
                    "until": { "type": "integer" },
                    "model": { "type": "string" },
                    "client": { "type": "string" },
                    "engine": { "type": "string" },
                    "session": { "type": "string" },
                    "status": { "type": "string", "enum": ["all", "ok", "err"], "default": "all" },
                    "cls": { "type": "string", "enum": ["all", "interactive", "non-interactive"], "default": "all" },
                    "q": { "type": "string", "description": "Substring search across model, client, trace_id, session_key, finish." },
                    "sort": {
                        "type": "string",
                        "enum": ["ts", "model", "client", "status", "inp", "cached", "out", "reasoning", "decode", "ttft", "ttfa", "dur"],
                        "default": "ts"
                    },
                    "dir": { "type": "string", "enum": ["desc", "asc"], "default": "desc" },
                    "page": { "type": "integer", "minimum": 1, "default": 1 },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 25 }
                },
                "additionalProperties": false
            },
            "annotations": tool_annotations(true)
        }),
        json!({
            "name": "ghnt_compare_stacks",
            "description": "Compare observed production traffic across (model, engine) pairs side-by-side on decode/prefill speed, TTFT/TTFA/thinking latency, cache hit rate, truncation/error rates, estimated cloud cost per 1M tokens, and context-length degradation curves.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "range": {
                        "type": "string",
                        "enum": ["1h", "24h", "7d", "14d", "30d", "90d", "1y", "all"],
                        "default": "7d"
                    },
                    "since": { "type": "integer" },
                    "until": { "type": "integer" },
                    "pairs": {
                        "type": "array",
                        "items": { "type": "string" },
                        "maxItems": 6,
                        "description": "Optional list of \"model::engine\" pairs or model names; omits to auto-compare top 3 by volume."
                    },
                    "client": { "type": "string" },
                    "cls": { "type": "string", "enum": ["all", "interactive", "non-interactive"], "default": "all" }
                },
                "additionalProperties": false
            },
            "annotations": tool_annotations(true)
        }),
        json!({
            "name": "ghnt_bench_query",
            "description": "Query standardized model benchmarks: list built-in suites & targets (`suites`), check live runner status (`status`), list runs (`list`), view Best-Of rankings (`leaderboard`), inspect one run with per-depth points (`detail`), or compare 2-4 runs with baseline deltas (`compare`).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["suites", "status", "list", "leaderboard", "detail", "compare"],
                        "description": "Benchmark read query to perform."
                    },
                    "suite_id": {
                        "type": "string",
                        "description": "Suite filter (quick, standard, context-sweep, agent-cache, harness-session, or all)."
                    },
                    "metric": {
                        "type": "string",
                        "enum": ["tg_tps", "pp_tps", "ttft_ms", "ttfa_ms", "tok_per_watt", "cache_hit_pct", "peak_vram_bytes"],
                        "default": "tg_tps",
                        "description": "Leaderboard ranking metric."
                    },
                    "depth": { "type": "integer", "description": "Optional cold prompt depth filter for leaderboard (e.g. 512, 2048, 8192)." },
                    "hardware": { "type": "string", "description": "Hardware fingerprint filter (or \"all\")." },
                    "all_hardware": { "type": "boolean", "default": false, "description": "When true on leaderboard, include all hardware rigs instead of only this machine." },
                    "include_imported": { "type": "boolean", "default": false },
                    "model": { "type": "string" },
                    "engine": { "type": "string" },
                    "harness": { "type": "string" },
                    "status": { "type": "string" },
                    "q": { "type": "string" },
                    "run_id": { "type": "string", "description": "Benchmark run ID for action=\"detail\"." },
                    "run_ids": {
                        "type": "array",
                        "items": { "type": "string" },
                        "minItems": 1,
                        "maxItems": 4,
                        "description": "2-4 benchmark run IDs for action=\"compare\" (first run is the baseline for deltas)."
                    },
                    "format": {
                        "type": "string",
                        "enum": ["json", "markdown"],
                        "default": "json",
                        "description": "Output format for action=\"detail\"."
                    },
                    "page": { "type": "integer", "minimum": 1, "default": 1 },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 25 }
                },
                "required": ["action"],
                "additionalProperties": false
            },
            "annotations": tool_annotations(true)
        }),
    ];

    if ctx.bench_actions_enabled() {
        tools.push(json!({
            "name": "ghnt_bench_action",
            "description": "Execute local benchmark actions (opt-in): start a standardized synthetic benchmark (`run`), cancel an active benchmark (`cancel`), or promote a real timed coding-harness session into a `harness-session` benchmark (`capture_session`).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["run", "cancel", "capture_session"]
                    },
                    "suite_id": {
                        "type": "string",
                        "enum": ["quick", "standard", "context-sweep", "agent-cache", "concurrency"],
                        "default": "quick",
                        "description": "Built-in suite to execute for action=\"run\"."
                    },
                    "target": { "type": "string", "description": "Target runtime name (e.g. ollama, strata) or loopback OpenAI-compatible URL." },
                    "model": { "type": "string" },
                    "engine": { "type": "string" },
                    "engine_version": { "type": "string" },
                    "quant": { "type": "string", "description": "Model quantization label (e.g. Q4_K_M, MXFP4, FP8)." },
                    "kv_quant": { "type": "string", "description": "KV cache quantization label (e.g. fp8, q8_0)." },
                    "kv_quant_v": { "type": "string", "description": "Asymmetric KV cache value type (e.g. q4_0) when type_k and type_v differ." },
                    "flash_attn": { "type": "boolean" },
                    "context_len": { "type": "integer" },
                    "speculative_mode": { "type": "string" },
                    "backend": { "type": "string", "description": "Compute backend (e.g. CUDA, ROCm, Metal, Vulkan, CPU)." },
                    "driver_version": { "type": "string", "description": "Graphics driver or runtime version." },
                    "split_mode": { "type": "string", "description": "Multi-GPU split mode (e.g. layer, tensor)." },
                    "tensor_parallel": { "type": "integer", "description": "Tensor-parallel degree." },
                    "pipeline_parallel": { "type": "integer", "description": "Pipeline-parallel degree." },
                    "n_batch": { "type": "integer", "description": "Prompt batch size (n_batch)." },
                    "n_ubatch": { "type": "integer", "description": "Prompt micro-batch size (n_ubatch)." },
                    "no_think": { "type": "boolean", "default": false, "description": "Disable model thinking/reasoning mode if supported." },
                    "reps": { "type": "integer", "minimum": 1, "maximum": 10 },
                    "max_depth": { "type": "integer", "minimum": 64, "maximum": 262144 },
                    "notes": { "type": "string" },
                    "tags": { "type": "array", "items": { "type": "string" } },
                    "wait": {
                        "type": "boolean",
                        "default": false,
                        "description": "If true, wait up to wait_timeout_s for completion and return the full benchmark detail; if false, start asynchronously and return run_id immediately."
                    },
                    "wait_timeout_s": {
                        "type": "integer",
                        "minimum": 5,
                        "maximum": 900,
                        "default": 120
                    },
                    "session_key": { "type": "string", "description": "Observed session_key for action=\"capture_session\"." },
                    "client": { "type": "string", "description": "Client/harness filter for inferred capture_session." },
                    "since": { "type": "integer", "description": "Start timestamp for inferred capture_session." },
                    "until": { "type": "integer", "description": "End timestamp for inferred capture_session." }
                },
                "required": ["action"],
                "additionalProperties": false
            },
            "annotations": tool_annotations(false)
        }));
    }

    json!({ "tools": tools })
}

async fn handle_tools_call(ctx: &McpContext, params: &Value) -> Result<Value, (i64, String)> {
    let Some(name) = params.get("name").and_then(Value::as_str) else {
        return Err((
            JSONRPC_INVALID_PARAMS,
            "tools/call requires string \"name\"".to_string(),
        ));
    };
    let args = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));
    if !args.is_object() {
        return Err((
            JSONRPC_INVALID_PARAMS,
            "tools/call \"arguments\" must be an object".to_string(),
        ));
    }

    let res: Result<ToolOutput, String> = match name {
        "ghnt_live_status" => tool_live_status(ctx, &args).await,
        "ghnt_usage_summary" => tool_usage_summary(ctx, &args).await,
        "ghnt_diagnose_performance" => tool_diagnose_performance(ctx, &args).await,
        "ghnt_inspect_sessions" => tool_inspect_sessions(ctx, &args).await,
        "ghnt_query_requests" => tool_query_requests(ctx, &args).await,
        "ghnt_compare_stacks" => tool_compare_stacks(ctx, &args).await,
        "ghnt_bench_query" => tool_bench_query(ctx, &args).await,
        "ghnt_bench_action" => tool_bench_action(ctx, &args).await,
        other => {
            return Err((JSONRPC_INVALID_PARAMS, format!("unknown tool: {other}")));
        }
    };

    Ok(match res {
        Ok(ToolOutput::Json(v)) => {
            let text = serde_json::to_string_pretty(&v).unwrap_or_else(|_| "{}".to_string());
            json!({
                "content": [{ "type": "text", "text": text }],
                "isError": false
            })
        }
        Ok(ToolOutput::Text(text)) => json!({
            "content": [{ "type": "text", "text": text }],
            "isError": false
        }),
        Err(msg) => json!({
            "content": [{ "type": "text", "text": msg }],
            "isError": true
        }),
    })
}

enum ToolOutput {
    Json(Value),
    Text(String),
}

fn opt_str(args: &Value, key: &str) -> Option<String> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn opt_i64(args: &Value, key: &str) -> Option<i64> {
    args.get(key).and_then(Value::as_i64)
}

fn opt_u64(args: &Value, key: &str) -> Option<u64> {
    args.get(key).and_then(Value::as_u64)
}

fn opt_bool(args: &Value, key: &str) -> Option<bool> {
    args.get(key).and_then(Value::as_bool)
}

fn parse_query_filter(args: &Value, default_range: &str) -> QueryFilter {
    let since = opt_i64(args, "since");
    let until = opt_i64(args, "until");
    let range = opt_str(args, "range").or_else(|| {
        if since.is_some() || until.is_some() {
            None
        } else {
            Some(default_range.to_string())
        }
    });
    QueryFilter {
        range,
        since,
        until,
        model: opt_str(args, "model"),
        client: opt_str(args, "client"),
        engine: opt_str(args, "engine"),
        status: opt_str(args, "status"),
        cls: opt_str(args, "cls"),
        session: opt_str(args, "session"),
    }
}

fn enrich_hardware_json(hw: &HardwareSnapshot) -> Value {
    let gpus: Vec<Value> = hw
        .gpus
        .iter()
        .map(|g| {
            let vram_free = match (g.vram_total, g.vram_used) {
                (Some(tot), Some(used)) => Some((tot - used).max(0)),
                _ => None,
            };
            let vram_used_pct = match (g.vram_total, g.vram_used) {
                (Some(tot), Some(used)) if tot > 0 => {
                    Some(((used as f64 / tot as f64) * 1000.0).round() / 10.0)
                }
                _ => None,
            };
            json!({
                "index": g.index,
                "name": g.name,
                "util_pct": g.util,
                "temp_c": g.temp,
                "power_w": g.power,
                "power_limit_w": g.power_limit,
                "sm_clock_mhz": g.sm_clock,
                "vram_used_bytes": g.vram_used,
                "vram_total_bytes": g.vram_total,
                "vram_free_bytes": vram_free,
                "vram_used_pct": vram_used_pct,
                "vram_parts": g.vram_parts,
                "pcie_rx_mb": g.pcie_rx_mb,
                "pcie_tx_mb": g.pcie_tx_mb,
            })
        })
        .collect();

    let primary_vram_free = match (hw.vram_total, hw.vram_used) {
        (Some(tot), Some(used)) => Some((tot - used).max(0)),
        _ => None,
    };
    let primary_vram_pct = match (hw.vram_total, hw.vram_used) {
        (Some(tot), Some(used)) if tot > 0 => {
            Some(((used as f64 / tot as f64) * 1000.0).round() / 10.0)
        }
        _ => None,
    };
    let ram_free = match (hw.ram_total, hw.ram_used) {
        (Some(tot), Some(used)) => Some((tot - used).max(0)),
        _ => None,
    };
    json!({
        "gpu_name": hw.gpu_name,
        "gpu_util_pct": hw.gpu_util,
        "gpu_temp_c": hw.gpu_temp,
        "gpu_power_w": hw.gpu_power,
        "gpu_power_limit_w": hw.gpu_power_limit,
        "vram_used_bytes": hw.vram_used,
        "vram_total_bytes": hw.vram_total,
        "vram_free_bytes": primary_vram_free,
        "vram_used_pct": primary_vram_pct,
        "vram_parts": hw.vram_parts,
        "cpu_pct": hw.cpu,
        "ram_used_bytes": hw.ram_used,
        "ram_total_bytes": hw.ram_total,
        "ram_free_bytes": ram_free,
        "gpus": gpus,
    })
}

async fn tool_live_status(ctx: &McpContext, args: &Value) -> Result<ToolOutput, String> {
    let (rt, recent) = ctx.snapshot_runtime().await;
    let hw_hist_mins = opt_u64(args, "include_hw_history_minutes")
        .unwrap_or(0)
        .min(1440) as u32;

    let store = ctx.store.clone();
    let (db_stats, hw_history) = tokio::task::spawn_blocking(move || {
        let stats = store.db_stats().ok();
        let hist = if hw_hist_mins > 0 {
            store.query_hw_history(hw_hist_mins, 120).ok()
        } else {
            None
        };
        (stats, hist)
    })
    .await
    .map_err(|e| e.to_string())?;

    let models: Vec<Value> = rt
        .active_models
        .iter()
        .map(|m| {
            let live_kv = m.live.as_ref().map(|lp| {
                let kv_pct = lp
                    .kv_capacity
                    .filter(|&cap| cap > 0)
                    .map(|cap| ((lp.kv_used as f64 / cap as f64) * 1000.0).round() / 10.0);
                json!({
                    "state": lp.state,
                    "phase": lp.phase,
                    "prompt_tokens": lp.prompt_tokens,
                    "generated": lp.generated,
                    "elapsed_s": lp.elapsed_s,
                    "tok_s": lp.tok_s,
                    "prefill_tok_s_mean": lp.prefill_tok_s_mean,
                    "kv_used": lp.kv_used,
                    "kv_capacity": lp.kv_capacity,
                    "kv_used_pct": kv_pct,
                })
            });
            json!({
                "model": m.model,
                "engine": m.engine,
                "router": m.router,
                "state": m.state,
                "version": m.version,
                "quant": m.quant,
                "kv": m.kv,
                "context": m.context,
                "active_slots": m.active_slots,
                "total_slots": m.total_slots,
                "queue_depth": m.queue_depth,
                "live_tok_s": m.live_tok_s,
                "live_write_tps": m.live_write_tps,
                "live": live_kv,
                "parked_convs": m.parked_convs,
                "parked_bytes": m.parked_bytes,
                "totals": m.totals,
            })
        })
        .collect();

    let db_info = db_stats.map(|s| {
        json!({
            "db": ctx.store.db_name_for_http(),
            "requests": s.requests,
            "rollups_hour": s.rollups_hour,
            "hw_samples": s.hw_samples,
            "bench_runs": s.bench_runs,
            "bench_points": s.bench_points,
            "min_ts": s.min_ts,
            "max_ts": s.max_ts,
        })
    });

    let mut payload = json!({
        "ts": rt.ts,
        "demo": ctx.demo,
        "proxy_url": ctx.proxy_url,
        "bench_actions_enabled": ctx.bench_actions_enabled(),
        "hardware": rt.hardware.as_ref().map(enrich_hardware_json),
        "adapters": rt.adapters,
        "active_models": models,
        "recent": recent,
        "bench_status": ctx.bench.status(),
        "db": db_info,
    });
    if let Some(hist) = hw_history {
        payload["hw_history"] = json!(hist);
    }
    Ok(ToolOutput::Json(payload))
}

async fn tool_usage_summary(ctx: &McpContext, args: &Value) -> Result<ToolOutput, String> {
    let filter = parse_query_filter(args, "24h");
    let group_by = opt_str(args, "group_by");
    let ts_bucket = opt_str(args, "timeseries_bucket");
    let limit = opt_u64(args, "limit").unwrap_or(20).clamp(1, 100) as usize;
    let store = ctx.store.clone();

    let out = tokio::task::spawn_blocking(move || -> Result<Value, String> {
        let summary = store.query_summary(&filter)?;
        let mut resp = json!({
            "filter": {
                "range": filter.range,
                "since": filter.since,
                "until": filter.until,
                "model": filter.model,
                "client": filter.client,
                "engine": filter.engine,
                "status": filter.status,
                "cls": filter.cls,
                "session": filter.session,
            },
            "summary": summary,
        });
        if let Some(gb) = group_by {
            let mut rows = store.query_breakdown(&filter, &gb)?;
            let total_groups = rows.len();
            rows.truncate(limit);
            resp["breakdown"] = json!({
                "group_by": gb,
                "total_groups": total_groups,
                "rows": rows,
            });
        }
        if let Some(bucket) = ts_bucket {
            let series = store.query_timeseries(&filter, &bucket)?;
            resp["timeseries"] = json!({
                "bucket": bucket,
                "points": series,
            });
        }
        Ok(resp)
    })
    .await
    .map_err(|e| e.to_string())??;

    Ok(ToolOutput::Json(out))
}

async fn tool_diagnose_performance(ctx: &McpContext, args: &Value) -> Result<ToolOutput, String> {
    let filter = parse_query_filter(args, "24h");
    let top_offenders = opt_u64(args, "top_offenders").unwrap_or(10).clamp(1, 30) as usize;
    let store = ctx.store.clone();

    let report =
        tokio::task::spawn_blocking(move || store.query_diagnostics(&filter, top_offenders))
            .await
            .map_err(|e| e.to_string())??;

    Ok(ToolOutput::Json(
        serde_json::to_value(report).map_err(|e| e.to_string())?,
    ))
}

async fn tool_inspect_sessions(ctx: &McpContext, args: &Value) -> Result<ToolOutput, String> {
    let session_key = opt_str(args, "session_key");
    let sort = opt_str(args, "sort").unwrap_or_else(|| "recent".to_string());
    let store = ctx.store.clone();

    if let Some(sk) = session_key {
        let filter = parse_query_filter(args, "all");
        let turn_limit = opt_u64(args, "limit").unwrap_or(100).clamp(1, 250) as usize;
        let detail = tokio::task::spawn_blocking(move || {
            store.query_session_detail(&sk, &filter, turn_limit)
        })
        .await
        .map_err(|e| e.to_string())??;
        match detail {
            Some(d) => Ok(ToolOutput::Json(
                serde_json::to_value(d).map_err(|e| e.to_string())?,
            )),
            None => Err("session not found in selected window".to_string()),
        }
    } else {
        let filter = parse_query_filter(args, "7d");
        let limit = opt_u64(args, "limit").unwrap_or(15).clamp(1, 100) as usize;
        let sessions =
            tokio::task::spawn_blocking(move || store.query_sessions(&filter, &sort, limit))
                .await
                .map_err(|e| e.to_string())??;
        Ok(ToolOutput::Json(json!({
            "count": sessions.len(),
            "sessions": sessions,
        })))
    }
}

async fn tool_query_requests(ctx: &McpContext, args: &Value) -> Result<ToolOutput, String> {
    let filter = parse_query_filter(args, "24h");
    let page = opt_u64(args, "page").unwrap_or(1).max(1) as usize;
    let limit = opt_u64(args, "limit").unwrap_or(25).clamp(1, 100) as usize;
    let sort = opt_str(args, "sort").unwrap_or_else(|| "ts".to_string());
    let dir = opt_str(args, "dir").unwrap_or_else(|| "desc".to_string());
    let q = opt_str(args, "q");
    let store = ctx.store.clone();

    let paged = tokio::task::spawn_blocking(move || {
        store.query_requests_paginated(&filter, page, limit, &sort, &dir, q.as_deref())
    })
    .await
    .map_err(|e| e.to_string())??;

    let items: Vec<Value> = paged
        .items
        .iter()
        .map(|r| {
            let fresh = (r.input_tokens - r.cached_tokens).max(0);
            let cache_pct = if r.input_tokens > 0 {
                Some(((r.cached_tokens as f64 / r.input_tokens as f64) * 1000.0).round() / 10.0)
            } else {
                None
            };
            json!({
                "ts": r.ts,
                "model": r.model,
                "client": r.client,
                "engine": r.engine,
                "via": r.via,
                "status": r.status,
                "finish": r.finish,
                "issue": classify_request_issue(r),
                "input_tokens": r.input_tokens,
                "cached_tokens": r.cached_tokens,
                "fresh_tokens": fresh,
                "cache_pct": cache_pct,
                "output_tokens": r.output_tokens,
                "reasoning_tokens": r.reasoning_tokens,
                "duration_ms": r.duration_ms,
                "ttft_ms": r.ttft_ms,
                "ttfa_ms": r.ttfa_ms,
                "decode_tps": r.decode_x10.filter(|&d| d > 0).map(|d| d as f64 / 10.0),
                "trace_id": r.trace_id,
                "session_key": r.session_key,
            })
        })
        .collect();

    Ok(ToolOutput::Json(json!({
        "page": paged.page,
        "limit": paged.limit,
        "total": paged.total,
        "items": items,
    })))
}

async fn tool_compare_stacks(ctx: &McpContext, args: &Value) -> Result<ToolOutput, String> {
    let filter = parse_query_filter(args, "7d");
    let pairs: Vec<String> = args
        .get("pairs")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let store = ctx.store.clone();

    let report = tokio::task::spawn_blocking(move || store.query_compare_stacks(&filter, &pairs))
        .await
        .map_err(|e| e.to_string())??;

    Ok(ToolOutput::Json(
        serde_json::to_value(report).map_err(|e| e.to_string())?,
    ))
}

fn pct_delta(base: Option<f64>, cand: Option<f64>) -> Option<f64> {
    match (base, cand) {
        (Some(b), Some(c)) if b.abs() > 1e-9 => Some((((c - b) / b) * 1000.0).round() / 10.0),
        _ => None,
    }
}

fn build_bench_comparison(runs: &[BenchRunDetail]) -> Value {
    let Some(base) = runs.first() else {
        return json!({ "runs": [], "deltas_vs_baseline": [] });
    };
    let deltas: Vec<Value> = runs
        .iter()
        .enumerate()
        .map(|(idx, d)| {
            let r = &d.run;
            let b = &base.run;
            json!({
                "index": idx,
                "is_baseline": idx == 0,
                "id": r.id,
                "label": format!(
                    "{} ({}{}{})",
                    r.model,
                    r.engine,
                    if r.quant.is_empty() { String::new() } else { format!(" / {}", r.quant) },
                    if r.kv_quant.is_empty() { String::new() } else { format!(" / kv:{}", r.kv_quant) },
                ),
                "suite_id": r.suite_id,
                "hardware_label": r.hardware_label,
                "tg_tps": r.tg_tps,
                "tg_tps_delta_pct": if idx == 0 { Some(0.0) } else { pct_delta(b.tg_tps, r.tg_tps) },
                "pp_tps": r.pp_tps,
                "pp_tps_delta_pct": if idx == 0 { Some(0.0) } else { pct_delta(b.pp_tps, r.pp_tps) },
                "ttft_ms": r.ttft_ms,
                "ttft_ms_delta_pct": if idx == 0 { Some(0.0) } else { pct_delta(b.ttft_ms.map(|v| v as f64), r.ttft_ms.map(|v| v as f64)) },
                "ttfa_ms": r.ttfa_ms,
                "ttfa_ms_delta_pct": if idx == 0 { Some(0.0) } else { pct_delta(b.ttfa_ms.map(|v| v as f64), r.ttfa_ms.map(|v| v as f64)) },
                "cache_hit_pct": r.cache_hit_pct,
                "peak_vram_bytes": r.peak_vram_bytes,
                "peak_vram_delta_pct": if idx == 0 { Some(0.0) } else { pct_delta(b.peak_vram_bytes.map(|v| v as f64), r.peak_vram_bytes.map(|v| v as f64)) },
                "avg_power_w": r.avg_power_w,
                "tok_per_watt": r.tok_per_watt,
                "tok_per_watt_delta_pct": if idx == 0 { Some(0.0) } else { pct_delta(b.tok_per_watt, r.tok_per_watt) },
            })
        })
        .collect();

    json!({
        "baseline_id": base.run.id,
        "deltas_vs_baseline": deltas,
        "runs": runs,
    })
}

async fn tool_bench_query(ctx: &McpContext, args: &Value) -> Result<ToolOutput, String> {
    let action = opt_str(args, "action")
        .ok_or_else(|| "missing required parameter \"action\"".to_string())?;

    match action.as_str() {
        "suites" => {
            let (rt, _) = ctx.snapshot_runtime().await;
            let bench = ctx.bench.clone();
            let can_run = ctx.bench_actions_enabled();
            let demo = ctx.demo;
            let payload = tokio::task::spawn_blocking(move || {
                let targets = bench.targets(Some(&rt));
                let (fp, lbl) = bench.current_hardware_pair(Some(&rt));
                json!({
                    "suites": builtin_suite_infos(),
                    "targets": targets,
                    "current_hardware_fingerprint": fp,
                    "current_hardware_label": lbl,
                    "bench_actions_enabled": can_run,
                    "demo": demo,
                })
            })
            .await
            .map_err(|e| e.to_string())?;
            Ok(ToolOutput::Json(payload))
        }
        "status" => Ok(ToolOutput::Json(
            serde_json::to_value(ctx.bench.status()).map_err(|e| e.to_string())?,
        )),
        "list" => {
            let filter = BenchListFilter {
                suite_id: opt_str(args, "suite_id"),
                model: opt_str(args, "model"),
                engine: opt_str(args, "engine"),
                harness: opt_str(args, "harness"),
                hardware: opt_str(args, "hardware"),
                status: opt_str(args, "status"),
                source: None,
                q: opt_str(args, "q"),
                page: opt_u64(args, "page").map(|v| v.max(1) as usize),
                limit: Some(opt_u64(args, "limit").unwrap_or(25).clamp(1, 100) as usize),
            };
            let store = ctx.store.clone();
            let mut page = tokio::task::spawn_blocking(move || store.list_bench_runs(&filter))
                .await
                .map_err(|e| e.to_string())??;
            page.items = page.items.iter().map(sanitize_bench_run).collect();
            Ok(ToolOutput::Json(
                serde_json::to_value(page).map_err(|e| e.to_string())?,
            ))
        }
        "leaderboard" => {
            let (rt, _) = ctx.snapshot_runtime().await;
            let bench = ctx.bench.clone();
            let store = ctx.store.clone();
            let all_hw = opt_bool(args, "all_hardware").unwrap_or(false);
            let explicit_hw = opt_str(args, "hardware");
            let q_base = BenchLeaderboardQuery {
                suite_id: Some(
                    opt_str(args, "suite_id").unwrap_or_else(|| SUITE_STANDARD_ID.to_string()),
                ),
                metric: opt_str(args, "metric"),
                depth: opt_i64(args, "depth"),
                hardware: explicit_hw,
                engine: opt_str(args, "engine"),
                harness: opt_str(args, "harness"),
                include_imported: opt_bool(args, "include_imported").unwrap_or(false),
                limit: Some(opt_u64(args, "limit").unwrap_or(25).clamp(1, 100) as usize),
            };
            let mut lb = tokio::task::spawn_blocking(move || {
                let (fp, lbl) = bench.current_hardware_pair(Some(&rt));
                let mut q = q_base;
                if q.hardware.is_none() {
                    q.hardware = Some(if all_hw {
                        "all".to_string()
                    } else {
                        fp.clone()
                    });
                }
                store.query_bench_leaderboard(&q, Some((fp, lbl)))
            })
            .await
            .map_err(|e| e.to_string())??;
            for item in &mut lb.items {
                item.run = sanitize_bench_run(&item.run);
                if let Some(p) = &item.point {
                    item.point = Some(sanitize_point(p));
                }
            }
            Ok(ToolOutput::Json(
                serde_json::to_value(lb).map_err(|e| e.to_string())?,
            ))
        }
        "detail" => {
            let run_id = opt_str(args, "run_id")
                .ok_or_else(|| "action=\"detail\" requires \"run_id\"".to_string())?;
            let format = opt_str(args, "format").unwrap_or_else(|| "json".to_string());
            let store = ctx.store.clone();
            let detail = tokio::task::spawn_blocking(move || store.get_bench_run(&run_id))
                .await
                .map_err(|e| e.to_string())??;
            let Some(d) = detail else {
                return Err("benchmark run not found".to_string());
            };
            if format.eq_ignore_ascii_case("markdown") || format.eq_ignore_ascii_case("md") {
                Ok(ToolOutput::Text(to_reddit_markdown(&d)))
            } else {
                Ok(ToolOutput::Json(
                    serde_json::to_value(sanitize_bench_detail(&d)).map_err(|e| e.to_string())?,
                ))
            }
        }
        "compare" => {
            let ids: Vec<String> = args
                .get("run_ids")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .take(4)
                        .collect()
                })
                .unwrap_or_default();
            if ids.is_empty() {
                return Err("action=\"compare\" requires non-empty \"run_ids\" array".to_string());
            }
            let store = ctx.store.clone();
            let runs = tokio::task::spawn_blocking(move || store.get_bench_runs_by_ids(&ids))
                .await
                .map_err(|e| e.to_string())??;
            if runs.is_empty() {
                return Err("none of the requested benchmark run IDs were found".to_string());
            }
            let clean_runs: Vec<BenchRunDetail> =
                runs.iter().map(sanitize_bench_detail).collect();
            Ok(ToolOutput::Json(build_bench_comparison(&clean_runs)))
        }
        other => Err(format!(
            "unsupported bench query action {other:?}; expected suites, status, list, leaderboard, detail, or compare"
        )),
    }
}

async fn tool_bench_action(ctx: &McpContext, args: &Value) -> Result<ToolOutput, String> {
    if !ctx.bench_actions_enabled() {
        return Err(
            "benchmark actions over MCP are disabled (read-only mode). Start GHNT with --allow-bench (stdio) or --mcp-allow-bench / [mcp] allow_bench = true (serve).".to_string(),
        );
    }

    let action = opt_str(args, "action")
        .ok_or_else(|| "missing required parameter \"action\"".to_string())?;

    match action.as_str() {
        "cancel" => {
            let cancelling = ctx.bench.request_cancel();
            Ok(ToolOutput::Json(json!({
                "ok": true,
                "cancelling": cancelling,
                "status": ctx.bench.status(),
            })))
        }
        "capture_session" => {
            let (rt, _) = ctx.snapshot_runtime().await;
            let req = CaptureSessionRequest {
                session_key: opt_str(args, "session_key"),
                model: opt_str(args, "model"),
                client: opt_str(args, "client"),
                since: opt_i64(args, "since"),
                until: opt_i64(args, "until"),
                quant: opt_str(args, "quant"),
                kv_quant: opt_str(args, "kv_quant"),
                context_len: opt_i64(args, "context_len"),
                engine_version: opt_str(args, "engine_version"),
                notes: opt_str(args, "notes"),
            };
            let store = ctx.store.clone();
            let bench = ctx.bench.clone();
            let res = tokio::task::spawn_blocking(move || {
                let hw = bench.current_hardware_full(Some(&rt));
                store.capture_session_as_bench(&req, hw)
            })
            .await
            .map_err(|e| e.to_string())?;
            match res {
                Ok(detail) => Ok(ToolOutput::Json(
                    serde_json::to_value(sanitize_bench_detail(&detail))
                        .map_err(|e| e.to_string())?,
                )),
                Err(
                    CaptureSessionError::BadRequest(msg)
                    | CaptureSessionError::NotFound(msg)
                    | CaptureSessionError::Untimed(msg)
                    | CaptureSessionError::Internal(msg),
                ) => Err(msg),
            }
        }
        "run" => {
            let (rt, _) = ctx.snapshot_runtime().await;
            let no_think = opt_bool(args, "no_think").unwrap_or(false);
            let tags = args.get("tags").and_then(Value::as_array).map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect()
            });
            let req = BenchRunRequest {
                suite_id: opt_str(args, "suite_id").unwrap_or_else(|| SUITE_QUICK_ID.to_string()),
                target: opt_str(args, "target"),
                model: opt_str(args, "model"),
                engine: opt_str(args, "engine"),
                quant: opt_str(args, "quant"),
                kv_quant: opt_str(args, "kv_quant"),
                flash_attn: opt_bool(args, "flash_attn"),
                context_len: opt_i64(args, "context_len"),
                engine_version: opt_str(args, "engine_version"),
                speculative_mode: opt_str(args, "speculative_mode"),
                backend: opt_str(args, "backend"),
                driver_version: opt_str(args, "driver_version"),
                kv_quant_v: opt_str(args, "kv_quant_v"),
                split_mode: opt_str(args, "split_mode"),
                tensor_parallel: opt_i64(args, "tensor_parallel"),
                pipeline_parallel: opt_i64(args, "pipeline_parallel"),
                n_batch: opt_i64(args, "n_batch"),
                n_ubatch: opt_i64(args, "n_ubatch"),
                reasoning_mode: Some(if no_think {
                    "no_think".to_string()
                } else {
                    "default".to_string()
                }),
                reps_override: opt_u64(args, "reps").map(|v| v.clamp(1, 10) as u32),
                max_depth_override: opt_u64(args, "max_depth").map(|v| v as usize),
                notes: opt_str(args, "notes"),
                tags,
                api_key: None,
            };

            let wait = opt_bool(args, "wait").unwrap_or(false);
            let wait_timeout_s = opt_u64(args, "wait_timeout_s").unwrap_or(120).clamp(5, 900);
            let mut progress_rx = ctx.bench.subscribe_progress();

            let ack = match ctx.bench.start_run(req, Some(rt)).await {
                Ok(ack) => ack,
                Err(BenchStartError::Busy(cur)) => {
                    return Err(format!(
                        "a benchmark run is already in progress (run_id={:?}, phase={})",
                        cur.run_id, cur.phase
                    ));
                }
                Err(BenchStartError::BadRequest(msg)) => return Err(msg),
                Err(BenchStartError::Internal(msg)) => return Err(msg),
            };

            if !wait {
                return Ok(ToolOutput::Json(json!({
                    "started": true,
                    "run_id": ack.run_id,
                    "status": ack.status,
                    "next_step": "Poll ghnt_bench_query(action=\"status\") until running=false, then ghnt_bench_query(action=\"detail\", run_id=...)."
                })));
            }

            let target_id = ack.run_id.clone();
            let wait_res = tokio::time::timeout(Duration::from_secs(wait_timeout_s), async {
                loop {
                    // Check if already finished (fast demo runs or race before recv)
                    let cur = ctx.bench.status();
                    if !cur.running && cur.run_id.as_deref() != Some(target_id.as_str()) {
                        break Ok::<Option<String>, String>(None);
                    }
                    match progress_rx.recv().await {
                        Ok(ev) => {
                            if ev.kind == "failed" {
                                break Err(ev
                                    .error
                                    .unwrap_or_else(|| "benchmark run failed".to_string()));
                            }
                            if ev.kind == "completed" {
                                if ev.completed_run_id.as_deref() == Some(target_id.as_str()) {
                                    break Ok(None);
                                }
                                continue;
                            }
                            if ev.kind == "cancelled" {
                                break Ok(ev.message);
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                            if !ctx.bench.status().running {
                                break Ok(None);
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break Ok(None),
                    }
                }
            })
            .await;

            match wait_res {
                Ok(Ok(err_note)) => {
                    let store = ctx.store.clone();
                    let rid = target_id.clone();
                    let detail = tokio::task::spawn_blocking(move || store.get_bench_run(&rid))
                        .await
                        .map_err(|e| e.to_string())??;
                    if let Some(d) = detail {
                        Ok(ToolOutput::Json(json!({
                            "completed": true,
                            "run": sanitize_bench_detail(&d),
                        })))
                    } else {
                        Ok(ToolOutput::Json(json!({
                            "completed": false,
                            "run_id": target_id,
                            "status": ctx.bench.status(),
                            "note": err_note.unwrap_or_else(|| "run ended without persisted points (e.g. cancelled early)".to_string()),
                        })))
                    }
                }
                Ok(Err(e)) => Err(e),
                Err(_) => Ok(ToolOutput::Json(json!({
                    "completed": false,
                    "still_running": true,
                    "run_id": target_id,
                    "status": ctx.bench.status(),
                    "note": format!("benchmark is still running after {wait_timeout_s}s; poll ghnt_bench_query(action=\"status\") or cancel via ghnt_bench_action(action=\"cancel\")."),
                }))),
            }
        }
        other => Err(format!(
            "unsupported bench action {other:?}; expected run, cancel, or capture_session"
        )),
    }
}

fn handle_resources_list() -> Value {
    json!({
        "resources": [
            {
                "uri": "ghnt://live",
                "name": "GHNT Live GPU & Runtime Status",
                "description": "Current multi-GPU VRAM/thermal/power headroom, active local models, KV occupancy, and rolling 5m throughput.",
                "mimeType": "application/json"
            },
            {
                "uri": "ghnt://summary/24h",
                "name": "GHNT 24h Usage & Performance Summary",
                "description": "Last 24h KPIs (decode/TTFT/TTFA percentiles, cache hit rate, errors, est. cloud cost) plus top model breakdown.",
                "mimeType": "application/json"
            },
            {
                "uri": "ghnt://diagnostics/24h",
                "name": "GHNT 24h Performance Diagnostics",
                "description": "Automated findings, Read/Think/Answer latency anatomy, context-depth scaling bands, cache-miss offenders, and silent failures.",
                "mimeType": "application/json"
            },
            {
                "uri": "ghnt://bench/leaderboard",
                "name": "GHNT Best-Of Benchmark Leaderboard",
                "description": "Best-performing local model/engine configurations on this hardware ranked by decode tok/s.",
                "mimeType": "application/json"
            }
        ]
    })
}

async fn handle_resources_read(ctx: &McpContext, params: &Value) -> Result<Value, (i64, String)> {
    let Some(uri) = params.get("uri").and_then(Value::as_str) else {
        return Err((
            JSONRPC_INVALID_PARAMS,
            "resources/read requires string \"uri\"".to_string(),
        ));
    };

    let data = match uri {
        "ghnt://live" => tool_live_status(ctx, &json!({})).await,
        "ghnt://summary/24h" => {
            tool_usage_summary(ctx, &json!({ "range": "24h", "group_by": "model" })).await
        }
        "ghnt://diagnostics/24h" => {
            tool_diagnose_performance(ctx, &json!({ "range": "24h", "top_offenders": 10 })).await
        }
        "ghnt://bench/leaderboard" => {
            tool_bench_query(
                ctx,
                &json!({ "action": "leaderboard", "suite_id": "standard", "metric": "tg_tps" }),
            )
            .await
        }
        other => {
            return Err((
                JSONRPC_INVALID_PARAMS,
                format!("unknown resource URI: {other}"),
            ));
        }
    };

    let text = match data {
        Ok(ToolOutput::Json(v)) => serde_json::to_string_pretty(&v).unwrap_or_else(|_| "{}".into()),
        Ok(ToolOutput::Text(t)) => t,
        Err(e) => return Err((JSONRPC_INTERNAL_ERROR, e)),
    };

    Ok(json!({
        "contents": [{
            "uri": uri,
            "mimeType": "application/json",
            "text": text
        }]
    }))
}

fn handle_prompts_list() -> Value {
    json!({
        "prompts": [
            {
                "name": "diagnose-performance",
                "description": "Audit local LLM throughput, Read/Think/Answer latency, prefix-cache misses, context degradation, and GPU headroom to produce ranked optimization actions.",
                "arguments": [
                    { "name": "range", "description": "Time window (1h, 24h, 7d, 30d, all). Default: 24h.", "required": false },
                    { "name": "model", "description": "Optional specific model ID to focus on.", "required": false }
                ]
            },
            {
                "name": "compare-models",
                "description": "Compare local (model, quant, engine) configurations using both observed traffic and standardized benchmarks to pick the best stack.",
                "arguments": [
                    { "name": "range", "description": "Traffic window (default: 7d).", "required": false },
                    { "name": "suite_id", "description": "Benchmark suite to inspect (quick, standard, context-sweep, agent-cache). Default: standard.", "required": false }
                ]
            },
            {
                "name": "audit-session",
                "description": "Investigate a coding-agent session turn by turn for prompt growth, KV cache invalidations, reasoning bloat, and latency spikes.",
                "arguments": [
                    { "name": "session_key", "description": "Optional session_key; if omitted, inspect the worst cache or highest-token recent sessions.", "required": false },
                    { "name": "range", "description": "Window to search sessions (default: 7d).", "required": false }
                ]
            },
            {
                "name": "tune-engine",
                "description": "Design a targeted serving-flag optimization plan (quant, kv_quant, flash_attn, context_len, speculative decoding, thinking budget) backed by live VRAM headroom and benchmarks.",
                "arguments": [
                    { "name": "model", "description": "Target model to optimize.", "required": false },
                    { "name": "goal", "description": "Primary optimization target: decode_speed, ttft, vram, cache_hit, or efficiency.", "required": false }
                ]
            }
        ]
    })
}

fn handle_prompts_get(params: &Value) -> Result<Value, (i64, String)> {
    let Some(name) = params.get("name").and_then(Value::as_str) else {
        return Err((
            JSONRPC_INVALID_PARAMS,
            "prompts/get requires string \"name\"".to_string(),
        ));
    };
    let args = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));

    let (description, prompt_text) = match name {
        "diagnose-performance" => {
            let range = opt_str(&args, "range").unwrap_or_else(|| "24h".to_string());
            let model_clause = opt_str(&args, "model")
                .map(|m| format!(" filtered to model `{m}`"))
                .unwrap_or_default();
            (
                "Comprehensive local LLM performance audit",
                format!(
                    "Perform a data-driven local LLM performance audit over range `{range}`{model_clause} using the GHNT MCP tools:\n\
                     1. Call `ghnt_live_status` (with `include_hw_history_minutes: 15`) to check loaded models, GPU VRAM headroom, KV occupancy, thermal/power state, and slot queueing.\n\
                     2. Call `ghnt_usage_summary` (`range: \"{range}\"`, `group_by: \"model\"`) to establish baseline throughput, TTFT/TTFA, cache rate, and volume.\n\
                     3. Call `ghnt_diagnose_performance` (`range: \"{range}\"`) to inspect automated findings, Read/Think/Answer latency phases, context-depth scaling bands, prefix-cache-miss offenders, and silent failures.\n\
                     4. Synthesize the top 3-5 concrete, ranked engineering actions to improve speed, latency, cache hit rate, or reliability, citing exact measured numbers from GHNT."
                ),
            )
        }
        "compare-models" => {
            let range = opt_str(&args, "range").unwrap_or_else(|| "7d".to_string());
            let suite_id = opt_str(&args, "suite_id").unwrap_or_else(|| "standard".to_string());
            (
                "Compare local model/engine stacks across traffic and benchmarks",
                format!(
                    "Compare the available local LLM stacks across observed traffic (`range: \"{range}\"`) and standardized benchmarks (`suite_id: \"{suite_id}\"`):\n\
                     1. Call `ghnt_compare_stacks` (`range: \"{range}\"`) to compare production decode/prefill speed, TTFT/TTFA, cache hit rate, truncation rate, and context-length curves.\n\
                     2. Call `ghnt_bench_query` (`action: \"leaderboard\"`, `suite_id: \"{suite_id}\"`, `metric: \"tg_tps\"`) and if multiple runs exist, call `ghnt_bench_query` (`action: \"compare\"`) on the top contenders.\n\
                     3. Present a concise decision table highlighting the best stack for (a) interactive coding latency, (b) long-context stability, (c) VRAM/watt efficiency, and any trade-offs."
                ),
            )
        }
        "audit-session" => {
            let range = opt_str(&args, "range").unwrap_or_else(|| "7d".to_string());
            let target = opt_str(&args, "session_key");
            let step1 = match target {
                Some(sk) => format!(
                    "1. Call `ghnt_inspect_sessions` with `session_key: \"{sk}\"` to retrieve the full turn-by-turn trajectory."
                ),
                None => format!(
                    "1. Call `ghnt_inspect_sessions` (`range: \"{range}\"`, `sort: \"cache_worst\"`, `limit: 10`) to identify problematic multi-turn sessions, then inspect the top 1-2 sessions by `session_key`."
                ),
            };
            (
                "Audit coding-agent session cache and latency trajectory",
                format!(
                    "Audit coding-agent session efficiency using GHNT:\n\
                     {step1}\n\
                     2. Identify exact turns where `cache_drop_pct` triggered, prompt length spiked, TTFT/TTFA degraded, or `finish=length` truncation occurred.\n\
                     3. Recommend concrete harness/context-management or KV-cache configuration changes to keep cache hit >85% and reduce turn latency."
                ),
            )
        }
        "tune-engine" => {
            let model_str = opt_str(&args, "model")
                .map(|m| format!(" for `{m}`"))
                .unwrap_or_default();
            let goal = opt_str(&args, "goal").unwrap_or_else(|| "decode_speed".to_string());
            (
                "Serving-flag & model tuning workflow",
                format!(
                    "Create a concrete serving-optimization plan{model_str} targeting `{goal}`:\n\
                     1. Call `ghnt_live_status` to check current GPU VRAM headroom, quant, KV cache format, context size, and loaded engine.\n\
                     2. Call `ghnt_diagnose_performance` (`range: \"7d\"`) and `ghnt_bench_query` (`action: \"list\"`) to gather baseline measurements.\n\
                     3. Propose specific, testable engine/runtime parameter experiments (e.g., `kv_quant` fp8/q8_0, `flash_attn`, `context_len` cap, quantization tier, speculative decoding, or `no_think` mode) with expected VRAM and latency impact.\n\
                     4. If `ghnt_bench_action` is available, offer to run a baseline `quick` or `standard` benchmark before and after each change and compare deltas with `ghnt_bench_query(action=\"compare\")`."
                ),
            )
        }
        other => {
            return Err((JSONRPC_INVALID_PARAMS, format!("unknown prompt: {other}")));
        }
    };

    Ok(json!({
        "description": description,
        "messages": [
            {
                "role": "user",
                "content": {
                    "type": "text",
                    "text": prompt_text
                }
            }
        ]
    }))
}

/// Run the newline-delimited JSON-RPC 2.0 MCP server over stdin/stdout.
/// All logs/diagnostics go strictly to stderr; stdout is reserved exclusively for JSON-RPC frames.
pub async fn run_mcp_stdio(ctx: McpContext) -> Result<(), String> {
    let (line_tx, mut line_rx) = mpsc::channel::<Result<String, String>>(32);

    std::thread::spawn(move || {
        let stdin = std::io::stdin();
        let mut reader = std::io::BufReader::new(stdin.lock());
        let mut buf = String::new();
        loop {
            buf.clear();
            match reader.read_line(&mut buf) {
                Ok(0) => break, // Clean EOF
                Ok(_) => {
                    if line_tx.blocking_send(Ok(buf.clone())).is_err() {
                        break;
                    }
                }
                Err(e) => {
                    let _ = line_tx.blocking_send(Err(format!("mcp stdin read failed: {e}")));
                    break;
                }
            }
        }
    });

    while let Some(item) = line_rx.recv().await {
        let line = item?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let response = match handle_jsonrpc_payload(&ctx, trimmed).await {
            Ok(Some(v)) => Some(v),
            Ok(None) => None,
            Err(err_val) => Some(err_val),
        };

        if let Some(resp) = response {
            let mut out = serde_json::to_string(&resp)
                .map_err(|e| format!("mcp response serialize failed: {e}"))?;
            out.push('\n');
            let stdout = std::io::stdout();
            let mut lock = stdout.lock();
            if let Err(e) = lock.write_all(out.as_bytes()) {
                if e.kind() == std::io::ErrorKind::BrokenPipe {
                    break;
                }
                return Err(format!("mcp stdout write failed: {e}"));
            }
            if let Err(e) = lock.flush() {
                if e.kind() == std::io::ErrorKind::BrokenPipe {
                    break;
                }
                return Err(format!("mcp stdout flush failed: {e}"));
            }
        }
    }

    Ok(())
}

/// Print copy-pasteable MCP client configurations for Claude Code, Cursor, OpenCode, Codex, or Streamable HTTP.
pub fn render_client_config(
    client: &str,
    allow_bench: bool,
    demo: bool,
    http_url: &str,
) -> Result<String, String> {
    let mut stdio_args = vec!["mcp".to_string()];
    if allow_bench {
        stdio_args.push("--allow-bench".to_string());
    }
    if demo {
        stdio_args.push("--demo".to_string());
    }
    let cli_cmdline = format!("ghnt {}", stdio_args.join(" "));
    let args_toml = stdio_args
        .iter()
        .map(|s| format!("\"{s}\""))
        .collect::<Vec<_>>()
        .join(", ");

    let mcp_servers_stdio = serde_json::to_string_pretty(&json!({
        "mcpServers": {
            "ghnt": {
                "command": "ghnt",
                "args": stdio_args
            }
        }
    }))
    .unwrap_or_default();

    let mut opencode_cmd = vec!["ghnt".to_string()];
    opencode_cmd.extend(stdio_args.iter().cloned());
    let opencode_json = serde_json::to_string_pretty(&json!({
        "mcp": {
            "ghnt": {
                "type": "local",
                "command": opencode_cmd,
                "enabled": true
            }
        }
    }))
    .unwrap_or_default();

    let http_json = serde_json::to_string_pretty(&json!({
        "mcpServers": {
            "ghnt": {
                "type": "http",
                "url": http_url
            }
        }
    }))
    .unwrap_or_default();

    let claude = format!(
        "# Claude Code (CLI command — stdio)\nclaude mcp add ghnt -- {cli_cmdline}\n\n# Or project `.mcp.json`:\n{mcp_servers_stdio}"
    );

    let cursor =
        format!("# Cursor (`.cursor/mcp.json` or `~/.cursor/mcp.json`)\n{mcp_servers_stdio}");

    let opencode = format!("# OpenCode (`opencode.json`)\n{opencode_json}");

    let codex = format!(
        "# Codex CLI (`~/.codex/config.toml`)\n[mcp_servers.ghnt]\ncommand = \"ghnt\"\nargs = [{args_toml}]"
    );

    let http = format!(
        "# Streamable HTTP (connect directly to a running `ghnt serve` instance)\n# Endpoint: {http_url}\n# Claude Code:\nclaude mcp add --transport http ghnt {http_url}\n\n# Generic JSON MCP client:\n{http_json}"
    );

    match client.trim().to_ascii_lowercase().as_str() {
        "claude" | "claude-code" => Ok(claude),
        "cursor" => Ok(cursor),
        "opencode" => Ok(opencode),
        "codex" => Ok(codex),
        "http" => Ok(http),
        "all" | "" => Ok(format!(
            "{claude}\n\n---\n\n{cursor}\n\n---\n\n{opencode}\n\n---\n\n{codex}\n\n---\n\n{http}"
        )),
        other => Err(format!(
            "unknown client {other:?}; expected claude, cursor, opencode, codex, http, or all"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bench::runner::BenchPolicy;
    use crate::demo::{demo_config, seed_demo_store};
    use crate::models::RequestRecord;

    fn make_demo_mcp_ctx(allow_bench: bool, read_only: bool) -> McpContext {
        let cfg = demo_config("127.0.0.1".into(), 8963, 1.0);
        let store = Arc::new(UsageStore::open(&cfg, true).unwrap());
        seed_demo_store(&store, 120, 48, 42).unwrap();

        // Insert a couple of truncated & cache-miss rows to guarantee rich diagnostics
        let now = Utc::now().timestamp();
        let extra = vec![
            RequestRecord {
                ts: now - 120,
                source: "demo".into(),
                model: "qwen3-coder-32b-q4".into(),
                client: "opencode".into(),
                engine: "ollama".into(),
                via: "proxy".into(),
                status: 200,
                input_tokens: 42_000,
                output_tokens: 4096,
                cached_tokens: 4_000,
                reasoning_tokens: 2800,
                duration_ms: Some(48_000),
                ttft_ms: Some(4_200),
                ttfa_ms: Some(36_000),
                decode_x10: Some(520),
                finish: "length".into(),
                trace_id: "mcp-diag-1".into(),
                session_key: "mcp-test-session".into(),
                raw_ts: "mcp-diag-1".into(),
            },
            RequestRecord {
                ts: now - 60,
                source: "demo".into(),
                model: "qwen3-coder-32b-q4".into(),
                client: "opencode".into(),
                engine: "ollama".into(),
                via: "proxy".into(),
                status: 200,
                input_tokens: 46_000,
                output_tokens: 600,
                cached_tokens: 41_000,
                reasoning_tokens: 180,
                duration_ms: Some(7_400),
                ttft_ms: Some(420),
                ttfa_ms: Some(2_300),
                decode_x10: Some(840),
                finish: "stop".into(),
                trace_id: "mcp-diag-2".into(),
                session_key: "mcp-test-session".into(),
                raw_ts: "mcp-diag-2".into(),
            },
        ];
        store.insert_many(&extra).unwrap();

        let hw = Arc::new(HardwareProber::new(&crate::config::HardwareConfig {
            enabled: false,
            nvidia_smi: false,
            host_proc: false,
        }));
        let bench = Arc::new(BenchCoordinator::new(
            store.clone(),
            None,
            hw,
            BenchPolicy {
                allowed_targets: Vec::new(),
                max_run_duration_s: 300,
                demo: true,
            },
        ));
        McpContext {
            store,
            bench,
            runtime: RuntimeSource::Demo(Arc::new(Mutex::new(DemoRuntimeEngine::new(7)))),
            allow_bench,
            read_only,
            demo: true,
            proxy_url: None,
        }
    }

    async fn call_tool(ctx: &McpContext, name: &str, args: Value) -> (bool, Value) {
        let req = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": name, "arguments": args }
        });
        let resp = handle_jsonrpc_payload(ctx, &req.to_string())
            .await
            .unwrap()
            .unwrap();
        let res = &resp["result"];
        let is_err = res["isError"].as_bool().unwrap_or(false);
        let text = res["content"][0]["text"].as_str().unwrap_or("");
        let parsed = serde_json::from_str(text).unwrap_or_else(|_| Value::String(text.to_string()));
        (is_err, parsed)
    }

    #[tokio::test]
    async fn mcp_handshake_tools_resources_prompts_and_readonly_gating() {
        let ctx_ro = make_demo_mcp_ctx(false, false);

        // 1. Initialize negotiates supported protocol version
        let init = handle_jsonrpc_payload(
            &ctx_ro,
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"test","version":"1"}}}"#,
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(init["result"]["protocolVersion"], "2025-03-26");
        assert_eq!(init["result"]["serverInfo"]["name"], "ghnt");

        // 2. Notification produces no response
        let notif = handle_jsonrpc_payload(
            &ctx_ro,
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        )
        .await
        .unwrap();
        assert!(notif.is_none());

        // 3. Read-only mode hides ghnt_bench_action and rejects direct invocation
        let list_ro = handle_jsonrpc_payload(
            &ctx_ro,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}"#,
        )
        .await
        .unwrap()
        .unwrap();
        let names_ro: Vec<&str> = list_ro["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        assert_eq!(names_ro.len(), 7);
        assert!(!names_ro.contains(&"ghnt_bench_action"));

        let (is_err, msg) =
            call_tool(&ctx_ro, "ghnt_bench_action", json!({"action": "cancel"})).await;
        assert!(is_err);
        assert!(msg.as_str().unwrap().contains("disabled"));

        // 4. Opt-in allow_bench exposes ghnt_bench_action (unless read_only overrides it)
        let ctx_rw = make_demo_mcp_ctx(true, false);
        let list_rw = handle_jsonrpc_payload(
            &ctx_rw,
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/list","params":{}}"#,
        )
        .await
        .unwrap()
        .unwrap();
        let names_rw: Vec<&str> = list_rw["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        assert_eq!(names_rw.len(), 8);
        assert!(names_rw.contains(&"ghnt_bench_action"));

        let ctx_forced_ro = make_demo_mcp_ctx(true, true);
        assert!(!ctx_forced_ro.bench_actions_enabled());

        // 5. Resources list & read
        let r_list = handle_jsonrpc_payload(
            &ctx_ro,
            r#"{"jsonrpc":"2.0","id":4,"method":"resources/list"}"#,
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(r_list["result"]["resources"].as_array().unwrap().len(), 4);

        let r_read = handle_jsonrpc_payload(
            &ctx_ro,
            r#"{"jsonrpc":"2.0","id":5,"method":"resources/read","params":{"uri":"ghnt://live"}}"#,
        )
        .await
        .unwrap()
        .unwrap();
        let live_text = r_read["result"]["contents"][0]["text"].as_str().unwrap();
        let live_json: Value = serde_json::from_str(live_text).unwrap();
        assert!(!live_json["hardware"]["gpus"].as_array().unwrap().is_empty());

        // 6. Prompts list & get
        let p_list = handle_jsonrpc_payload(
            &ctx_ro,
            r#"{"jsonrpc":"2.0","id":6,"method":"prompts/list"}"#,
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(p_list["result"]["prompts"].as_array().unwrap().len(), 4);

        let p_get = handle_jsonrpc_payload(
            &ctx_ro,
            r#"{"jsonrpc":"2.0","id":7,"method":"prompts/get","params":{"name":"diagnose-performance","arguments":{"range":"7d"}}}"#,
        )
        .await
        .unwrap()
        .unwrap();
        let prompt_msg = p_get["result"]["messages"][0]["content"]["text"]
            .as_str()
            .unwrap();
        assert!(prompt_msg.contains("ghnt_diagnose_performance"));
    }

    #[tokio::test]
    async fn mcp_read_and_bench_tools_return_structured_performance_insights() {
        let ctx = make_demo_mcp_ctx(true, false);

        // Live status
        let (err, live) = call_tool(&ctx, "ghnt_live_status", json!({})).await;
        assert!(!err);
        assert!(live["hardware"]["vram_free_bytes"].as_i64().is_some());
        assert!(!live["active_models"].as_array().unwrap().is_empty());

        // Usage summary with breakdown + timeseries
        let (err, sum) = call_tool(
            &ctx,
            "ghnt_usage_summary",
            json!({ "range": "7d", "group_by": "model", "timeseries_bucket": "hour" }),
        )
        .await;
        assert!(!err);
        assert!(sum["summary"]["current"]["reqs"].as_i64().unwrap() >= 120);
        assert!(!sum["breakdown"]["rows"].as_array().unwrap().is_empty());
        assert!(!sum["timeseries"]["points"].as_array().unwrap().is_empty());

        // Diagnostics (context bands, cache offenders, reliability, phase anatomy)
        let (err, diag) = call_tool(
            &ctx,
            "ghnt_diagnose_performance",
            json!({ "range": "7d", "top_offenders": 5 }),
        )
        .await;
        assert!(!err);
        assert_eq!(diag["context_bands"].as_array().unwrap().len(), 5);
        assert!(diag["cache"]["offender_count"].as_u64().unwrap() >= 1);
        assert!(diag["reliability"]["counts"]["truncated"].as_u64().unwrap() >= 1);

        // Sessions list & detail
        let (err, sess_list) = call_tool(
            &ctx,
            "ghnt_inspect_sessions",
            json!({ "range": "7d", "sort": "tokens", "limit": 5 }),
        )
        .await;
        assert!(!err);
        assert!(sess_list["count"].as_u64().unwrap() >= 1);

        let (err, sess_detail) = call_tool(
            &ctx,
            "ghnt_inspect_sessions",
            json!({ "session_key": "mcp-test-session" }),
        )
        .await;
        assert!(!err);
        assert_eq!(sess_detail["total_turns"], 2);
        assert_eq!(sess_detail["turns"][0]["issue"], "truncated");

        // Requests query
        let (err, reqs) = call_tool(
            &ctx,
            "ghnt_query_requests",
            json!({ "range": "7d", "sort": "inp", "dir": "desc", "limit": 5 }),
        )
        .await;
        assert!(!err);
        assert_eq!(reqs["items"].as_array().unwrap().len(), 5);

        // Compare stacks
        let (err, cmp) = call_tool(&ctx, "ghnt_compare_stacks", json!({ "range": "7d" })).await;
        assert!(!err);
        assert!(cmp["items"].as_array().unwrap().len() >= 2);

        // Bench query: list, leaderboard, compare
        let (err, blist) = call_tool(&ctx, "ghnt_bench_query", json!({ "action": "list" })).await;
        assert!(!err);
        let items = blist["items"].as_array().unwrap();
        assert!(items.len() >= 2);
        let id1 = items[0]["id"].as_str().unwrap().to_string();
        let id2 = items[1]["id"].as_str().unwrap().to_string();

        let (err, bcmp) = call_tool(
            &ctx,
            "ghnt_bench_query",
            json!({ "action": "compare", "run_ids": [id1, id2] }),
        )
        .await;
        assert!(!err);
        assert_eq!(bcmp["deltas_vs_baseline"].as_array().unwrap().len(), 2);

        // Opt-in bench action: capture_session on mcp-test-session
        let (err, cap) = call_tool(
            &ctx,
            "ghnt_bench_action",
            json!({ "action": "capture_session", "session_key": "mcp-test-session", "notes": "mcp capture test" }),
        )
        .await;
        assert!(!err);
        assert_eq!(cap["suite_id"], "harness-session");
        assert_eq!(cap["session_key"], "");
        assert_eq!(cap["notes"], "mcp capture test");

        // Opt-in bench action: run quick demo benchmark with wait=true
        let (err, run_out) = call_tool(
            &ctx,
            "ghnt_bench_action",
            json!({ "action": "run", "suite_id": "quick", "model": "qwen3-coder-32b-q4", "wait": true, "wait_timeout_s": 30 }),
        )
        .await;
        assert!(!err, "demo bench run failed: {run_out}");
        assert_eq!(run_out["completed"], true);
        assert_eq!(run_out["run"]["suite_id"], "quick");
    }

    #[test]
    fn renders_client_configs_with_optional_flags() {
        let claude =
            render_client_config("claude", true, false, "http://127.0.0.1:8963/mcp").unwrap();
        assert!(claude.contains("ghnt mcp --allow-bench"));
        let codex =
            render_client_config("codex", false, true, "http://127.0.0.1:8963/mcp").unwrap();
        assert!(codex.contains("[mcp_servers.ghnt]"));
        assert!(codex.contains("\"--demo\""));
        assert!(
            render_client_config("unknown", false, false, "http://127.0.0.1:8963/mcp").is_err()
        );
    }
}
