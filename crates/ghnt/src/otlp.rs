//! Lightweight OTLP/HTTP GenAI receiver (`/v1/traces` & `/v1/logs`).
//!
//! Supports both `application/json` (OTLP/HTTP JSON) and `application/x-protobuf`
//! (OTLP/HTTP Protobuf) payloads, with optional bounded `Content-Encoding: gzip`
//! decompression.
//!
//! Covers:
//! - Claude Code OTel (`CLAUDE_CODE_ENABLE_TELEMETRY=1`, `claude_code.api_request` / `api_error`)
//! - OTel GenAI Semantic Conventions (`gen_ai.*` — LiteLLM, PydanticAI, LangChain, OpenLLMetry)
//! - OpenInference / Traceloop (`llm.*`) attributes
//!
//! Privacy invariant: prompt text, completion text, message arrays, and log bodies are
//! NEVER extracted, stored, or logged — only an explicit allowlist of numeric, timing,
//! and identifier attributes is parsed.

use crate::models::RequestRecord;
use chrono::Utc;
use flate2::read::GzDecoder;
use serde_json::Value;
use std::collections::BTreeMap;
use std::io::Read;
use uuid::Uuid;

pub const DEFAULT_MAX_OTLP_BYTES: usize = 4 * 1024 * 1024;
const MAX_PROTO_DEPTH: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OtlpFormat {
    Json,
    Protobuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OtlpError {
    TooLarge(String),
    UnsupportedMediaType(String),
    Invalid(String),
}

impl std::fmt::Display for OtlpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            OtlpError::TooLarge(s) | OtlpError::UnsupportedMediaType(s) | OtlpError::Invalid(s) => {
                f.write_str(s)
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct OtlpIngestResult {
    pub records: Vec<RequestRecord>,
    #[allow(dead_code)]
    pub skipped_items: usize,
    pub format: OtlpFormat,
}

/// Detect OTLP wire format from `Content-Type` header.
pub fn detect_otlp_format(content_type: &str) -> Result<OtlpFormat, OtlpError> {
    let media = content_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    match media.as_str() {
        "" | "application/json" => Ok(OtlpFormat::Json),
        "application/x-protobuf" | "application/protobuf" => Ok(OtlpFormat::Protobuf),
        other => Err(OtlpError::UnsupportedMediaType(format!(
            "unsupported OTLP Content-Type {other:?} (expected application/json or application/x-protobuf)"
        ))),
    }
}

/// Optionally gunzip an OTLP request body with a hard uncompressed size cap (gzip-bomb guard).
pub fn decode_body_if_gzipped(
    raw: &[u8],
    content_encoding: Option<&str>,
    max_bytes: usize,
) -> Result<Vec<u8>, OtlpError> {
    let limit = max_bytes.max(1024);
    if raw.len() > limit {
        return Err(OtlpError::TooLarge(format!(
            "OTLP body exceeds {limit} byte limit"
        )));
    }
    let is_gzip = content_encoding
        .map(|ce| {
            ce.split(',')
                .any(|part| part.trim().eq_ignore_ascii_case("gzip"))
        })
        .unwrap_or(false);
    if !is_gzip {
        return Ok(raw.to_vec());
    }
    let decoder = GzDecoder::new(raw);
    let mut out = Vec::with_capacity(raw.len().min(limit));
    let mut limited = decoder.take((limit + 1) as u64);
    limited
        .read_to_end(&mut out)
        .map_err(|e| OtlpError::Invalid(format!("invalid gzip OTLP body: {e}")))?;
    if out.len() > limit {
        return Err(OtlpError::TooLarge(format!(
            "decompressed OTLP body exceeds {limit} byte limit"
        )));
    }
    Ok(out)
}

/// Strict allowlist of metadata attribute keys. Prompt/completion/message/body keys are
/// excluded at parse time so user content never enters memory structures or SQLite.
fn is_allowed_resource_attr(key: &str) -> bool {
    matches!(
        key,
        "service.name" | "service.namespace" | "telemetry.sdk.name"
    )
}

fn is_allowed_item_attr(key: &str) -> bool {
    matches!(
        key,
        "gen_ai.response.model"
            | "gen_ai.request.model"
            | "llm.model_name"
            | "llm.request.model"
            | "model"
            | "gen_ai.provider.name"
            | "gen_ai.system"
            | "llm.system"
            | "llm.provider"
            | "custom_llm_provider"
            | "gen_ai.operation.name"
            | "ghnt.client"
            | "gen_ai.agent.name"
            | "claude_code.client"
            | "app.name"
            | "client"
            | "harness"
            | "gen_ai.conversation.id"
            | "session.id"
            | "claude_code.session_id"
            | "conversation.id"
            | "thread.id"
            | "traceloop.association.properties.session_id"
            | "session_id"
            | "gen_ai.usage.input_tokens"
            | "gen_ai.usage.prompt_tokens"
            | "llm.usage.prompt_tokens"
            | "llm.token_count.prompt"
            | "input_tokens"
            | "prompt_tokens"
            | "gen_ai.usage.output_tokens"
            | "gen_ai.usage.completion_tokens"
            | "llm.usage.completion_tokens"
            | "llm.token_count.completion"
            | "output_tokens"
            | "completion_tokens"
            | "gen_ai.usage.cache_read.input_tokens"
            | "gen_ai.usage.cached_input_tokens"
            | "gen_ai.usage.prompt_tokens_details.cached_tokens"
            | "llm.usage.cache_read_input_tokens"
            | "cache_read_tokens"
            | "cache_read_input_tokens"
            | "gen_ai.usage.cache_creation.input_tokens"
            | "llm.usage.cache_creation_input_tokens"
            | "cache_creation_tokens"
            | "cache_creation_input_tokens"
            | "gen_ai.usage.reasoning_tokens"
            | "gen_ai.usage.output_tokens_details.reasoning_tokens"
            | "llm.usage.reasoning_tokens"
            | "reasoning_tokens"
            | "duration_ms"
            | "gen_ai.client.operation.duration"
            | "llm.latency_ms"
            | "gen_ai.server.time_to_first_token"
            | "gen_ai.server.time_to_first_token_ms"
            | "llm.time_to_first_token_ms"
            | "ttft_ms"
            | "gen_ai.server.time_to_first_answer"
            | "ttfa_ms"
            | "gen_ai.server.time_per_output_token"
            | "tokens_per_second"
            | "decode_tok_s"
            | "http.response.status_code"
            | "http.status_code"
            | "status_code"
            | "error.type"
            | "gen_ai.response.finish_reasons"
            | "gen_ai.response.finish_reason"
            | "llm.finish_reason"
            | "finish_reason"
            | "stop_reason"
            | "event.name"
            | "request_id"
            | "gen_ai.response.id"
    )
}

#[derive(Debug, Clone)]
enum AttrVal {
    Str(String),
    Int(i64),
    Float(f64),
    FirstStr(String),
}

impl AttrVal {
    fn as_str(&self) -> Option<&str> {
        match self {
            AttrVal::Str(s) | AttrVal::FirstStr(s) => Some(s.as_str()),
            _ => None,
        }
    }

    fn as_i64(&self) -> Option<i64> {
        match self {
            AttrVal::Int(i) => Some(*i),
            AttrVal::Float(f) if f.is_finite() => Some(f.round() as i64),
            AttrVal::Str(s) => s
                .trim()
                .parse::<i64>()
                .ok()
                .or_else(|| s.trim().parse::<f64>().ok().map(|f| f.round() as i64)),
            _ => None,
        }
    }

    fn as_f64(&self) -> Option<f64> {
        match self {
            AttrVal::Float(f) if f.is_finite() => Some(*f),
            AttrVal::Int(i) => Some(*i as f64),
            AttrVal::Str(s) => s.trim().parse::<f64>().ok().filter(|f| f.is_finite()),
            _ => None,
        }
    }
}

type AttrMap = BTreeMap<String, AttrVal>;

#[derive(Debug, Default)]
struct ParsedSpan {
    trace_id: String,
    span_id: String,
    name: String,
    start_ns: u64,
    end_ns: u64,
    status_code: i32,
    first_token_event_ns: Option<u64>,
    attrs: AttrMap,
}

#[derive(Debug, Default)]
struct ParsedLog {
    time_ns: u64,
    observed_ns: u64,
    trace_id: String,
    event_name: String,
    attrs: AttrMap,
}

#[derive(Debug, Default)]
struct ResourceGroup<T> {
    resource_attrs: AttrMap,
    scope_name: String,
    items: Vec<T>,
}

/// Parse an OTLP/HTTP `/v1/traces` request into normalized `RequestRecord` rows.
pub fn parse_otlp_traces(
    raw: &[u8],
    content_type: &str,
    content_encoding: Option<&str>,
    max_bytes: usize,
) -> Result<OtlpIngestResult, OtlpError> {
    let format = detect_otlp_format(content_type)?;
    let decoded = decode_body_if_gzipped(raw, content_encoding, max_bytes)?;
    let groups = match format {
        OtlpFormat::Json => parse_traces_json(&decoded)?,
        OtlpFormat::Protobuf => parse_traces_proto(&decoded)?,
    };

    let mut records = Vec::new();
    let mut skipped_items = 0usize;
    for group in groups {
        for span in group.items {
            if let Some(rec) = span_to_record(&group.resource_attrs, &group.scope_name, span) {
                records.push(rec);
            } else {
                skipped_items += 1;
            }
        }
    }
    Ok(OtlpIngestResult {
        records,
        skipped_items,
        format,
    })
}

/// Parse an OTLP/HTTP `/v1/logs` request into normalized `RequestRecord` rows.
pub fn parse_otlp_logs(
    raw: &[u8],
    content_type: &str,
    content_encoding: Option<&str>,
    max_bytes: usize,
) -> Result<OtlpIngestResult, OtlpError> {
    let format = detect_otlp_format(content_type)?;
    let decoded = decode_body_if_gzipped(raw, content_encoding, max_bytes)?;
    let groups = match format {
        OtlpFormat::Json => parse_logs_json(&decoded)?,
        OtlpFormat::Protobuf => parse_logs_proto(&decoded)?,
    };

    let mut records = Vec::new();
    let mut skipped_items = 0usize;
    for group in groups {
        for log in group.items {
            if let Some(rec) = log_to_record(&group.resource_attrs, &group.scope_name, log) {
                records.push(rec);
            } else {
                skipped_items += 1;
            }
        }
    }
    Ok(OtlpIngestResult {
        records,
        skipped_items,
        format,
    })
}

fn pick_str<'a>(attrs: &'a AttrMap, keys: &[&str]) -> Option<&'a str> {
    for k in keys {
        if let Some(s) = attrs
            .get(*k)
            .and_then(AttrVal::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(s);
        }
    }
    None
}

