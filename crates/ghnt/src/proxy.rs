//! Forward-first transparent OpenAI/Anthropic/Ollama-compatible reverse proxy (`hyper` 1.x + `rustls`).
//!
//! - Uses a pooled HTTP/1.1 + HTTP/2 client with `rustls` (zero OpenSSL, no per-request CA reloads).
//! - Streams request bodies without buffering large multimodal payloads (supports `Transfer-Encoding: chunked`).
//! - Supports **hybrid multi-upstream routing** on one port: route local + cloud providers by
//!   model wildcard (`models = ["claude-*"]`), path prefix (`paths = ["/v1/messages"]`),
//!   explicit `/r/<route>/...` prefix, or `X-GHNT-Upstream: <route>` header, with aggregated
//!   `GET /v1/models` fanout and per-route API key header injection (`Authorization` / `x-api-key`).
//! - Yields raw SSE `Bytes` chunks to the client FIRST, cloning a ref-counted handle to an off-path
//!   `memchr` parser that captures exact `ttft_ms`, exact `ttfa_ms` (separating reasoning vs. answer),
//!   decode speed, and token/cache counts without ever storing prompt or completion text.

use crate::auth::ResolvedAuth;
use crate::config::{ProxyConfig, ProxyRouteConfig};
use crate::jsonl::is_generation_path;
use crate::models::RequestRecord;
use axum::{
    body::Body,
    extract::State,
    http::{HeaderMap, HeaderName, HeaderValue, Method, Request, Response, StatusCode, Uri},
    Router,
};
use bytes::Bytes;
use chrono::Utc;
use futures_util::StreamExt;
use http_body_util::{BodyExt, StreamBody};
use hyper::body::Frame;
use hyper_rustls::HttpsConnectorBuilder;
use hyper_util::client::legacy::{connect::HttpConnector, Client};
use hyper_util::rt::TokioExecutor;
use serde_json::Value;
use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;
use uuid::Uuid;

const HOP_BY_HOP: &[&str] = &[
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "te",
    "trailers",
    "transfer-encoding",
    "upgrade",
    "host",
    "x-ghnt-proxy-key",
    "x-ghnt-upstream",
];

const MAX_PEEK_BODY_BYTES: usize = 64 * 1024;
const STREAM_PREFIX_PEEK_BYTES: usize = 16 * 1024;

type PooledClient = Client<hyper_rustls::HttpsConnector<HttpConnector>, Body>;
pub type OnRecordFn = Arc<dyn Fn(RequestRecord) + Send + Sync>;

#[derive(Clone, Debug)]
struct CompiledRoute {
    name: String,
    upstream_base: String,
    upstream_host_header: String,
    engine_label: String,
    via_label: String,
    models: Vec<String>,
    paths: Vec<String>,
    strip_prefix: String,
    api_key_env: String,
    api_key_header: HeaderName,
    api_key_is_auth_bearer: bool,
    default: bool,
}

#[derive(Clone)]
struct ProxyState {
    client: PooledClient,
    routes: Arc<Vec<CompiledRoute>>,
    default_route_idx: usize,
    default_client: String,
    auth: ResolvedAuth,
    loopback_only: bool,
    timeout: Duration,
    on_record: OnRecordFn,
}

pub fn is_loopback_host(host: &str) -> bool {
    let trimmed = host.trim().trim_start_matches('[').trim_end_matches(']');
    if trimmed.eq_ignore_ascii_case("localhost") || trimmed == "::1" || trimmed == "127.0.0.1" {
        return true;
    }
    trimmed
        .parse::<std::net::IpAddr>()
        .is_ok_and(|ip| ip.is_loopback())
}

fn extract_host_from_authority(authority: &str) -> &str {
    let s = authority.trim();
    if let Some(rest) = s.strip_prefix('[') {
        rest.split(']').next().unwrap_or("")
    } else {
        s.split(':').next().unwrap_or("")
    }
}

/// Reject DNS-rebinding (`Host`) and cross-site browser CSRF (`Origin`, `Sec-Fetch-Site`)
/// when a server is bound to loopback.
pub fn is_allowed_loopback_request(headers: &HeaderMap) -> bool {
    if let Some(host_val) = headers.get(hyper::header::HOST) {
        let Ok(host_str) = host_val.to_str() else {
            return false;
        };
        if !is_loopback_host(extract_host_from_authority(host_str)) {
            return false;
        }
    }
    if let Some(sfs_val) = headers.get("sec-fetch-site") {
        let Ok(sfs) = sfs_val.to_str() else {
            return false;
        };
        if sfs.trim().eq_ignore_ascii_case("cross-site") {
            return false;
        }
    }
    if let Some(origin_val) = headers.get(hyper::header::ORIGIN) {
        let Ok(origin_str) = origin_val.to_str() else {
            return false;
        };
        let Ok(uri) = origin_str.trim().parse::<Uri>() else {
            return false;
        };
        let scheme_ok = matches!(uri.scheme_str(), Some("http" | "https"));
        let host_ok = uri.host().is_some_and(is_loopback_host);
        if !scheme_ok || !host_ok {
            return false;
        }
    }
    true
}

fn has_path_traversal(path_and_query: &str) -> bool {
    let path_only = path_and_query.split('?').next().unwrap_or(path_and_query);
    let lower = path_only.to_ascii_lowercase();
    if lower.contains("%2e%2e")
        || lower.contains("%2f")
        || lower.contains("%5c")
        || path_only.contains('\\')
    {
        return true;
    }
    path_only.split('/').any(|seg| seg == "..")
}

/// Case-insensitive wildcard matcher supporting `*` and `?` in O(N*M) without recursion.
pub fn glob_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.trim().to_ascii_lowercase().chars().collect();
    let t: Vec<char> = text.trim().to_ascii_lowercase().chars().collect();
    if p.is_empty() {
        return false;
    }
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star_idx, mut match_idx) = (None::<usize>, 0usize);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_idx = Some(pi);
            match_idx = ti;
            pi += 1;
        } else if let Some(si) = star_idx {
            pi = si + 1;
            match_idx += 1;
            ti = match_idx;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// Lightweight prefix scanner to extract `"model": "<id>"` from a streaming JSON body chunk
/// without buffering huge multimodal payloads.
fn extract_model_from_json_prefix(chunk: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(chunk).ok()?;
    let needle = "\"model\"";
    let mut rest = text;
    while let Some(idx) = rest.find(needle) {
        let after = &rest[idx + needle.len()..];
        let trimmed = after.trim_start();
        if let Some(after_colon) = trimmed.strip_prefix(':') {
            let after_ws = after_colon.trim_start();
            if let Some(after_quote) = after_ws.strip_prefix('"') {
                let mut out = String::new();
                let mut escaped = false;
                for ch in after_quote.chars() {
                    if escaped {
                        out.push(ch);
                        escaped = false;
                    } else if ch == '\\' {
                        escaped = true;
                    } else if ch == '"' {
                        if !out.trim().is_empty() {
                            return Some(out);
                        }
                        break;
                    } else {
                        out.push(ch);
                        if out.len() >= 128 {
                            break;
                        }
                    }
                }
            }
        }
        rest = after;
    }
    None
}

pub fn normalize_client_header(headers: &HeaderMap, default_client: &str) -> String {
    for name in [
        "x-ghnt-client",
        "x-client",
        "x-harness",
        "x-opencode-client",
    ] {
        if let Some(val) = headers.get(name).and_then(|v| v.to_str().ok()) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return trimmed.chars().take(64).collect();
            }
        }
    }
    if let Some(ua) = headers.get("user-agent").and_then(|v| v.to_str().ok()) {
        let low = ua.to_ascii_lowercase();
        for known in [
            "opencode", "hermes", "vibe", "claude", "codex", "cursor", "cline", "aider", "curl",
        ] {
            if low.contains(known) {
                return known.to_string();
            }
        }
        let tok: String = ua
            .trim()
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
            .collect();
        let tok_low = tok.to_ascii_lowercase();
        if !tok_low.is_empty() && tok_low != "mozilla" && tok_low != "python-urllib" {
            return tok_low.chars().take(48).collect();
        }
    }
    default_client.to_string()
}