fn pick_i64(attrs: &AttrMap, keys: &[&str]) -> Option<i64> {
    for k in keys {
        if let Some(v) = attrs.get(*k).and_then(AttrVal::as_i64) {
            return Some(v);
        }
    }
    None
}

fn pick_f64(attrs: &AttrMap, keys: &[&str]) -> Option<f64> {
    for k in keys {
        if let Some(v) = attrs.get(*k).and_then(AttrVal::as_f64) {
            return Some(v);
        }
    }
    None
}

fn sanitize_label(raw: &str, max_len: usize) -> String {
    let trimmed = raw.trim();
    trimmed
        .chars()
        .filter(|c| !c.is_control())
        .take(max_len)
        .collect()
}

fn normalize_harness_name(
    attrs: &AttrMap,
    res_attrs: &AttrMap,
    scope_name: &str,
    event_name: &str,
) -> String {
    if let Some(explicit) = pick_str(
        attrs,
        &[
            "ghnt.client",
            "claude_code.client",
            "harness",
            "client",
            "gen_ai.agent.name",
            "app.name",
        ],
    ) {
        return canonicalize_client(explicit);
    }
    if event_name.starts_with("claude_code.") {
        return "claude".to_string();
    }
    if let Some(svc) = pick_str(res_attrs, &["service.name", "service.namespace"]) {
        return canonicalize_client(svc);
    }
    if !scope_name.trim().is_empty() {
        return canonicalize_client(scope_name);
    }
    "otlp".to_string()
}

fn canonicalize_client(raw: &str) -> String {
    let low = raw.trim().to_ascii_lowercase();
    if low.is_empty() {
        return "otlp".to_string();
    }
    if low.contains("claude") {
        return "claude".to_string();
    }
    if low.contains("opencode") {
        return "opencode".to_string();
    }
    if low.contains("vibe") {
        return "vibe".to_string();
    }
    if low.contains("codex") {
        return "codex".to_string();
    }
    if low.contains("hermes") {
        return "hermes".to_string();
    }
    if low.contains("litellm") {
        return "litellm".to_string();
    }
    if low.contains("pydantic") {
        return "pydanticai".to_string();
    }
    if low.contains("langchain") || low.contains("langgraph") {
        return "langchain".to_string();
    }
    if low.contains("traceloop") || low.contains("openllmetry") {
        return "openllmetry".to_string();
    }
    sanitize_label(&low, 48)
}

fn normalize_engine(attrs: &AttrMap, model: &str, event_name: &str) -> String {
    if let Some(raw) = pick_str(
        attrs,
        &[
            "gen_ai.provider.name",
            "gen_ai.system",
            "llm.provider",
            "llm.system",
            "custom_llm_provider",
        ],
    ) {
        let low = raw.trim().to_ascii_lowercase();
        return match low.as_str() {
            "anthropic" => "anthropic".to_string(),
            "openai" | "openai_compatible" => "openai".to_string(),
            "ollama" => "ollama".to_string(),
            "vllm" => "vllm".to_string(),
            "llamacpp" | "llama.cpp" | "llama_cpp" => "llamacpp".to_string(),
            "basalt" | "strata" => "basalt".to_string(),
            "openrouter" => "openrouter".to_string(),
            "mistral" | "mistral_ai" | "mistralai" => "mistral".to_string(),
            "google" | "gcp.vertex_ai" | "vertex_ai" | "gemini" => "google".to_string(),
            _ => sanitize_label(&low, 48),
        };
    }
    if event_name.starts_with("claude_code.") || model.to_ascii_lowercase().starts_with("claude") {
        return "anthropic".to_string();
    }
    "otlp".to_string()
}