pub fn extract_session_header(headers: &HeaderMap) -> String {
    for name in ["x-ghnt-session", "x-session-id", "x-conversation-id"] {
        if let Some(val) = headers.get(name).and_then(|v| v.to_str().ok()) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return trimmed.chars().take(128).collect();
            }
        }
    }
    String::new()
}

fn opt_i64(val: Option<&Value>) -> Option<i64> {
    let v = val?;
    if v.is_boolean() {
        return None;
    }
    v.as_i64().or_else(|| v.as_f64().map(|f| f.round() as i64))
}

fn extract_usage_fields(obj: &Value) -> (Option<i64>, Option<i64>, Option<i64>, Option<i64>) {
    if let Some(usage) = obj.get("usage").and_then(|v| v.as_object()) {
        let inp = opt_i64(
            usage
                .get("prompt_tokens")
                .or_else(|| usage.get("input_tokens")),
        );
        let out = opt_i64(
            usage
                .get("completion_tokens")
                .or_else(|| usage.get("output_tokens")),
        );
        let cached = opt_i64(
            usage
                .get("prompt_tokens_details")
                .and_then(|d| d.get("cached_tokens"))
                .or_else(|| usage.get("cache_read_input_tokens")),
        );
        let reasoning = opt_i64(
            usage
                .get("completion_tokens_details")
                .and_then(|d| d.get("reasoning_tokens"))
                .or_else(|| {
                    usage
                        .get("output_tokens_details")
                        .and_then(|d| d.get("reasoning_tokens"))
                }),
        );
        return (inp, out, cached, reasoning);
    }
    if obj.get("prompt_eval_count").is_some() || obj.get("eval_count").is_some() {
        return (
            opt_i64(obj.get("prompt_eval_count")),
            opt_i64(obj.get("eval_count")),
            None,
            None,
        );
    }
    (None, None, None, None)
}

struct StreamMetricsTracker {
    t_start: Instant,
    model: String,
    trace_id: String,
    session_key: String,
    finish: String,
    t_first_token: Option<Instant>,
    t_first_answer: Option<Instant>,
    input_tokens: Option<i64>,
    output_tokens: Option<i64>,
    cached_tokens: Option<i64>,
    reasoning_tokens: Option<i64>,
    est_reasoning_chunks: i64,
    est_answer_chunks: i64,
    native_decode_tps: Option<f64>,
    buf: Vec<u8>,
}

impl StreamMetricsTracker {
    fn new(t_start: Instant, fallback_model: String, session_key: String) -> Self {
        Self {
            t_start,
            model: fallback_model,
            trace_id: String::new(),
            session_key,
            finish: "unlogged".to_string(),
            t_first_token: None,
            t_first_answer: None,
            input_tokens: None,
            output_tokens: None,
            cached_tokens: None,
            reasoning_tokens: None,
            est_reasoning_chunks: 0,
            est_answer_chunks: 0,
            native_decode_tps: None,
            buf: Vec::new(),
        }
    }

    fn feed(&mut self, chunk: &[u8], now: Instant) {
        self.buf.extend_from_slice(chunk);
        let mut start = 0usize;
        while let Some(pos) = memchr::memchr(b'\n', &self.buf[start..]) {
            let end = start + pos;
            let line = String::from_utf8_lossy(&self.buf[start..end]);
            let trimmed = line.trim();
            if let Some(rest) = trimmed.strip_prefix("data:") {
                let payload = rest.trim();
                if !payload.is_empty() && payload != "[DONE]" {
                    if let Ok(obj) = serde_json::from_str::<Value>(payload) {
                        if obj.is_object() {
                            self.inspect_event(&obj, now);
                        }
                    }
                }
            }
            start = end + 1;
        }
        if start > 0 {
            self.buf.drain(..start);
        }
    }

    fn inspect_event(&mut self, obj: &Value, now: Instant) {
        if let Some(m) = obj.get("model").and_then(|v| v.as_str()) {
            if !m.is_empty() {
                self.model = m.to_string();
            }
        }
        if self.trace_id.is_empty() {
            if let Some(id) = obj.get("id").and_then(|v| v.as_str()) {
                self.trace_id = id.to_string();
            }
        }

        if let Some(c0) = obj
            .get("choices")
            .and_then(|v| v.as_array())
            .and_then(|a| a.first())
        {
            if let Some(fr) = c0.get("finish_reason").and_then(|v| v.as_str()) {
                if !fr.is_empty() {
                    self.finish = fr.to_string();
                }
            }
            if let Some(delta) = c0.get("delta") {
                let r_txt = delta
                    .get("reasoning_content")
                    .or_else(|| delta.get("reasoning"))
                    .and_then(|v| v.as_str());
                let a_txt = delta.get("content").and_then(|v| v.as_str());
                let has_tools = delta
                    .get("tool_calls")
                    .and_then(|v| v.as_array())
                    .map(|a| !a.is_empty())
                    .unwrap_or(false);
                if r_txt.is_some_and(|s| !s.is_empty()) {
                    if self.t_first_token.is_none() {
                        self.t_first_token = Some(now);
                    }
                    self.est_reasoning_chunks += 1;
                }
                if a_txt.is_some_and(|s| !s.is_empty()) || has_tools {
                    if self.t_first_token.is_none() {
                        self.t_first_token = Some(now);
                    }
                    if self.t_first_answer.is_none() {
                        self.t_first_answer = Some(now);
                    }
                    self.est_answer_chunks += 1;
                }
            }
            if let Some(txt) = c0.get("text").and_then(|v| v.as_str()) {
                if !txt.is_empty() {
                    if self.t_first_token.is_none() {
                        self.t_first_token = Some(now);
                    }
                    if self.t_first_answer.is_none() {
                        self.t_first_answer = Some(now);
                    }
                    self.est_answer_chunks += 1;
                }
            }
        }

        // Anthropic /v1/messages SSE
        if let Some(ev_type) = obj.get("type").and_then(|v| v.as_str()) {
            match ev_type {
                "message_start" => {
                    if let Some(msg) = obj.get("message") {
                        if let Some(m) = msg.get("model").and_then(|v| v.as_str()) {
                            self.model = m.to_string();
                        }
                        if let Some(id) = msg.get("id").and_then(|v| v.as_str()) {
                            self.trace_id = id.to_string();
                        }
                        let (i, o, c, r) = extract_usage_fields(msg);
                        if i.is_some() {
                            self.input_tokens = i;
                        }
                        if c.is_some() {
                            self.cached_tokens = c;
                        }
                        if o.is_some_and(|v| v > 0) {
                            self.output_tokens = o;
                        }
                        if r.is_some() {
                            self.reasoning_tokens = r;
                        }
                    }
                }
                "content_block_delta" => {
                    if let Some(d) = obj.get("delta") {
                        match d.get("type").and_then(|v| v.as_str()) {
                            Some("thinking_delta")
                                if d.get("thinking")
                                    .and_then(|v| v.as_str())
                                    .is_some_and(|s| !s.is_empty()) =>
                            {
                                if self.t_first_token.is_none() {
                                    self.t_first_token = Some(now);
                                }
                                self.est_reasoning_chunks += 1;
                            }
                            Some("text_delta" | "input_json_delta") => {
                                if self.t_first_token.is_none() {
                                    self.t_first_token = Some(now);
                                }
                                if self.t_first_answer.is_none() {
                                    self.t_first_answer = Some(now);
                                }
                                self.est_answer_chunks += 1;
                            }
                            _ => {}
                        }
                    }
                }
                "message_delta" => {
                    if let Some(sr) = obj
                        .get("delta")
                        .and_then(|d| d.get("stop_reason"))
                        .and_then(|v| v.as_str())
                    {
                        self.finish = sr.to_string();
                    }
                }
                _ => {}
            }
        }

        let (i, o, c, r) = extract_usage_fields(obj);
        if i.is_some() {
            self.input_tokens = i;
        }
        if o.is_some() {
            self.output_tokens = o;
        }
        if c.is_some() {
            self.cached_tokens = c;
        }
        if r.is_some() {
            self.reasoning_tokens = r;
        }

        if let Some(tps) = obj
            .get("timings")
            .and_then(|t| t.get("predicted_per_second"))
            .and_then(|v| v.as_f64())
        {
            if tps > 0.0 && tps.is_finite() {
                self.native_decode_tps = Some(tps);
            }
        }
    }