fn normalize_token_counts(attrs: &AttrMap, engine: &str, event_name: &str) -> (i64, i64, i64, i64) {
    let raw_in = pick_i64(
        attrs,
        &[
            "gen_ai.usage.input_tokens",
            "gen_ai.usage.prompt_tokens",
            "llm.usage.prompt_tokens",
            "llm.token_count.prompt",
            "input_tokens",
            "prompt_tokens",
        ],
    )
    .unwrap_or(0)
    .max(0);
    let out = pick_i64(
        attrs,
        &[
            "gen_ai.usage.output_tokens",
            "gen_ai.usage.completion_tokens",
            "llm.usage.completion_tokens",
            "llm.token_count.completion",
            "output_tokens",
            "completion_tokens",
        ],
    )
    .unwrap_or(0)
    .max(0);
    let cache_read = pick_i64(
        attrs,
        &[
            "gen_ai.usage.cache_read.input_tokens",
            "gen_ai.usage.cached_input_tokens",
            "gen_ai.usage.prompt_tokens_details.cached_tokens",
            "llm.usage.cache_read_input_tokens",
            "cache_read_tokens",
            "cache_read_input_tokens",
        ],
    )
    .unwrap_or(0)
    .max(0);
    let cache_create = pick_i64(
        attrs,
        &[
            "gen_ai.usage.cache_creation.input_tokens",
            "llm.usage.cache_creation_input_tokens",
            "cache_creation_tokens",
            "cache_creation_input_tokens",
        ],
    )
    .unwrap_or(0)
    .max(0);
    let reasoning = pick_i64(
        attrs,
        &[
            "gen_ai.usage.reasoning_tokens",
            "gen_ai.usage.output_tokens_details.reasoning_tokens",
            "llm.usage.reasoning_tokens",
            "reasoning_tokens",
        ],
    )
    .unwrap_or(0)
    .max(0);

    // Anthropic / Claude Code OTel reports uncached input_tokens separately from
    // cache_read_tokens and cache_creation_tokens; align with `agents.rs`.
    let anthropic_split = event_name.starts_with("claude_code.")
        || engine == "anthropic"
        || attrs.contains_key("cache_read_tokens")
        || attrs.contains_key("cache_creation_tokens")
        || attrs.contains_key("cache_creation_input_tokens")
        || cache_read > raw_in;

    let total_in = if anthropic_split {
        raw_in
            .saturating_add(cache_read)
            .saturating_add(cache_create)
    } else {
        raw_in
    };
    let clamped_cached = cache_read.min(total_in);
    let clamped_reasoning = if out > 0 { reasoning.min(out) } else { 0 };
    (total_in, out, clamped_cached, clamped_reasoning)
}

fn is_genai_span(span: &ParsedSpan) -> bool {
    let a = &span.attrs;
    a.contains_key("gen_ai.request.model")
        || a.contains_key("gen_ai.response.model")
        || a.contains_key("gen_ai.system")
        || a.contains_key("gen_ai.provider.name")
        || a.contains_key("gen_ai.usage.input_tokens")
        || a.contains_key("gen_ai.usage.output_tokens")
        || a.contains_key("llm.model_name")
        || a.contains_key("llm.request.model")
        || a.contains_key("llm.usage.prompt_tokens")
        || a.contains_key("llm.token_count.prompt")
        || (a.contains_key("model")
            && (a.contains_key("input_tokens") || a.contains_key("output_tokens")))
}

fn span_to_record(
    res_attrs: &AttrMap,
    scope_name: &str,
    span: ParsedSpan,
) -> Option<RequestRecord> {
    if !is_genai_span(&span) {
        return None;
    }

    let model = pick_str(
        &span.attrs,
        &[
            "gen_ai.response.model",
            "gen_ai.request.model",
            "llm.model_name",
            "llm.request.model",
            "model",
        ],
    )
    .map(|s| sanitize_label(s, 128))
    .filter(|s| !s.is_empty())
    .unwrap_or_else(|| "unknown".to_string());

    let engine = normalize_engine(&span.attrs, &model, "");
    let client = normalize_harness_name(&span.attrs, res_attrs, scope_name, "");
    let (input_tokens, output_tokens, cached_tokens, reasoning_tokens) =
        normalize_token_counts(&span.attrs, &engine, "");

    let status = pick_i64(
        &span.attrs,
        &[
            "http.response.status_code",
            "http.status_code",
            "status_code",
        ],
    )
    .unwrap_or_else(|| {
        if span.status_code == 2 || span.attrs.contains_key("error.type") {
            500
        } else {
            200
        }
    });

    // Skip empty non-error wrapper spans (e.g., agent orchestrator spans with 0 tokens and no model)
    if model == "unknown" && input_tokens == 0 && output_tokens == 0 && status < 400 {
        return None;
    }

    let ts = if span.end_ns > 0 {
        (span.end_ns / 1_000_000_000) as i64
    } else if span.start_ns > 0 {
        (span.start_ns / 1_000_000_000) as i64
    } else {
        Utc::now().timestamp()
    };

    let duration_ms = if span.start_ns > 0 && span.end_ns >= span.start_ns {
        Some(((span.end_ns - span.start_ns) / 1_000_000) as i64)
    } else if let Some(ms) = pick_f64(&span.attrs, &["duration_ms", "llm.latency_ms"]) {
        Some(ms.max(0.0).round() as i64)
    } else {
        pick_f64(&span.attrs, &["gen_ai.client.operation.duration"])
            .map(|s| (s.max(0.0) * 1000.0).round() as i64)
    };

    let ttft_ms = if let Some(ms) = pick_f64(
        &span.attrs,
        &[
            "gen_ai.server.time_to_first_token_ms",
            "llm.time_to_first_token_ms",
            "ttft_ms",
        ],
    ) {
        Some(ms.max(0.0).round() as i64)
    } else if let Some(sec) = pick_f64(&span.attrs, &["gen_ai.server.time_to_first_token"]) {
        Some((sec.max(0.0) * 1000.0).round() as i64)
    } else if let Some(ev_ns) = span.first_token_event_ns {
        if span.start_ns > 0 && ev_ns >= span.start_ns {
            Some(((ev_ns - span.start_ns) / 1_000_000) as i64)
        } else {
            None
        }
    } else {
        None
    };

    let ttfa_ms = if let Some(ms) = pick_f64(&span.attrs, &["ttfa_ms"]) {
        Some(ms.max(0.0).round() as i64)
    } else {
        pick_f64(&span.attrs, &["gen_ai.server.time_to_first_answer"])
            .map(|sec| (sec.max(0.0) * 1000.0).round() as i64)
    };

    let decode_x10 = compute_decode_x10(&span.attrs, output_tokens, duration_ms, ttft_ms);

    let finish = pick_str(
        &span.attrs,
        &[
            "gen_ai.response.finish_reasons",
            "gen_ai.response.finish_reason",
            "llm.finish_reason",
            "finish_reason",
            "stop_reason",
        ],
    )
    .map(|s| sanitize_label(s, 32))
    .unwrap_or_else(|| {
        if status >= 400 {
            "error".to_string()
        } else if output_tokens > 0 {
            "stop".to_string()
        } else {
            "unlogged".to_string()
        }
    });

    let session_key = pick_str(
        &span.attrs,
        &[
            "gen_ai.conversation.id",
            "session.id",
            "claude_code.session_id",
            "conversation.id",
            "thread.id",
            "traceloop.association.properties.session_id",
            "session_id",
        ],
    )
    .map(|s| sanitize_label(s, 128))
    .unwrap_or_default();

    let trace_id = pick_str(&span.attrs, &["gen_ai.response.id", "request_id"])
        .map(|s| sanitize_label(s, 128))
        .filter(|s| !s.is_empty())
        .or_else(|| (!span.trace_id.is_empty()).then(|| span.trace_id.clone()))
        .unwrap_or_else(|| format!("otlp-{}", &Uuid::new_v4().simple().to_string()[..12]));

    let raw_ts = if !span.span_id.is_empty() {
        format!("{}:{}", span.start_ns, span.span_id)
    } else if span.start_ns > 0 {
        format!("{}:{}", span.start_ns, sanitize_label(&span.name, 24))
    } else {
        format!("{ts}.{}", &Uuid::new_v4().simple().to_string()[..6])
    };

    Some(RequestRecord {
        ts,
        source: "otlp:traces".to_string(),
        model,
        client,
        engine,
        via: "otlp".to_string(),
        status,
        input_tokens,
        output_tokens,
        cached_tokens,
        reasoning_tokens,
        duration_ms,
        ttft_ms,
        ttfa_ms,
        decode_x10,
        finish,
        trace_id,
        session_key,
        raw_ts,
    })
}