    fn into_record(
        self,
        status: i64,
        client: String,
        engine: String,
        via: String,
        now: Instant,
    ) -> RequestRecord {
        let dur_s = now.saturating_duration_since(self.t_start).as_secs_f64();
        let dur_ms = (dur_s * 1000.0).round() as i64;
        let ttft_ms = self.t_first_token.map(|t| {
            (t.saturating_duration_since(self.t_start).as_secs_f64() * 1000.0).round() as i64
        });
        let ttfa_ms = self.t_first_answer.map(|t| {
            (t.saturating_duration_since(self.t_start).as_secs_f64() * 1000.0).round() as i64
        });

        let out_tok = self
            .output_tokens
            .unwrap_or(self.est_reasoning_chunks + self.est_answer_chunks)
            .max(0);
        let raw_reas = self
            .reasoning_tokens
            .unwrap_or(self.est_reasoning_chunks)
            .max(0);
        let reas_tok = if out_tok > 0 {
            raw_reas.min(out_tok)
        } else {
            raw_reas
        };

        let decode_x10 = if let Some(tps) = self.native_decode_tps {
            Some((tps * 10.0).round() as i64)
        } else if out_tok > 0 {
            let gen_s = self
                .t_first_token
                .map(|t| now.saturating_duration_since(t).as_secs_f64())
                .unwrap_or(dur_s);
            if gen_s > 0.005 {
                Some(((out_tok as f64 / gen_s) * 10.0).round() as i64)
            } else {
                None
            }
        } else {
            None
        };

        let now_wall = Utc::now().timestamp();
        let trace_id = if self.trace_id.is_empty() {
            format!("ghnt-{}", &Uuid::new_v4().simple().to_string()[..12])
        } else {
            self.trace_id
        };

        RequestRecord {
            ts: now_wall,
            source: "proxy".to_string(),
            model: if self.model.is_empty() {
                "unknown".to_string()
            } else {
                self.model
            },
            client,
            engine,
            via,
            status,
            input_tokens: self.input_tokens.unwrap_or(0).max(0),
            output_tokens: out_tok,
            cached_tokens: self.cached_tokens.unwrap_or(0).max(0),
            reasoning_tokens: reas_tok,
            duration_ms: Some(dur_ms),
            ttft_ms,
            ttfa_ms,
            decode_x10,
            finish: self.finish,
            trace_id,
            session_key: self.session_key,
            raw_ts: format!("{now_wall}.{}", &Uuid::new_v4().simple().to_string()[..6]),
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn record_from_json_body(
    body: &[u8],
    status: i64,
    fallback_model: String,
    client: String,
    engine: String,
    via: String,
    session_key: String,
    dur_s: f64,
) -> RequestRecord {
    let mut model = if fallback_model.is_empty() {
        "unknown".to_string()
    } else {
        fallback_model
    };
    let mut trace_id = String::new();
    let mut finish = "unlogged".to_string();
    let mut inp = 0i64;
    let mut out = 0i64;
    let mut cached = 0i64;
    let mut reasoning = 0i64;
    let mut native_tps: Option<f64> = None;

    if let Ok(obj) = serde_json::from_slice::<Value>(body) {
        if let Some(m) = obj.get("model").and_then(|v| v.as_str()) {
            if !m.is_empty() {
                model = m.to_string();
            }
        }
        if let Some(id) = obj.get("id").and_then(|v| v.as_str()) {
            trace_id = id.to_string();
        }
        let (ui, uo, uc, ur) = extract_usage_fields(&obj);
        inp = ui.unwrap_or(0).max(0);
        out = uo.unwrap_or(0).max(0);
        cached = uc.unwrap_or(0).max(0);
        reasoning = ur.unwrap_or(0).max(0);

        if let Some(fr) = obj
            .get("choices")
            .and_then(|v| v.as_array())
            .and_then(|a| a.first())
            .and_then(|c| c.get("finish_reason"))
            .and_then(|v| v.as_str())
            .or_else(|| obj.get("stop_reason").and_then(|v| v.as_str()))
            .or_else(|| obj.get("done_reason").and_then(|v| v.as_str()))
        {
            if !fr.is_empty() {
                finish = fr.to_string();
            }
        }
        if let Some(tps) = obj
            .get("timings")
            .and_then(|t| t.get("predicted_per_second"))
            .and_then(|v| v.as_f64())
        {
            if tps > 0.0 {
                native_tps = Some(tps);
            }
        } else if let Some(ed) = obj.get("eval_duration").and_then(|v| v.as_f64()) {
            if ed > 0.0 && out > 0 {
                native_tps = Some(out as f64 / (ed / 1e9));
            }
        }
    }

    let dur_ms = (dur_s.max(0.0) * 1000.0).round() as i64;
    let decode_x10 = if let Some(tps) = native_tps {
        Some((tps * 10.0).round() as i64)
    } else if out > 0 && dur_s > 0.005 {
        Some(((out as f64 / dur_s) * 10.0).round() as i64)
    } else {
        None
    };

    let now_wall = Utc::now().timestamp();
    if trace_id.is_empty() {
        trace_id = format!("ghnt-{}", &Uuid::new_v4().simple().to_string()[..12]);
    }
    RequestRecord {
        ts: now_wall,
        source: "proxy".to_string(),
        model,
        client,
        engine,
        via,
        status,
        input_tokens: inp,
        output_tokens: out,
        cached_tokens: cached,
        reasoning_tokens: reasoning,
        duration_ms: Some(dur_ms),
        ttft_ms: None,
        ttfa_ms: None,
        decode_x10,
        finish,
        trace_id,
        session_key,
        raw_ts: format!("{now_wall}.{}", &Uuid::new_v4().simple().to_string()[..6]),
    }
}

fn compile_route(
    route: &ProxyRouteConfig,
    multi_route: bool,
    fallback_name: &str,
) -> Result<CompiledRoute, String> {
    let trimmed = route.upstream.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Err(format!(
            "proxy route {:?} is missing an upstream URL",
            route.name
        ));
    }
    let parsed: Uri = trimmed
        .parse()
        .map_err(|e| format!("invalid upstream URL {trimmed:?}: {e}"))?;
    if !matches!(parsed.scheme_str(), Some("http" | "https")) {
        return Err(format!(
            "unsupported proxy upstream scheme in {trimmed:?} (expected http:// or https://)"
        ));
    }
    let host = parsed
        .host()
        .ok_or_else(|| format!("proxy upstream URL {trimmed:?} is missing a host"))?;
    let host_hdr = match parsed.port_u16() {
        Some(p) => format!("{host}:{p}"),
        None => host.to_string(),
    };
    let name = if route.name.trim().is_empty() {
        fallback_name.to_string()
    } else {
        route.name.trim().to_string()
    };
    let engine_label = if route.engine.trim().is_empty() {
        if !route.name.trim().is_empty() {
            route.name.trim().to_string()
        } else {
            "upstream".to_string()
        }
    } else {
        route.engine.trim().to_string()
    };
    let hdr_str = if route.api_key_header.trim().is_empty() {
        "authorization".to_string()
    } else {
        route.api_key_header.trim().to_ascii_lowercase()
    };
    let api_key_header = HeaderName::from_bytes(hdr_str.as_bytes()).map_err(|e| {
        format!(
            "invalid api_key_header {:?} on route {:?}: {e}",
            route.api_key_header, name
        )
    })?;
    let api_key_is_auth_bearer = hdr_str == "authorization";
    let via_label = if multi_route {
        format!("proxy:{name}")
    } else {
        "proxy".to_string()
    };

    Ok(CompiledRoute {
        name,
        upstream_base: trimmed.to_string(),
        upstream_host_header: host_hdr,
        engine_label,
        via_label,
        models: route.models.clone(),
        paths: route.paths.clone(),
        strip_prefix: route.strip_prefix.clone(),
        api_key_env: route.api_key_env.clone(),
        api_key_header,
        api_key_is_auth_bearer,
        default: route.default,
    })
}

pub fn build_proxy_router(cfg: &ProxyConfig, on_record: OnRecordFn) -> Result<Router, String> {
    build_proxy_router_with_auth(cfg, ResolvedAuth::default(), on_record)
}

pub fn build_proxy_router_with_auth(
    cfg: &ProxyConfig,
    auth: ResolvedAuth,
    on_record: OnRecordFn,
) -> Result<Router, String> {
    let mut compiled: Vec<CompiledRoute> = Vec::new();
    let multi = !cfg.routes.is_empty();

    if cfg.routes.is_empty() {
        if cfg.upstream.trim().is_empty() {
            return Err("proxy upstream URL or [[proxy.routes]] is required".to_string());
        }
        let single = ProxyRouteConfig {
            name: if cfg.engine_label.is_empty() {
                "default".to_string()
            } else {
                cfg.engine_label.clone()
            },
            upstream: cfg.upstream.clone(),
            engine: cfg.engine_label.clone(),
            api_key_env: cfg.upstream_api_key_env.clone(),
            default: true,
            ..Default::default()
        };
        compiled.push(compile_route(&single, false, "default")?);
    } else {
        let mut seen_names = HashSet::new();
        for (idx, rt) in cfg.routes.iter().enumerate() {
            let fb_name = format!("route-{}", idx + 1);
            let c = compile_route(rt, multi, &fb_name)?;
            let key = c.name.to_ascii_lowercase();
            if !seen_names.insert(key) {
                return Err(format!("duplicate proxy route name {:?}", c.name));
            }
            compiled.push(c);
        }
        // If top-level `upstream` is also specified and no route marked `default = true`, add it as fallback.
        if !cfg.upstream.trim().is_empty() && !compiled.iter().any(|r| r.default) {
            let fb_name = if seen_names.contains("default") {
                "fallback"
            } else {
                "default"
            };
            let fb = ProxyRouteConfig {
                name: fb_name.to_string(),
                upstream: cfg.upstream.clone(),
                engine: cfg.engine_label.clone(),
                api_key_env: cfg.upstream_api_key_env.clone(),
                default: true,
                ..Default::default()
            };
            compiled.push(compile_route(&fb, true, fb_name)?);
        }
    }

    let default_route_idx = compiled.iter().position(|r| r.default).unwrap_or(0);

    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    let https = HttpsConnectorBuilder::new()
        .with_provider_and_webpki_roots(provider)
        .map_err(|e| format!("tls init failed: {e}"))?
        .https_or_http()
        .enable_http1()
        .enable_http2()
        .build();
    let client: PooledClient = Client::builder(TokioExecutor::new())
        .pool_idle_timeout(Duration::from_secs(90))
        .build(https);

    let state = ProxyState {
        client,
        routes: Arc::new(compiled),
        default_route_idx,
        default_client: cfg.default_client.clone(),
        auth,
        loopback_only: is_loopback_host(&cfg.host),
        timeout: Duration::from_secs_f64(cfg.timeout_s.max(1.0)),
        on_record,
    };

    Ok(Router::new().fallback(proxy_handler).with_state(state))
}

fn find_route_by_name<'a>(routes: &'a [CompiledRoute], name: &str) -> Option<&'a CompiledRoute> {
    routes.iter().find(|r| r.name.eq_ignore_ascii_case(name))
}