fn log_to_record(res_attrs: &AttrMap, scope_name: &str, log: ParsedLog) -> Option<RequestRecord> {
    let event_name = if !log.event_name.is_empty() {
        log.event_name.as_str()
    } else {
        pick_str(&log.attrs, &["event.name"]).unwrap_or("")
    };

    let is_claude_api = matches!(
        event_name,
        "claude_code.api_request" | "api_request" | "claude_code.api_error" | "api_error"
    );
    let is_genai_event = event_name.starts_with("gen_ai.")
        || log.attrs.contains_key("gen_ai.request.model")
        || log.attrs.contains_key("gen_ai.response.model")
        || log.attrs.contains_key("gen_ai.usage.input_tokens")
        || (log.attrs.contains_key("model")
            && (log.attrs.contains_key("input_tokens")
                || log.attrs.contains_key("output_tokens")
                || log.attrs.contains_key("status_code")));

    if !is_claude_api && !is_genai_event {
        return None;
    }

    let model = pick_str(
        &log.attrs,
        &[
            "gen_ai.response.model",
            "gen_ai.request.model",
            "llm.model_name",
            "model",
        ],
    )
    .map(|s| sanitize_label(s, 128))
    .filter(|s| !s.is_empty())
    .unwrap_or_else(|| "unknown".to_string());

    let engine = normalize_engine(&log.attrs, &model, event_name);
    let client = normalize_harness_name(&log.attrs, res_attrs, scope_name, event_name);
    let (input_tokens, output_tokens, cached_tokens, reasoning_tokens) =
        normalize_token_counts(&log.attrs, &engine, event_name);

    let is_err_event = matches!(event_name, "claude_code.api_error" | "api_error")
        || log.attrs.contains_key("error.type");
    let status = pick_i64(
        &log.attrs,
        &[
            "http.response.status_code",
            "http.status_code",
            "status_code",
        ],
    )
    .unwrap_or(if is_err_event { 500 } else { 200 });

    if !is_err_event && input_tokens == 0 && output_tokens == 0 && model == "unknown" {
        return None;
    }

    let ts_ns = if log.time_ns > 0 {
        log.time_ns
    } else {
        log.observed_ns
    };
    let ts = if ts_ns > 0 {
        (ts_ns / 1_000_000_000) as i64
    } else {
        Utc::now().timestamp()
    };

    let duration_ms = if let Some(ms) = pick_f64(&log.attrs, &["duration_ms", "llm.latency_ms"]) {
        Some(ms.max(0.0).round() as i64)
    } else {
        pick_f64(&log.attrs, &["gen_ai.client.operation.duration"])
            .map(|s| (s.max(0.0) * 1000.0).round() as i64)
    };

    let ttft_ms = if let Some(ms) = pick_f64(
        &log.attrs,
        &[
            "gen_ai.server.time_to_first_token_ms",
            "llm.time_to_first_token_ms",
            "ttft_ms",
        ],
    ) {
        Some(ms.max(0.0).round() as i64)
    } else {
        pick_f64(&log.attrs, &["gen_ai.server.time_to_first_token"])
            .map(|s| (s.max(0.0) * 1000.0).round() as i64)
    };

    let ttfa_ms = if let Some(ms) = pick_f64(&log.attrs, &["ttfa_ms"]) {
        Some(ms.max(0.0).round() as i64)
    } else {
        pick_f64(&log.attrs, &["gen_ai.server.time_to_first_answer"])
            .map(|s| (s.max(0.0) * 1000.0).round() as i64)
    };

    let decode_x10 = compute_decode_x10(&log.attrs, output_tokens, duration_ms, ttft_ms);

    let finish = pick_str(
        &log.attrs,
        &[
            "gen_ai.response.finish_reasons",
            "gen_ai.response.finish_reason",
            "llm.finish_reason",
            "finish_reason",
            "stop_reason",
        ],
    )
    .map(|s| sanitize_label(s, 32))
    .unwrap_or_else(|| {
        if status >= 400 || is_err_event {
            "error".to_string()
        } else if output_tokens > 0 {
            "stop".to_string()
        } else {
            "unlogged".to_string()
        }
    });

    let session_key = pick_str(
        &log.attrs,
        &[
            "session.id",
            "claude_code.session_id",
            "gen_ai.conversation.id",
            "conversation.id",
            "session_id",
        ],
    )
    .map(|s| sanitize_label(s, 128))
    .unwrap_or_default();

    let trace_id = pick_str(&log.attrs, &["gen_ai.response.id", "request_id"])
        .map(|s| sanitize_label(s, 128))
        .filter(|s| !s.is_empty())
        .or_else(|| (!log.trace_id.is_empty()).then(|| log.trace_id.clone()))
        .unwrap_or_else(|| format!("otlp-{}", &Uuid::new_v4().simple().to_string()[..12]));

    let raw_ts = if ts_ns > 0 {
        format!("{ts_ns}:{}", sanitize_label(event_name, 24))
    } else {
        format!("{ts}.{}", &Uuid::new_v4().simple().to_string()[..6])
    };

    Some(RequestRecord {
        ts,
        source: "otlp:logs".to_string(),
        model,
        client,
        engine,
        via: "otlp".to_string(),
        status,
        input_tokens,
        output_tokens,
        cached_tokens,
        reasoning_tokens,
        duration_ms,
        ttft_ms,
        ttfa_ms,
        decode_x10,
        finish,
        trace_id,
        session_key,
        raw_ts,
    })
}

fn compute_decode_x10(
    attrs: &AttrMap,
    output_tokens: i64,
    duration_ms: Option<i64>,
    ttft_ms: Option<i64>,
) -> Option<i64> {
    if let Some(tps) = pick_f64(attrs, &["decode_tok_s", "tokens_per_second"]) {
        if tps > 0.0 && tps.is_finite() {
            return Some((tps * 10.0).round() as i64);
        }
    }
    if let Some(tpot) = pick_f64(attrs, &["gen_ai.server.time_per_output_token"]) {
        if tpot > 1e-6 && tpot.is_finite() {
            return Some(((1.0 / tpot) * 10.0).round() as i64);
        }
    }
    if output_tokens > 0 {
        if let Some(dur_ms) = duration_ms {
            let gen_ms = match ttft_ms {
                Some(t) if dur_ms > t + 5 => dur_ms - t,
                _ => dur_ms,
            };
            if gen_ms > 5 {
                let tps = output_tokens as f64 / (gen_ms as f64 / 1000.0);
                if tps.is_finite() && tps > 0.0 {
                    return Some((tps * 10.0).round() as i64);
                }
            }
        }
    }
    None
}

// ---------------------------------------------------------------------------
// OTLP/HTTP JSON decoder
// ---------------------------------------------------------------------------

fn json_u64(v: Option<&Value>) -> u64 {
    let Some(v) = v else { return 0 };
    if let Some(u) = v.as_u64() {
        return u;
    }
    if let Some(s) = v.as_str() {
        return s.trim().parse::<u64>().unwrap_or(0);
    }
    if let Some(f) = v.as_f64() {
        if f > 0.0 && f.is_finite() {
            return f as u64;
        }
    }
    0
}

fn json_any_value(v: &Value) -> Option<AttrVal> {
    let obj = v.as_object()?;
    if let Some(s) = obj.get("stringValue").and_then(|v| v.as_str()) {
        return Some(AttrVal::Str(s.to_string()));
    }
    if let Some(iv) = obj.get("intValue") {
        if let Some(i) = iv.as_i64() {
            return Some(AttrVal::Int(i));
        }
        if let Some(i) = iv.as_str().and_then(|s| s.trim().parse::<i64>().ok()) {
            return Some(AttrVal::Int(i));
        }
    }
    if let Some(dv) = obj.get("doubleValue") {
        if let Some(f) = dv.as_f64().filter(|f| f.is_finite()) {
            return Some(AttrVal::Float(f));
        }
        if let Some(s) = dv
            .as_str()
            .and_then(|s| s.trim().parse::<f64>().ok())
            .filter(|f| f.is_finite())
        {
            return Some(AttrVal::Float(s));
        }
    }
    if let Some(arr) = obj
        .get("arrayValue")
        .and_then(|a| a.get("values"))
        .and_then(|v| v.as_array())
    {
        for elem in arr {
            if let Some(AttrVal::Str(s)) = json_any_value(elem) {
                if !s.trim().is_empty() {
                    return Some(AttrVal::FirstStr(s));
                }
            }
        }
    }
    None
}

fn parse_json_attrs(arr: Option<&Value>, allow_fn: fn(&str) -> bool) -> AttrMap {
    let mut out = AttrMap::new();
    let Some(items) = arr.and_then(|v| v.as_array()) else {
        return out;
    };
    for kv in items {
        let Some(k) = kv.get("key").and_then(|v| v.as_str()) else {
            continue;
        };
        if !allow_fn(k) {
            continue;
        }
        if let Some(val) = kv.get("value").and_then(json_any_value) {
            out.insert(k.to_string(), val);
        }
    }
    out
}