/// Parse optional `/r/<route-name>/...` explicit route prefix from path_and_query.
fn split_explicit_route_prefix(path_and_query: &str) -> Option<(String, String)> {
    let rest = path_and_query.strip_prefix("/r/")?;
    let (route_part, tail) = match rest.find(['/', '?']) {
        Some(pos) => (&rest[..pos], &rest[pos..]),
        None => (rest, "/"),
    };
    if route_part.is_empty() {
        return None;
    }
    let rewritten = if tail.starts_with('/') {
        tail.to_string()
    } else {
        format!("/{tail}")
    };
    Some((route_part.to_string(), rewritten))
}

fn select_route<'a>(
    state: &'a ProxyState,
    explicit_name: Option<&str>,
    model: Option<&str>,
    req_path: &str,
) -> Result<&'a CompiledRoute, String> {
    if let Some(name) = explicit_name {
        return find_route_by_name(&state.routes, name).ok_or_else(|| {
            let names: Vec<&str> = state.routes.iter().map(|r| r.name.as_str()).collect();
            format!(
                "unknown proxy route {name:?} (available routes: {})",
                names.join(", ")
            )
        });
    }
    if let Some(m) = model
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "unknown")
    {
        for r in state.routes.iter() {
            if r.models.iter().any(|pat| glob_match(pat, m)) {
                return Ok(r);
            }
        }
    }
    for r in state.routes.iter() {
        if r.paths.iter().any(|p| req_path.starts_with(p.as_str())) {
            return Ok(r);
        }
    }
    Ok(&state.routes[state.default_route_idx])
}

async fn aggregate_models(state: &ProxyState) -> Response<Body> {
    let mut handles = Vec::with_capacity(state.routes.len());
    for route in state.routes.iter().cloned() {
        let client = state.client.clone();
        handles.push(tokio::spawn(async move {
            let suffix = if route.upstream_base.ends_with("/v1") {
                "/models"
            } else {
                "/v1/models"
            };
            let uri: Uri = format!("{}{}", route.upstream_base, suffix).parse().ok()?;
            let mut rb = Request::builder()
                .method(Method::GET)
                .uri(uri)
                .header(hyper::header::HOST, &route.upstream_host_header);
            if !route.api_key_env.is_empty() {
                if let Ok(key) = std::env::var(&route.api_key_env) {
                    let k = key.trim();
                    if !k.is_empty() {
                        let val = if route.api_key_is_auth_bearer {
                            format!("Bearer {k}")
                        } else {
                            k.to_string()
                        };
                        if let Ok(hv) = HeaderValue::from_str(&val) {
                            rb = rb.header(route.api_key_header.clone(), hv);
                        }
                    }
                }
            }
            let req = rb.body(Body::empty()).ok()?;
            let resp = tokio::time::timeout(Duration::from_millis(2500), client.request(req))
                .await
                .ok()?
                .ok()?;
            if !resp.status().is_success() {
                return None;
            }
            let bytes = resp.into_body().collect().await.ok()?.to_bytes();
            let parsed: Value = serde_json::from_slice(&bytes).ok()?;
            let arr = parsed.get("data").and_then(|v| v.as_array())?;
            let mut items = Vec::new();
            for item in arr {
                if let Some(mut obj) = item.as_object().cloned() {
                    obj.entry("owned_by".to_string())
                        .or_insert_with(|| Value::String(route.engine_label.clone()));
                    obj.insert("ghnt_route".to_string(), Value::String(route.name.clone()));
                    items.push(Value::Object(obj));
                }
            }
            Some(items)
        }));
    }

    let mut merged = Vec::new();
    let mut seen_ids = HashSet::new();
    for h in handles {
        if let Ok(Some(items)) = h.await {
            for item in items {
                let id = item
                    .get("id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                if id.is_empty() || seen_ids.insert(id) {
                    merged.push(item);
                }
            }
        }
    }

    let body = serde_json::json!({
        "object": "list",
        "data": merged,
    })
    .to_string();
    Response::builder()
        .status(StatusCode::OK)
        .header(hyper::header::CONTENT_TYPE, "application/json")
        .header(hyper::header::CACHE_CONTROL, "no-store")
        .body(Body::from(body))
        .unwrap()
}