fn parse_traces_json(bytes: &[u8]) -> Result<Vec<ResourceGroup<ParsedSpan>>, OtlpError> {
    let root: Value = serde_json::from_slice(bytes)
        .map_err(|e| OtlpError::Invalid(format!("invalid OTLP trace JSON: {e}")))?;
    let Some(obj) = root.as_object() else {
        return Err(OtlpError::Invalid(
            "OTLP trace payload must be a JSON object".to_string(),
        ));
    };
    let mut groups = Vec::new();
    let Some(res_spans) = obj.get("resourceSpans").and_then(|v| v.as_array()) else {
        return Ok(groups);
    };
    for rs in res_spans {
        let res_attrs = parse_json_attrs(
            rs.get("resource").and_then(|r| r.get("attributes")),
            is_allowed_resource_attr,
        );
        let Some(scope_spans) = rs.get("scopeSpans").and_then(|v| v.as_array()) else {
            continue;
        };
        for ss in scope_spans {
            let scope_name = ss
                .get("scope")
                .and_then(|s| s.get("name"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let mut spans = Vec::new();
            if let Some(raw_spans) = ss.get("spans").and_then(|v| v.as_array()) {
                for sp in raw_spans {
                    let attrs = parse_json_attrs(sp.get("attributes"), is_allowed_item_attr);
                    let status_code = sp
                        .get("status")
                        .and_then(|s| s.get("code"))
                        .map(|c| {
                            if let Some(i) = c.as_i64() {
                                i as i32
                            } else if let Some(s) = c.as_str() {
                                match s {
                                    "STATUS_CODE_ERROR" | "ERROR" => 2,
                                    "STATUS_CODE_OK" | "OK" => 1,
                                    _ => 0,
                                }
                            } else {
                                0
                            }
                        })
                        .unwrap_or(0);
                    let mut first_token_event_ns = None;
                    if let Some(events) = sp.get("events").and_then(|v| v.as_array()) {
                        for ev in events {
                            let ev_name = ev
                                .get("name")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_ascii_lowercase();
                            if ev_name.contains("first_token")
                                || ev_name == "gen_ai.content.completion"
                            {
                                let t = json_u64(ev.get("timeUnixNano"));
                                if t > 0 {
                                    first_token_event_ns =
                                        Some(first_token_event_ns.map_or(t, |cur: u64| cur.min(t)));
                                }
                            }
                        }
                    }
                    spans.push(ParsedSpan {
                        trace_id: sp
                            .get("traceId")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string(),
                        span_id: sp
                            .get("spanId")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string(),
                        name: sp
                            .get("name")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string(),
                        start_ns: json_u64(sp.get("startTimeUnixNano")),
                        end_ns: json_u64(sp.get("endTimeUnixNano")),
                        status_code,
                        first_token_event_ns,
                        attrs,
                    });
                }
            }
            groups.push(ResourceGroup {
                resource_attrs: res_attrs.clone(),
                scope_name,
                items: spans,
            });
        }
    }
    Ok(groups)
}

fn parse_logs_json(bytes: &[u8]) -> Result<Vec<ResourceGroup<ParsedLog>>, OtlpError> {
    let root: Value = serde_json::from_slice(bytes)
        .map_err(|e| OtlpError::Invalid(format!("invalid OTLP logs JSON: {e}")))?;
    let Some(obj) = root.as_object() else {
        return Err(OtlpError::Invalid(
            "OTLP logs payload must be a JSON object".to_string(),
        ));
    };
    let mut groups = Vec::new();
    let Some(res_logs) = obj.get("resourceLogs").and_then(|v| v.as_array()) else {
        return Ok(groups);
    };
    for rl in res_logs {
        let res_attrs = parse_json_attrs(
            rl.get("resource").and_then(|r| r.get("attributes")),
            is_allowed_resource_attr,
        );
        let Some(scope_logs) = rl.get("scopeLogs").and_then(|v| v.as_array()) else {
            continue;
        };
        for sl in scope_logs {
            let scope_name = sl
                .get("scope")
                .and_then(|s| s.get("name"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let mut logs = Vec::new();
            if let Some(raw_logs) = sl.get("logRecords").and_then(|v| v.as_array()) {
                for lr in raw_logs {
                    // Explicitly ignore `body` to guarantee zero prompt/output persistence.
                    let attrs = parse_json_attrs(lr.get("attributes"), is_allowed_item_attr);
                    logs.push(ParsedLog {
                        time_ns: json_u64(lr.get("timeUnixNano")),
                        observed_ns: json_u64(lr.get("observedTimeUnixNano")),
                        trace_id: lr
                            .get("traceId")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string(),
                        event_name: lr
                            .get("eventName")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string(),
                        attrs,
                    });
                }
            }
            groups.push(ResourceGroup {
                resource_attrs: res_attrs.clone(),
                scope_name,
                items: logs,
            });
        }
    }
    Ok(groups)
}

// ---------------------------------------------------------------------------
// Minimal zero-dependency OTLP Protobuf wire decoder (bounded, zero unsafe)
// ---------------------------------------------------------------------------

struct ProtoReader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> ProtoReader<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    fn is_eof(&self) -> bool {
        self.pos >= self.buf.len()
    }

    fn read_varint(&mut self) -> Result<u64, OtlpError> {
        let mut out = 0u64;
        let mut shift = 0u32;
        while shift < 64 {
            if self.pos >= self.buf.len() {
                return Err(OtlpError::Invalid("truncated protobuf varint".to_string()));
            }
            let b = self.buf[self.pos];
            self.pos += 1;
            out |= u64::from(b & 0x7f) << shift;
            if (b & 0x80) == 0 {
                return Ok(out);
            }
            shift += 7;
        }
        Err(OtlpError::Invalid("malformed protobuf varint".to_string()))
    }

    fn read_tag(&mut self) -> Result<(u32, u8), OtlpError> {
        let tag = self.read_varint()?;
        let wire = (tag & 0x07) as u8;
        let field = (tag >> 3) as u32;
        if field == 0 {
            return Err(OtlpError::Invalid("invalid protobuf field 0".to_string()));
        }
        Ok((field, wire))
    }

    fn read_fixed64(&mut self) -> Result<u64, OtlpError> {
        if self.pos + 8 > self.buf.len() {
            return Err(OtlpError::Invalid("truncated protobuf fixed64".to_string()));
        }
        let mut arr = [0u8; 8];
        arr.copy_from_slice(&self.buf[self.pos..self.pos + 8]);
        self.pos += 8;
        Ok(u64::from_le_bytes(arr))
    }

    fn read_bytes(&mut self) -> Result<&'a [u8], OtlpError> {
        let len = self.read_varint()? as usize;
        if self.pos.saturating_add(len) > self.buf.len() {
            return Err(OtlpError::Invalid(
                "truncated protobuf length-delimited field".to_string(),
            ));
        }
        let slice = &self.buf[self.pos..self.pos + len];
        self.pos += len;
        Ok(slice)
    }

    fn read_string(&mut self) -> Result<String, OtlpError> {
        let b = self.read_bytes()?;
        Ok(String::from_utf8_lossy(b).into_owned())
    }

    fn skip_field(&mut self, wire: u8) -> Result<(), OtlpError> {
        match wire {
            0 => {
                self.read_varint()?;
                Ok(())
            }
            1 => {
                self.read_fixed64()?;
                Ok(())
            }
            2 => {
                self.read_bytes()?;
                Ok(())
            }
            5 => {
                if self.pos + 4 > self.buf.len() {
                    return Err(OtlpError::Invalid("truncated protobuf fixed32".to_string()));
                }
                self.pos += 4;
                Ok(())
            }
            other => Err(OtlpError::Invalid(format!(
                "unsupported protobuf wire type {other}"
            ))),
        }
    }
}

fn proto_any_value(buf: &[u8], depth: usize) -> Result<Option<AttrVal>, OtlpError> {
    if depth >= MAX_PROTO_DEPTH {
        return Ok(None);
    }
    let mut r = ProtoReader::new(buf);
    let mut result = None;
    while !r.is_eof() {
        let (field, wire) = r.read_tag()?;
        match (field, wire) {
            (1, 2) => result = Some(AttrVal::Str(r.read_string()?)),
            (2, 0) => {
                let _ = r.read_varint()?;
            }
            (3, 0) => result = Some(AttrVal::Int(r.read_varint()? as i64)),
            (4, 1) => {
                let f = f64::from_bits(r.read_fixed64()?);
                if f.is_finite() {
                    result = Some(AttrVal::Float(f));
                }
            }
            (5, 2) => {
                // ArrayValue { repeated AnyValue values = 1; }
                let arr_buf = r.read_bytes()?;
                let mut ar = ProtoReader::new(arr_buf);
                while !ar.is_eof() {
                    let (af, aw) = ar.read_tag()?;
                    if af == 1 && aw == 2 {
                        let elem = ar.read_bytes()?;
                        if result.is_none() {
                            if let Some(AttrVal::Str(s)) = proto_any_value(elem, depth + 1)? {
                                if !s.trim().is_empty() {
                                    result = Some(AttrVal::FirstStr(s));
                                }
                            }
                        }
                    } else {
                        ar.skip_field(aw)?;
                    }
                }
            }
            _ => r.skip_field(wire)?,
        }
    }
    Ok(result)
}

fn proto_key_value(
    buf: &[u8],
    allow_fn: fn(&str) -> bool,
) -> Result<Option<(String, AttrVal)>, OtlpError> {
    let mut r = ProtoReader::new(buf);
    let mut key = String::new();
    let mut val_slice: Option<&[u8]> = None;
    while !r.is_eof() {
        let (field, wire) = r.read_tag()?;
        match (field, wire) {
            (1, 2) => key = r.read_string()?,
            (2, 2) => val_slice = Some(r.read_bytes()?),
            _ => r.skip_field(wire)?,
        }
    }
    if key.is_empty() || !allow_fn(&key) {
        return Ok(None);
    }
    let Some(vs) = val_slice else {
        return Ok(None);
    };
    Ok(proto_any_value(vs, 0)?.map(|v| (key, v)))
}

fn proto_resource_attrs(buf: &[u8]) -> Result<AttrMap, OtlpError> {
    let mut r = ProtoReader::new(buf);
    let mut out = AttrMap::new();
    while !r.is_eof() {
        let (field, wire) = r.read_tag()?;
        if field == 1 && wire == 2 {
            let kv = r.read_bytes()?;
            if let Some((k, v)) = proto_key_value(kv, is_allowed_resource_attr)? {
                out.insert(k, v);
            }
        } else {
            r.skip_field(wire)?;
        }
    }
    Ok(out)
}

fn proto_scope_name(buf: &[u8]) -> Result<String, OtlpError> {
    let mut r = ProtoReader::new(buf);
    let mut name = String::new();
    while !r.is_eof() {
        let (field, wire) = r.read_tag()?;
        if field == 1 && wire == 2 {
            name = r.read_string()?;
        } else {
            r.skip_field(wire)?;
        }
    }
    Ok(name)
}

fn proto_span(buf: &[u8]) -> Result<ParsedSpan, OtlpError> {
    let mut r = ProtoReader::new(buf);
    let mut span = ParsedSpan::default();
    while !r.is_eof() {
        let (field, wire) = r.read_tag()?;
        match (field, wire) {
            (1, 2) => span.trace_id = hex::encode(r.read_bytes()?),
            (2, 2) => span.span_id = hex::encode(r.read_bytes()?),
            (5, 2) => span.name = r.read_string()?,
            (7, 1) => span.start_ns = r.read_fixed64()?,
            (8, 1) => span.end_ns = r.read_fixed64()?,
            (9, 2) => {
                let kv = r.read_bytes()?;
                if let Some((k, v)) = proto_key_value(kv, is_allowed_item_attr)? {
                    span.attrs.insert(k, v);
                }
            }
            (11, 2) => {
                // Span.Event { fixed64 time_unix_nano = 1; string name = 2; }
                let ev_buf = r.read_bytes()?;
                let mut er = ProtoReader::new(ev_buf);
                let mut t = 0u64;
                let mut ev_name = String::new();
                while !er.is_eof() {
                    let (ef, ew) = er.read_tag()?;
                    match (ef, ew) {
                        (1, 1) => t = er.read_fixed64()?,
                        (2, 2) => ev_name = er.read_string()?,
                        _ => er.skip_field(ew)?,
                    }
                }
                let low = ev_name.to_ascii_lowercase();
                if t > 0 && (low.contains("first_token") || low == "gen_ai.content.completion") {
                    span.first_token_event_ns =
                        Some(span.first_token_event_ns.map_or(t, |cur| cur.min(t)));
                }
            }
            (15, 2) => {
                // Status { string message = 2; StatusCode code = 3; }
                let st_buf = r.read_bytes()?;
                let mut sr = ProtoReader::new(st_buf);
                while !sr.is_eof() {
                    let (sf, sw) = sr.read_tag()?;
                    if sf == 3 && sw == 0 {
                        span.status_code = sr.read_varint()? as i32;
                    } else {
                        sr.skip_field(sw)?;
                    }
                }
            }
            _ => r.skip_field(wire)?,
        }
    }
    Ok(span)
}

fn parse_traces_proto(bytes: &[u8]) -> Result<Vec<ResourceGroup<ParsedSpan>>, OtlpError> {
    let mut r = ProtoReader::new(bytes);
    let mut groups = Vec::new();
    while !r.is_eof() {
        let (field, wire) = r.read_tag()?;
        if field == 1 && wire == 2 {
            // ResourceSpans { Resource resource = 1; repeated ScopeSpans scope_spans = 2; }
            let rs_buf = r.read_bytes()?;
            let mut rsr = ProtoReader::new(rs_buf);
            let mut res_attrs = AttrMap::new();
            let mut scope_bufs: Vec<&[u8]> = Vec::new();
            while !rsr.is_eof() {
                let (rf, rw) = rsr.read_tag()?;
                match (rf, rw) {
                    (1, 2) => res_attrs = proto_resource_attrs(rsr.read_bytes()?)?,
                    (2, 2) => scope_bufs.push(rsr.read_bytes()?),
                    _ => rsr.skip_field(rw)?,
                }
            }
            for sb in scope_bufs {
                let mut ssr = ProtoReader::new(sb);
                let mut scope_name = String::new();
                let mut spans = Vec::new();
                while !ssr.is_eof() {
                    let (sf, sw) = ssr.read_tag()?;
                    match (sf, sw) {
                        (1, 2) => scope_name = proto_scope_name(ssr.read_bytes()?)?,
                        (2, 2) => spans.push(proto_span(ssr.read_bytes()?)?),
                        _ => ssr.skip_field(sw)?,
                    }
                }
                groups.push(ResourceGroup {
                    resource_attrs: res_attrs.clone(),
                    scope_name,
                    items: spans,
                });
            }
        } else {
            r.skip_field(wire)?;
        }
    }
    Ok(groups)
}

fn proto_log_record(buf: &[u8]) -> Result<ParsedLog, OtlpError> {
    let mut r = ProtoReader::new(buf);
    let mut log = ParsedLog::default();
    while !r.is_eof() {
        let (field, wire) = r.read_tag()?;
        match (field, wire) {
            (1, 1) => log.time_ns = r.read_fixed64()?,
            (6, 2) => {
                let kv = r.read_bytes()?;
                if let Some((k, v)) = proto_key_value(kv, is_allowed_item_attr)? {
                    log.attrs.insert(k, v);
                }
            }
            (9, 2) => log.trace_id = hex::encode(r.read_bytes()?),
            (11, 1) => log.observed_ns = r.read_fixed64()?,
            (12, 2) => log.event_name = r.read_string()?,
            // Field 5 is `body` — explicitly skipped to guarantee zero content ingestion.
            _ => r.skip_field(wire)?,
        }
    }
    Ok(log)
}

fn parse_logs_proto(bytes: &[u8]) -> Result<Vec<ResourceGroup<ParsedLog>>, OtlpError> {
    let mut r = ProtoReader::new(bytes);
    let mut groups = Vec::new();
    while !r.is_eof() {
        let (field, wire) = r.read_tag()?;
        if field == 1 && wire == 2 {
            // ResourceLogs { Resource resource = 1; repeated ScopeLogs scope_logs = 2; }
            let rl_buf = r.read_bytes()?;
            let mut rlr = ProtoReader::new(rl_buf);
            let mut res_attrs = AttrMap::new();
            let mut scope_bufs: Vec<&[u8]> = Vec::new();
            while !rlr.is_eof() {
                let (rf, rw) = rlr.read_tag()?;
                match (rf, rw) {
                    (1, 2) => res_attrs = proto_resource_attrs(rlr.read_bytes()?)?,
                    (2, 2) => scope_bufs.push(rlr.read_bytes()?),
                    _ => rlr.skip_field(rw)?,
                }
            }
            for sb in scope_bufs {
                let mut slr = ProtoReader::new(sb);
                let mut scope_name = String::new();
                let mut logs = Vec::new();
                while !slr.is_eof() {
                    let (sf, sw) = slr.read_tag()?;
                    match (sf, sw) {
                        (1, 2) => scope_name = proto_scope_name(slr.read_bytes()?)?,
                        (2, 2) => logs.push(proto_log_record(slr.read_bytes()?)?),
                        _ => slr.skip_field(sw)?,
                    }
                }
                groups.push(ResourceGroup {
                    resource_attrs: res_attrs.clone(),
                    scope_name,
                    items: logs,
                });
            }
        } else {
            r.skip_field(wire)?;
        }
    }
    Ok(groups)
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{write::GzEncoder, Compression};
    use std::io::Write;

    fn pb_varint(out: &mut Vec<u8>, mut v: u64) {
        loop {
            let mut b = (v & 0x7f) as u8;
            v >>= 7;
            if v != 0 {
                b |= 0x80;
            }
            out.push(b);
            if v == 0 {
                break;
            }
        }
    }

    fn pb_bytes(out: &mut Vec<u8>, field: u32, data: &[u8]) {
        pb_varint(out, ((field as u64) << 3) | 2);
        pb_varint(out, data.len() as u64);
        out.extend_from_slice(data);
    }

    fn pb_fixed64(out: &mut Vec<u8>, field: u32, v: u64) {
        pb_varint(out, ((field as u64) << 3) | 1);
        out.extend_from_slice(&v.to_le_bytes());
    }

    fn pb_kv_str(key: &str, val: &str) -> Vec<u8> {
        let mut any = Vec::new();
        pb_bytes(&mut any, 1, val.as_bytes());
        let mut kv = Vec::new();
        pb_bytes(&mut kv, 1, key.as_bytes());
        pb_bytes(&mut kv, 2, &any);
        kv
    }

    fn pb_kv_int(key: &str, val: i64) -> Vec<u8> {
        let mut any = Vec::new();
        pb_varint(&mut any, 3 << 3);
        pb_varint(&mut any, val as u64);
        let mut kv = Vec::new();
        pb_bytes(&mut kv, 1, key.as_bytes());
        pb_bytes(&mut kv, 2, &any);
        kv
    }

    #[test]
    fn parses_otlp_json_traces_and_drops_prompt_content() {
        let payload = serde_json::json!({
            "resourceSpans": [{
                "resource": {
                    "attributes": [
                        {"key": "service.name", "value": {"stringValue": "pydantic-ai-agent"}}
                    ]
                },
                "scopeSpans": [{
                    "scope": {"name": "pydantic_ai"},
                    "spans": [
                        {
                            "traceId": "0123456789abcdef0123456789abcdef",
                            "spanId": "1111222233334444",
                            "name": "chat qwen3-32b",
                            "startTimeUnixNano": "1766000000000000000",
                            "endTimeUnixNano": "1766000002500000000",
                            "attributes": [
                                {"key": "gen_ai.provider.name", "value": {"stringValue": "ollama"}},
                                {"key": "gen_ai.request.model", "value": {"stringValue": "qwen3-32b"}},
                                {"key": "gen_ai.usage.input_tokens", "value": {"intValue": "4000"}},
                                {"key": "gen_ai.usage.output_tokens", "value": {"intValue": "200"}},
                                {"key": "gen_ai.usage.cache_read.input_tokens", "value": {"intValue": "3000"}},
                                {"key": "gen_ai.usage.reasoning_tokens", "value": {"intValue": "80"}},
                                {"key": "gen_ai.server.time_to_first_token", "value": {"doubleValue": 0.4}},
                                {"key": "gen_ai.conversation.id", "value": {"stringValue": "conv-99"}},
                                {"key": "gen_ai.response.finish_reasons", "value": {"arrayValue": {"values": [{"stringValue": "stop"}]}}},
                                {"key": "gen_ai.prompt", "value": {"stringValue": "TOP_SECRET_PROMPT_DO_NOT_STORE"}},
                                {"key": "gen_ai.completion", "value": {"stringValue": "TOP_SECRET_REPLY_DO_NOT_STORE"}}
                            ]
                        },
                        {
                            "traceId": "0123456789abcdef0123456789abcdef",
                            "spanId": "5555666677778888",
                            "name": "GET /internal/db",
                            "startTimeUnixNano": "1766000000000000000",
                            "endTimeUnixNano": "1766000000100000000",
                            "attributes": [{"key": "http.method", "value": {"stringValue": "GET"}}]
                        }
                    ]
                }]
            }]
        });

        let res = parse_otlp_traces(
            payload.to_string().as_bytes(),
            "application/json",
            None,
            DEFAULT_MAX_OTLP_BYTES,
        )
        .unwrap();
        assert_eq!(res.format, OtlpFormat::Json);
        assert_eq!(res.records.len(), 1);
        assert_eq!(res.skipped_items, 1);
        let r = &res.records[0];
        assert_eq!(r.source, "otlp:traces");
        assert_eq!(r.client, "pydanticai");
        assert_eq!(r.engine, "ollama");
        assert_eq!(r.model, "qwen3-32b");
        assert_eq!(r.input_tokens, 4000);
        assert_eq!(r.cached_tokens, 3000);
        assert_eq!(r.output_tokens, 200);
        assert_eq!(r.reasoning_tokens, 80);
        assert_eq!(r.duration_ms, Some(2500));
        assert_eq!(r.ttft_ms, Some(400));
        assert_eq!(r.finish, "stop");
        assert_eq!(r.session_key, "conv-99");
        let dbg = format!("{r:?}");
        assert!(!dbg.contains("TOP_SECRET_PROMPT"));
        assert!(!dbg.contains("TOP_SECRET_REPLY"));
    }

    #[test]
    fn parses_claude_code_otel_logs_and_gzip_protobuf_traces() {
        let logs_payload = serde_json::json!({
            "resourceLogs": [{
                "resource": {
                    "attributes": [{"key": "service.name", "value": {"stringValue": "claude-code"}}]
                },
                "scopeLogs": [{
                    "logRecords": [
                        {
                            "timeUnixNano": "1766001000000000000",
                            "eventName": "claude_code.api_request",
                            "body": {"stringValue": "SECRET_LOG_BODY_NEVER_STORED"},
                            "attributes": [
                                {"key": "model", "value": {"stringValue": "claude-sonnet-4-5"}},
                                {"key": "input_tokens", "value": {"intValue": "500"}},
                                {"key": "cache_read_tokens", "value": {"intValue": "9000"}},
                                {"key": "cache_creation_tokens", "value": {"intValue": "500"}},
                                {"key": "output_tokens", "value": {"intValue": "350"}},
                                {"key": "duration_ms", "value": {"intValue": "3500"}},
                                {"key": "session.id", "value": {"stringValue": "claude-sess-7"}}
                            ]
                        },
                        {
                            "timeUnixNano": "1766001010000000000",
                            "eventName": "claude_code.api_error",
                            "attributes": [
                                {"key": "model", "value": {"stringValue": "claude-sonnet-4-5"}},
                                {"key": "status_code", "value": {"intValue": "429"}},
                                {"key": "duration_ms", "value": {"intValue": "220"}}
                            ]
                        }
                    ]
                }]
            }]
        });

        let lres = parse_otlp_logs(
            logs_payload.to_string().as_bytes(),
            "application/json",
            None,
            DEFAULT_MAX_OTLP_BYTES,
        )
        .unwrap();
        assert_eq!(lres.records.len(), 2);
        let ok = &lres.records[0];
        assert_eq!(ok.client, "claude");
        assert_eq!(ok.engine, "anthropic");
        assert_eq!(ok.input_tokens, 10_000);
        assert_eq!(ok.cached_tokens, 9_000);
        assert_eq!(ok.output_tokens, 350);
        assert_eq!(ok.session_key, "claude-sess-7");
        assert!(!format!("{ok:?}").contains("SECRET_LOG_BODY"));
        assert_eq!(lres.records[1].status, 429);
        assert_eq!(lres.records[1].finish, "error");

        // Build gzipped OTLP Protobuf trace payload
        let mut span = Vec::new();
        pb_bytes(&mut span, 1, &[0xaa; 16]);
        pb_bytes(&mut span, 2, &[0xbb; 8]);
        pb_bytes(&mut span, 5, b"chat mistral-5-nano");
        pb_fixed64(&mut span, 7, 1_766_002_000_000_000_000);
        pb_fixed64(&mut span, 8, 1_766_002_001_000_000_000);
        pb_bytes(&mut span, 9, &pb_kv_str("gen_ai.system", "litellm"));
        pb_bytes(
            &mut span,
            9,
            &pb_kv_str("gen_ai.request.model", "mistral-5-nano-mxfp4"),
        );
        pb_bytes(&mut span, 9, &pb_kv_int("gen_ai.usage.input_tokens", 1200));
        pb_bytes(&mut span, 9, &pb_kv_int("gen_ai.usage.output_tokens", 90));
        pb_bytes(
            &mut span,
            9,
            &pb_kv_str("gen_ai.prompt", "SECRET_PROTO_PROMPT"),
        );

        let mut scope_spans = Vec::new();
        pb_bytes(&mut scope_spans, 2, &span);

        let mut resource = Vec::new();
        pb_bytes(
            &mut resource,
            1,
            &pb_kv_str("service.name", "litellm-proxy"),
        );

        let mut res_spans = Vec::new();
        pb_bytes(&mut res_spans, 1, &resource);
        pb_bytes(&mut res_spans, 2, &scope_spans);

        let mut req = Vec::new();
        pb_bytes(&mut req, 1, &res_spans);

        let mut gz = GzEncoder::new(Vec::new(), Compression::default());
        gz.write_all(&req).unwrap();
        let compressed = gz.finish().unwrap();

        let pres = parse_otlp_traces(
            &compressed,
            "application/x-protobuf",
            Some("gzip"),
            DEFAULT_MAX_OTLP_BYTES,
        )
        .unwrap();
        assert_eq!(pres.format, OtlpFormat::Protobuf);
        assert_eq!(pres.records.len(), 1);
        let pr = &pres.records[0];
        assert_eq!(pr.model, "mistral-5-nano-mxfp4");
        assert_eq!(pr.client, "litellm");
        assert_eq!(pr.input_tokens, 1200);
        assert_eq!(pr.output_tokens, 90);
        assert_eq!(pr.duration_ms, Some(1000));
        assert!(!format!("{pr:?}").contains("SECRET_PROTO_PROMPT"));

        // Reject gzip bomb: tiny compressed payload expanding past max_bytes (1024)
        let mut bomb_gz = GzEncoder::new(Vec::new(), Compression::best());
        bomb_gz.write_all(&vec![b' '; 4096]).unwrap();
        let bomb_bytes = bomb_gz.finish().unwrap();
        assert!(bomb_bytes.len() < 128);
        let bomb_err =
            parse_otlp_traces(&bomb_bytes, "application/json", Some("gzip"), 1024).unwrap_err();
        assert!(matches!(bomb_err, OtlpError::TooLarge(_)));
    }
}