async fn proxy_handler(State(state): State<ProxyState>, req: Request<Body>) -> Response<Body> {
    if state.loopback_only && !is_allowed_loopback_request(req.headers()) {
        return Response::builder()
            .status(StatusCode::FORBIDDEN)
            .header(hyper::header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                r#"{"error":{"message":"rejected non-loopback Host or cross-site browser request"}}"#,
            ))
            .unwrap();
    }

    if state.auth.proxy_auth_enabled() && !state.auth.verify_headers(req.headers(), true) {
        return state.auth.unauthorized_response();
    }

    let t_start = Instant::now();
    let method = req.method().clone();
    let raw_path_and_query = req
        .uri()
        .path_and_query()
        .map(|pq| pq.as_str())
        .unwrap_or("/")
        .to_string();
    if has_path_traversal(&raw_path_and_query) {
        return Response::builder()
            .status(StatusCode::BAD_REQUEST)
            .header(hyper::header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                r#"{"error":{"message":"path traversal segment rejected"}}"#,
            ))
            .unwrap();
    }

    let header_route = req
        .headers()
        .get("x-ghnt-upstream")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let (explicit_route_name, path_and_query) =
        if let Some((rname, rewritten)) = split_explicit_route_prefix(&raw_path_and_query) {
            (Some(rname), rewritten)
        } else {
            (header_route, raw_path_and_query)
        };

    let req_path = path_and_query.split('?').next().unwrap_or("/").to_string();

    // Multi-upstream aggregated GET /v1/models when no explicit route was chosen
    if state.routes.len() > 1
        && explicit_route_name.is_none()
        && method == Method::GET
        && (req_path == "/v1/models" || req_path == "/models")
    {
        return aggregate_models(&state).await;
    }

    let is_gen = method == Method::POST && is_generation_path(&req_path);
    let client_name = normalize_client_header(req.headers(), &state.default_client);
    let mut session_key = extract_session_header(req.headers());
    let mut fallback_model = "unknown".to_string();

    let orig_headers = req.headers().clone();
    let strip_ghnt_auth = state.auth.authorization_matches_ghnt(&orig_headers);
    let content_len_hint = orig_headers
        .get(hyper::header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<usize>().ok());

    // Bounded body peek for generation requests <= 64 KiB; for larger/chunked multi-route
    // payloads, peek only the first chunk (<= 16 KiB) to extract "model" while streaming the rest.
    let mut buffered_json: Option<(Value, Bytes)> = None;
    let mut stream_body_opt: Option<Body> = None;

    if is_gen && content_len_hint.is_some_and(|n| n <= MAX_PEEK_BODY_BYTES) {
        match req.into_body().collect().await {
            Ok(collected) => {
                let bytes = collected.to_bytes();
                if let Ok(parsed) = serde_json::from_slice::<Value>(&bytes) {
                    if let Some(m) = parsed.get("model").and_then(|v| v.as_str()) {
                        fallback_model = m.to_string();
                    }
                    if session_key.is_empty() {
                        if let Some(pk) = parsed.get("prompt_cache_key").and_then(|v| v.as_str()) {
                            session_key = pk.chars().take(128).collect();
                        }
                    }
                    buffered_json = Some((parsed, bytes));
                } else {
                    stream_body_opt = Some(Body::from(bytes));
                }
            }
            Err(_) => stream_body_opt = Some(Body::empty()),
        }
    } else if is_gen && state.routes.len() > 1 && explicit_route_name.is_none() {
        // Streaming prefix peek without buffering large multimodal bodies
        let mut data_stream = req.into_body().into_data_stream();
        let mut prefix_chunks: Vec<Bytes> = Vec::new();
        let mut prefix_bytes: Vec<u8> = Vec::new();
        while prefix_bytes.len() < STREAM_PREFIX_PEEK_BYTES {
            match data_stream.next().await {
                Some(Ok(chunk)) => {
                    let take = (STREAM_PREFIX_PEEK_BYTES - prefix_bytes.len()).min(chunk.len());
                    prefix_bytes.extend_from_slice(&chunk[..take]);
                    prefix_chunks.push(chunk);
                    if let Some(m) = extract_model_from_json_prefix(&prefix_bytes) {
                        fallback_model = m;
                        break;
                    }
                }
                Some(Err(_)) | None => break,
            }
        }
        let (tx, rx) = mpsc::channel::<Result<Frame<Bytes>, std::io::Error>>(16);
        tokio::spawn(async move {
            for c in prefix_chunks {
                if tx.send(Ok(Frame::data(c))).await.is_err() {
                    return;
                }
            }
            while let Some(item) = data_stream.next().await {
                match item {
                    Ok(c) => {
                        if tx.send(Ok(Frame::data(c))).await.is_err() {
                            return;
                        }
                    }
                    Err(e) => {
                        let _ = tx.send(Err(std::io::Error::other(e.to_string()))).await;
                        return;
                    }
                }
            }
        });
        stream_body_opt = Some(Body::new(StreamBody::new(ReceiverStream::new(rx))));
    } else {
        stream_body_opt = Some(req.into_body());
    }

    let route = match select_route(
        &state,
        explicit_route_name.as_deref(),
        Some(fallback_model.as_str()),
        &req_path,
    ) {
        Ok(r) => r,
        Err(msg) => {
            let status = if explicit_route_name.is_some() {
                StatusCode::NOT_FOUND
            } else {
                StatusCode::BAD_REQUEST
            };
            return Response::builder()
                .status(status)
                .header(hyper::header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({ "error": { "message": msg } }).to_string(),
                ))
                .unwrap();
        }
    };

    // Apply optional model strip_prefix on buffered JSON bodies (e.g. "openrouter/anthropic/..." -> "anthropic/...")
    let mut rewritten_content_len: Option<usize> = None;
    let fwd_body: Body = if let Some((mut parsed, orig_bytes)) = buffered_json {
        if !route.strip_prefix.is_empty() {
            let stripped_opt = parsed
                .get("model")
                .and_then(|v| v.as_str())
                .and_then(|m| m.strip_prefix(&route.strip_prefix))
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            if let Some(stripped) = stripped_opt {
                fallback_model = stripped.clone();
                if let Some(obj) = parsed.as_object_mut() {
                    obj.insert("model".to_string(), Value::String(stripped));
                }
                if let Ok(new_bytes) = serde_json::to_vec(&parsed) {
                    rewritten_content_len = Some(new_bytes.len());
                    Body::from(new_bytes)
                } else {
                    Body::from(orig_bytes)
                }
            } else {
                Body::from(orig_bytes)
            }
        } else {
            Body::from(orig_bytes)
        }
    } else {
        stream_body_opt.unwrap_or_else(Body::empty)
    };

    let target_uri: Uri = match format!("{}{}", route.upstream_base, path_and_query).parse() {
        Ok(u) => u,
        Err(e) => {
            return Response::builder()
                .status(StatusCode::BAD_REQUEST)
                .body(Body::from(format!(
                    "{{\"error\":\"bad upstream uri: {e}\"}}"
                )))
                .unwrap();
        }
    };

    let mut up_builder = Request::builder().method(method).uri(target_uri);
    if let Some(hdrs) = up_builder.headers_mut() {
        let mut has_route_auth = false;
        let route_auth_hdr_lower = route.api_key_header.as_str().to_ascii_lowercase();
        for (k, v) in &orig_headers {
            let lk = k.as_str().to_ascii_lowercase();
            if HOP_BY_HOP.contains(&lk.as_str()) {
                continue;
            }
            // Strip GHNT's own LAN auth header so it never leaks upstream.
            if strip_ghnt_auth && lk == "authorization" {
                continue;
            }
            if rewritten_content_len.is_some() && lk == "content-length" {
                continue;
            }
            // Prevent gzip-encoded upstream JSON/SSE on generation routes so metrics parse cleanly.
            if is_gen && lk == "accept-encoding" {
                continue;
            }
            if lk == route_auth_hdr_lower {
                has_route_auth = true;
            }
            hdrs.append(k.clone(), v.clone());
        }
        if let Some(new_len) = rewritten_content_len {
            if let Ok(hv) = HeaderValue::from_str(&new_len.to_string()) {
                hdrs.insert(hyper::header::CONTENT_LENGTH, hv);
            }
        }
        if let Ok(hv) = HeaderValue::from_str(&route.upstream_host_header) {
            hdrs.insert(hyper::header::HOST, hv);
        }
        if !has_route_auth && !route.api_key_env.is_empty() {
            if let Ok(key) = std::env::var(&route.api_key_env) {
                let trimmed = key.trim();
                if !trimmed.is_empty() {
                    let val = if route.api_key_is_auth_bearer {
                        format!("Bearer {trimmed}")
                    } else {
                        trimmed.to_string()
                    };
                    if let Ok(av) = HeaderValue::from_str(&val) {
                        hdrs.insert(route.api_key_header.clone(), av);
                    }
                }
            }
        }
    }

    let up_req = match up_builder.body(fwd_body) {
        Ok(r) => r,
        Err(e) => {
            return Response::builder()
                .status(StatusCode::INTERNAL_SERVER_ERROR)
                .body(Body::from(format!("{{\"error\":\"{e}\"}}")))
                .unwrap();
        }
    };

    let up_resp = match tokio::time::timeout(state.timeout, state.client.request(up_req)).await {
        Ok(Ok(resp)) => resp,
        Ok(Err(e)) => {
            let clean = crate::bench::export::sanitize_inline_text(&e.to_string());
            let msg = if clean.is_empty() {
                "ghnt proxy upstream error".to_string()
            } else {
                format!("ghnt proxy upstream error: {clean}")
            };
            return upstream_error_response(
                &state,
                route,
                is_gen,
                fallback_model,
                client_name,
                session_key,
                t_start,
                msg,
            );
        }
        Err(_) => {
            return upstream_error_response(
                &state,
                route,
                is_gen,
                fallback_model,
                client_name,
                session_key,
                t_start,
                "ghnt proxy upstream timeout".to_string(),
            );
        }
    };

    let status = up_resp.status();
    let ctype = up_resp
        .headers()
        .get(hyper::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    let is_sse = ctype.contains("text/event-stream");

    let mut resp_builder = Response::builder().status(status);
    if let Some(hdrs) = resp_builder.headers_mut() {
        for (k, v) in up_resp.headers() {
            let lk = k.as_str().to_ascii_lowercase();
            if HOP_BY_HOP.contains(&lk.as_str()) {
                continue;
            }
            if is_sse && lk == "content-length" {
                continue;
            }
            hdrs.append(k.clone(), v.clone());
        }
        if let Ok(rv) = HeaderValue::from_str(&route.name) {
            hdrs.insert(HeaderName::from_static("x-ghnt-route"), rv);
        }
        if is_sse {
            hdrs.insert(
                HeaderName::from_static("cache-control"),
                HeaderValue::from_static("no-cache"),
            );
        }
    }

    if is_sse && is_gen {
        // Forward-first zero-copy tee: client receives every chunk immediately while
        // a background parser processes ref-counted Bytes clones.
        let (tx_client, rx_client) = mpsc::channel::<Result<Frame<Bytes>, std::io::Error>>(64);
        let (tx_parse, mut rx_parse) = mpsc::channel::<(Bytes, Instant)>(128);

        let on_record = state.on_record.clone();
        let engine_label = route.engine_label.clone();
        let via_label = route.via_label.clone();
        let status_code = status.as_u16() as i64;

        let parse_task = tokio::spawn(async move {
            let mut tracker = StreamMetricsTracker::new(t_start, fallback_model, session_key);
            while let Some((chunk, ts)) = rx_parse.recv().await {
                tracker.feed(&chunk, ts);
            }
            tracker
        });

        tokio::spawn(async move {
            let mut stream = up_resp.into_body().into_data_stream();
            let mut disconnected = false;
            while let Some(item) = stream.next().await {
                match item {
                    Ok(bytes) => {
                        let now = Instant::now();
                        let clone_for_parse = bytes.clone();
                        // Forward to downstream client FIRST!
                        if tx_client.send(Ok(Frame::data(bytes))).await.is_err() {
                            disconnected = true;
                            break;
                        }
                        let _ = tx_parse.try_send((clone_for_parse, now));
                    }
                    Err(e) => {
                        let _ = tx_client
                            .send(Err(std::io::Error::other(e.to_string())))
                            .await;
                        break;
                    }
                }
            }
            drop(tx_parse);
            drop(tx_client);
            if let Ok(mut tracker) = parse_task.await {
                if disconnected && tracker.finish == "unlogged" {
                    tracker.finish = "client_disconnect".to_string();
                }
                let rec = tracker.into_record(
                    status_code,
                    client_name,
                    engine_label,
                    via_label,
                    Instant::now(),
                );
                on_record(rec);
            }
        });

        let stream_body = StreamBody::new(ReceiverStream::new(rx_client));
        return resp_builder.body(Body::new(stream_body)).unwrap();
    }

    if is_gen {
        // Non-streaming JSON generation response
        let body_bytes = match up_resp.into_body().collect().await {
            Ok(c) => c.to_bytes(),
            Err(_) => Bytes::new(),
        };
        let rec = record_from_json_body(
            &body_bytes,
            status.as_u16() as i64,
            fallback_model,
            client_name,
            route.engine_label.clone(),
            route.via_label.clone(),
            session_key,
            t_start.elapsed().as_secs_f64(),
        );
        (state.on_record)(rec);
        return resp_builder.body(Body::from(body_bytes)).unwrap();
    }

    // Non-generation transparent streaming passthrough (e.g. GET /v1/models)
    resp_builder.body(Body::new(up_resp.into_body())).unwrap()
}

#[allow(clippy::too_many_arguments)]
fn upstream_error_response(
    state: &ProxyState,
    route: &CompiledRoute,
    is_gen: bool,
    fallback_model: String,
    client_name: String,
    session_key: String,
    t_start: Instant,
    msg: String,
) -> Response<Body> {
    if is_gen {
        let now_wall = Utc::now().timestamp();
        (state.on_record)(RequestRecord {
            ts: now_wall,
            source: "proxy".to_string(),
            model: fallback_model,
            client: client_name,
            engine: route.engine_label.clone(),
            via: route.via_label.clone(),
            status: 502,
            input_tokens: 0,
            output_tokens: 0,
            cached_tokens: 0,
            reasoning_tokens: 0,
            duration_ms: Some((t_start.elapsed().as_secs_f64() * 1000.0).round() as i64),
            ttft_ms: None,
            ttfa_ms: None,
            decode_x10: None,
            finish: "upstream_error".to_string(),
            trace_id: format!("ghnt-{}", &Uuid::new_v4().simple().to_string()[..12]),
            session_key,
            raw_ts: format!("{now_wall}.{}", &Uuid::new_v4().simple().to_string()[..6]),
        });
    }
    let body = serde_json::json!({ "error": { "message": msg } }).to_string();
    Response::builder()
        .status(StatusCode::BAD_GATEWAY)
        .header(hyper::header::CONTENT_TYPE, "application/json")
        .body(Body::from(body))
        .unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::routing::{get, post};
    use std::sync::Mutex;
    use tokio::net::TcpListener;

    #[test]
    fn glob_and_prefix_extractors_work() {
        assert!(glob_match("claude-*", "claude-sonnet-4-5"));
        assert!(glob_match("openrouter/*", "OpenRouter/google/gemini-2.5"));
        assert!(!glob_match("claude-*", "qwen3-32b"));
        assert!(glob_match("*", "anything"));
        assert_eq!(
            extract_model_from_json_prefix(
                br#"{"temperature":0.1,"model":"claude-opus-4","messages":[]}"#
            ),
            Some("claude-opus-4".to_string())
        );
    }

    #[tokio::test]
    async fn proxy_streams_sse_measures_ttft_lt_ttfa_and_never_stores_bodies() {
        let up_app = Router::new()
            .route(
                "/v1/models",
                get(|| async { axum::Json(serde_json::json!({"data": [{"id": "qwen3-32b"}]})) }),
            )
            .route(
                "/v1/chat/completions",
                post(|req: Request<Body>| async move {
                    let body = req.into_body().collect().await.unwrap().to_bytes();
                    let parsed: Value = serde_json::from_slice(&body).unwrap();
                    if parsed.get("stream").and_then(|v| v.as_bool()).unwrap_or(false) {
                        let (tx, rx) = mpsc::channel::<Result<Frame<Bytes>, std::io::Error>>(16);
                        tokio::spawn(async move {
                            tokio::time::sleep(Duration::from_millis(25)).await;
                            let e1 = r#"data: {"id":"cmpl-1","model":"qwen3-32b","choices":[{"index":0,"delta":{"reasoning_content":"think"}}]}"#.to_string() + "\n\n";
                            let _ = tx.send(Ok(Frame::data(Bytes::from(e1)))).await;
                            tokio::time::sleep(Duration::from_millis(45)).await;
                            let e2 = r#"data: {"id":"cmpl-1","model":"qwen3-32b","choices":[{"index":0,"delta":{"content":"SECRET_ANS"}}]}"#.to_string() + "\n\n";
                            let _ = tx.send(Ok(Frame::data(Bytes::from(e2)))).await;
                            let e3 = r#"data: {"id":"cmpl-1","model":"qwen3-32b","choices":[{"index":0,"delta":{},"finish_reason":"stop"}],"usage":{"prompt_tokens":1000,"completion_tokens":40,"prompt_tokens_details":{"cached_tokens":750},"completion_tokens_details":{"reasoning_tokens":25}}}"#.to_string() + "\n\n";
                            let _ = tx.send(Ok(Frame::data(Bytes::from(e3)))).await;
                            let _ = tx.send(Ok(Frame::data(Bytes::from_static(b"data: [DONE]\n\n")))).await;
                        });
                        Response::builder()
                            .status(200)
                            .header("content-type", "text/event-stream")
                            .body(Body::new(StreamBody::new(ReceiverStream::new(rx))))
                            .unwrap()
                    } else {
                        Response::builder()
                            .status(200)
                            .header("content-type", "application/json")
                            .body(Body::from(
                                serde_json::json!({
                                    "id": "cmpl-2",
                                    "model": "qwen3-32b",
                                    "choices": [{"index": 0, "message": {"role": "assistant", "content": "SECRET_JSON"}, "finish_reason": "stop"}],
                                    "usage": {"prompt_tokens": 200, "completion_tokens": 20}
                                })
                                .to_string(),
                            ))
                            .unwrap()
                    }
                }),
            );

        let up_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let up_addr = up_listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(up_listener, up_app).await.unwrap() });

        let captured: Arc<Mutex<Vec<RequestRecord>>> = Arc::new(Mutex::new(Vec::new()));
        let cap_cb = captured.clone();
        let pcfg = ProxyConfig {
            enabled: true,
            host: "127.0.0.1".into(),
            port: 0,
            upstream: format!("http://{up_addr}"),
            engine_label: "mock-vllm".into(),
            ..Default::default()
        };
        let proxy_app = build_proxy_router(
            &pcfg,
            Arc::new(move |rec| {
                cap_cb.lock().unwrap().push(rec);
            }),
        )
        .unwrap();
        let px_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let px_addr = px_listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(px_listener, proxy_app).await.unwrap() });

        let cli = reqwest::Client::builder().no_proxy().build().unwrap();
        let resp = cli
            .post(format!("http://{px_addr}/v1/chat/completions"))
            .header("X-GHNT-Client", "vibe")
            .header("X-Session-Id", "sess-42")
            .json(&serde_json::json!({
                "model": "qwen3-32b",
                "stream": true,
                "messages": [{"role": "user", "content": "SECRET_PROMPT"}]
            }))
            .send()
            .await
            .unwrap();
        let sse_txt = resp.text().await.unwrap();
        assert!(sse_txt.contains("SECRET_ANS"));

        tokio::time::sleep(Duration::from_millis(60)).await;
        let recs = captured.lock().unwrap();
        assert_eq!(recs.len(), 1);
        let r = &recs[0];
        assert_eq!(r.client, "vibe");
        assert_eq!(r.session_key, "sess-42");
        assert_eq!(r.input_tokens, 1000);
        assert_eq!(r.cached_tokens, 750);
        assert_eq!(r.reasoning_tokens, 25);
        assert!(r.ttfa_ms.unwrap() > r.ttft_ms.unwrap());
        let dbg = format!("{r:?}");
        assert!(!dbg.contains("SECRET_PROMPT"));
        assert!(!dbg.contains("SECRET_ANS"));
    }

    #[tokio::test]
    async fn hybrid_proxy_routes_local_and_cloud_strips_prefix_aggregates_models_and_guards_auth() {
        // Local mock upstream
        let local_app = Router::new()
            .route(
                "/v1/models",
                get(|| async {
                    axum::Json(serde_json::json!({"data": [{"id": "mistral-5-nano-mxfp4"}]}))
                }),
            )
            .route(
                "/v1/chat/completions",
                post(|req: Request<Body>| async move {
                    let had_auth = req.headers().contains_key(hyper::header::AUTHORIZATION);
                    let body = req.into_body().collect().await.unwrap().to_bytes();
                    let parsed: Value = serde_json::from_slice(&body).unwrap();
                    let model = parsed["model"].as_str().unwrap_or("unknown").to_string();
                    axum::Json(serde_json::json!({
                        "id": "loc-1",
                        "model": model,
                        "upstream_saw_auth": had_auth,
                        "choices": [{"index": 0, "message": {"role": "assistant", "content": "ok"}, "finish_reason": "stop"}],
                        "usage": {"prompt_tokens": 120, "completion_tokens": 10}
                    }))
                }),
            );
        let loc_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let loc_addr = loc_listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(loc_listener, local_app).await.unwrap() });

        // Cloud mock upstream (checks stripped prefix)
        let cloud_app = Router::new()
            .route(
                "/v1/models",
                get(|| async {
                    axum::Json(serde_json::json!({"data": [{"id": "claude-sonnet-4-5"}]}))
                }),
            )
            .route(
                "/v1/chat/completions",
                post(|req: Request<Body>| async move {
                    let body = req.into_body().collect().await.unwrap().to_bytes();
                    let parsed: Value = serde_json::from_slice(&body).unwrap();
                    let model = parsed["model"].as_str().unwrap_or("unknown").to_string();
                    axum::Json(serde_json::json!({
                        "id": "cld-1",
                        "model": model,
                        "choices": [{"index": 0, "message": {"role": "assistant", "content": "cloud-ok"}, "finish_reason": "stop"}],
                        "usage": {"prompt_tokens": 500, "completion_tokens": 40}
                    }))
                }),
            );
        let cld_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let cld_addr = cld_listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(cld_listener, cloud_app).await.unwrap() });

        let captured: Arc<Mutex<Vec<RequestRecord>>> = Arc::new(Mutex::new(Vec::new()));
        let cap_cb = captured.clone();
        let pcfg = ProxyConfig {
            enabled: true,
            host: "127.0.0.1".into(),
            port: 0,
            routes: vec![
                ProxyRouteConfig {
                    name: "local".into(),
                    upstream: format!("http://{loc_addr}"),
                    engine: "basalt".into(),
                    models: vec!["mistral-*".into(), "local/*".into()],
                    strip_prefix: "local/".into(),
                    default: true,
                    ..Default::default()
                },
                ProxyRouteConfig {
                    name: "cloud".into(),
                    upstream: format!("http://{cld_addr}"),
                    engine: "openrouter".into(),
                    models: vec!["cloud/*".into(), "claude-*".into()],
                    strip_prefix: "cloud/".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };

        let auth = ResolvedAuth::from_raw_for_test(Some("lan-proxy-secret"), None, true, false);
        let proxy_app = build_proxy_router_with_auth(
            &pcfg,
            auth,
            Arc::new(move |rec| cap_cb.lock().unwrap().push(rec)),
        )
        .unwrap();
        let px_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let px_addr = px_listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(px_listener, proxy_app).await.unwrap() });

        let cli = reqwest::Client::builder().no_proxy().build().unwrap();

        // 1. Unauthenticated request blocked with 401
        let unauth = cli
            .get(format!("http://{px_addr}/v1/models"))
            .send()
            .await
            .unwrap();
        assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

        // 2. Aggregated /v1/models merges both upstreams
        let models_resp = cli
            .get(format!("http://{px_addr}/v1/models"))
            .header("Authorization", "Bearer lan-proxy-secret")
            .send()
            .await
            .unwrap();
        assert_eq!(models_resp.status(), StatusCode::OK);
        let models_json: Value = models_resp.json().await.unwrap();
        let ids: Vec<&str> = models_json["data"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|m| m["id"].as_str())
            .collect();
        assert!(ids.contains(&"mistral-5-nano-mxfp4"));
        assert!(ids.contains(&"claude-sonnet-4-5"));

        // 3. Model wildcard routes cloud/claude-sonnet-4-5 -> cloud upstream with stripped prefix
        let cld_resp = cli
            .post(format!("http://{px_addr}/v1/chat/completions"))
            .header("X-GHNT-Proxy-Key", "lan-proxy-secret")
            .json(&serde_json::json!({
                "model": "cloud/claude-sonnet-4-5",
                "messages": [{"role": "user", "content": "hi"}]
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(cld_resp.headers().get("x-ghnt-route").unwrap(), "cloud");
        let cld_json: Value = cld_resp.json().await.unwrap();
        assert_eq!(cld_json["model"], "claude-sonnet-4-5");

        // 4. Local route does NOT receive GHNT's LAN Bearer credential upstream
        let loc_resp = cli
            .post(format!("http://{px_addr}/v1/chat/completions"))
            .header("Authorization", "Bearer lan-proxy-secret")
            .json(&serde_json::json!({
                "model": "local/mistral-5-nano-mxfp4",
                "messages": [{"role": "user", "content": "hi"}]
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(loc_resp.headers().get("x-ghnt-route").unwrap(), "local");
        let loc_json: Value = loc_resp.json().await.unwrap();
        assert_eq!(loc_json["model"], "mistral-5-nano-mxfp4");
        assert_eq!(loc_json["upstream_saw_auth"], false);

        // 5. Explicit /r/<route>/v1/... prefix routing works too
        let pref_resp = cli
            .post(format!("http://{px_addr}/r/cloud/v1/chat/completions"))
            .header("X-GHNT-Proxy-Key", "lan-proxy-secret")
            .json(&serde_json::json!({
                "model": "custom-model",
                "messages": [{"role": "user", "content": "hi"}]
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(pref_resp.headers().get("x-ghnt-route").unwrap(), "cloud");

        let recs = captured.lock().unwrap();
        assert_eq!(recs.len(), 3);
        assert_eq!(recs[0].engine, "openrouter");
        assert_eq!(recs[0].via, "proxy:cloud");
        assert_eq!(recs[1].engine, "basalt");
        assert_eq!(recs[1].via, "proxy:local");
        assert_eq!(recs[2].engine, "openrouter");
    }

    #[tokio::test]
    async fn proxy_blocks_dns_rebinding_csrf_path_traversal_and_bad_schemes() {
        use tower::ServiceExt;

        let bad_scheme = ProxyConfig {
            enabled: true,
            upstream: "ftp://127.0.0.1:21".into(),
            ..Default::default()
        };
        assert!(build_proxy_router(&bad_scheme, Arc::new(|_| {})).is_err());

        let good_cfg = ProxyConfig {
            enabled: true,
            host: "127.0.0.1".into(),
            upstream: "http://127.0.0.1:11434/v1".into(),
            ..Default::default()
        };
        let app = build_proxy_router(&good_cfg, Arc::new(|_| {})).unwrap();

        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/models")
                    .header("host", "evil.example:8964")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);

        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/chat/completions")
                    .header("host", "127.0.0.1:8964")
                    .header("origin", "https://evil.example")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);

        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/chat/completions")
                    .header("host", "127.0.0.1:8964")
                    .header("sec-fetch-site", "cross-site")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);

        for bad_path in ["/../admin", "/%2e%2e/admin"] {
            let resp = app
                .clone()
                .oneshot(
                    Request::builder()
                        .uri(bad_path)
                        .header("host", "127.0.0.1:8964")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "path {bad_path}");
        }
    }

    #[test]
    fn compile_route_never_persists_raw_upstream_ip_or_hostname() {
        let rt = ProxyRouteConfig {
            name: String::new(),
            upstream: "http://192.168.1.50:8081".to_string(),
            engine: String::new(),
            ..Default::default()
        };
        let compiled = compile_route(&rt, true, "route-1").unwrap();
        assert_eq!(compiled.name, "route-1");
        assert_eq!(compiled.engine_label, "upstream");
        assert_eq!(compiled.via_label, "proxy:route-1");
        assert!(!compiled.engine_label.contains("192.168"));
        assert!(!compiled.via_label.contains("192.168"));
    }
}
