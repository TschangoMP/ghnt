//! DNS-pinned SSRF-safe OpenAI-compatible streaming SSE benchmark client.

use memchr::memchr;
use reqwest::{Client, StatusCode, Url};
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::time::{Duration, Instant};
use tokio::sync::watch;

#[derive(Debug, Clone)]
pub struct ValidatedTarget {
    pub base_url: String,
    pub host: String,
    pub pinned_addrs: Vec<SocketAddr>,
}

#[derive(Debug)]
pub enum BenchClientError {
    Cancelled,
    ContextOverflow(String),
    HttpStatus(u16, String),
    Network(String),
    Timeout(String),
}

impl std::fmt::Display for BenchClientError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cancelled => write!(f, "benchmark cancelled"),
            Self::ContextOverflow(m) => write!(f, "context limit exceeded: {m}"),
            Self::HttpStatus(code, m) => write!(f, "target returned HTTP {code}: {m}"),
            Self::Network(m) => write!(f, "network error: {m}"),
            Self::Timeout(m) => write!(f, "request timeout: {m}"),
        }
    }
}

/// Normalize a base URL (`scheme://host[:port][path]`) and reject userinfo/query/fragment.
pub fn normalize_target_url(raw: &str) -> Result<Url, String> {
    let trimmed = raw.trim().trim_end_matches('/');
    let url = Url::parse(trimmed).map_err(|e| format!("invalid target URL: {e}"))?;
    let scheme = url.scheme();
    if scheme != "http" && scheme != "https" {
        return Err(format!(
            "unsupported URL scheme '{scheme}'; only http and https are allowed"
        ));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("target URL must not contain credentials".to_string());
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err("target URL must not contain query parameters or fragments".to_string());
    }
    if url.host_str().is_none() {
        return Err("target URL is missing a host".to_string());
    }
    Ok(url)
}

/// Strict SSRF validator:
/// - Scheme must be `http` or `https`, zero credentials/query/fragment.
/// - Resolves DNS up front so the resolved IPs can be pinned into `reqwest`.
/// - Unless the normalized base URL matches an explicitly allowlisted runtime/target,
///   EVERY resolved IP address MUST be loopback (`127.0.0.0/8` or `::1`).
pub async fn validate_and_resolve_target(
    raw_url: &str,
    allowed_urls: &[String],
) -> Result<ValidatedTarget, String> {
    let url = normalize_target_url(raw_url)?;
    let base_url = url.as_str().trim_end_matches('/').to_string();
    let host = url
        .host_str()
        .ok_or_else(|| "target URL missing host".to_string())?
        .to_string();
    let port = url
        .port_or_known_default()
        .ok_or_else(|| "target URL missing port".to_string())?;

    let is_allowlisted = allowed_urls.iter().any(|allowed| {
        normalize_target_url(allowed)
            .map(|u| u.as_str().trim_end_matches('/') == base_url)
            .unwrap_or(false)
    });

    // Strip brackets from IPv6 literals before DNS/SocketAddr resolution.
    let lookup_host = host.trim_start_matches('[').trim_end_matches(']');
    let addrs: Vec<SocketAddr> = tokio::net::lookup_host((lookup_host, port))
        .await
        .map_err(|e| format!("failed resolving target host '{host}': {e}"))?
        .collect();
    if addrs.is_empty() {
        return Err(format!("target host '{host}' resolved to zero addresses"));
    }

    if !is_allowlisted {
        for addr in &addrs {
            if !addr.ip().is_loopback() {
                return Err(format!(
                    "target '{host}' resolves to non-loopback address {}; add it to [bench].allowed_targets or [[runtimes]] in ghnt.toml to permit remote benchmarking",
                    addr.ip()
                ));
            }
        }
    }

    Ok(ValidatedTarget {
        base_url,
        host: lookup_host.to_string(),
        pinned_addrs: addrs,
    })
}

/// Build a redirect-disabled, proxy-disabled `reqwest::Client` pinned to the validated IPs.
pub fn build_pinned_client(target: &ValidatedTarget) -> Result<Client, String> {
    let mut builder = Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(15));
    // Pin host -> validated SocketAddrs (prevents DNS rebinding between check and connect).
    if target.host.parse::<std::net::IpAddr>().is_err() {
        builder = builder.resolve_to_addrs(&target.host, &target.pinned_addrs);
    }
    builder
        .build()
        .map_err(|e| format!("failed building benchmark HTTP client: {e}"))
}

#[derive(Debug, Clone)]
pub struct SseRequestParams<'a> {
    pub base_url: &'a str,
    pub model: &'a str,
    pub prompt: &'a str,
    pub messages: Option<&'a [crate::bench::prompts::ChatMessage]>,
    pub max_tokens: usize,
    pub temperature: f64,
    pub seed: u64,
    pub reasoning_mode: &'a str,
    pub api_key: Option<&'a str>,
    pub first_token_timeout: Duration,
    pub chunk_timeout: Duration,
}

#[derive(Debug, Clone)]
pub struct LiveChunkUpdate {
    pub phase: &'static str, // "thinking" | "generating"
    pub live_tps: Option<f64>,
}

#[derive(Debug, Clone)]
pub struct SseMeasurement {
    pub prompt_tokens: Option<i64>,
    pub completion_tokens: Option<i64>,
    pub cached_tokens: Option<i64>,
    pub ttft_ms: Option<i64>,
    pub ttfa_ms: Option<i64>,
    pub ttfa_truncated: bool,
    pub tg_tps: Option<f64>,
    pub pp_tps: Option<f64>,
    pub itl_p50_ms: Option<f64>,
    pub itl_p95_ms: Option<f64>,
    pub tpot_ms: Option<f64>,
    pub duration_ms: i64,
    pub finish: String,
    pub native_pp_tps: Option<f64>,
    pub native_tg_tps: Option<f64>,
    pub reasoning_chunks: usize,
    pub answer_chunks: usize,
}

/// Query `GET /v1/models` on a target to auto-discover model IDs when no adapter metadata exists.
pub async fn probe_v1_models(
    client: &Client,
    base_url: &str,
    api_key: Option<&str>,
) -> Vec<String> {
    let url = format!("{}/v1/models", base_url.trim_end_matches('/'));
    let mut req = client
        .get(url)
        .header("X-GHNT-Client", "ghnt-bench")
        .timeout(Duration::from_secs(5));
    if let Some(k) = api_key {
        req = req.bearer_auth(k);
    }
    let Ok(resp) = req.send().await else {
        return Vec::new();
    };
    if !resp.status().is_success() {
        return Vec::new();
    }
    let Ok(body) = resp.json::<Value>().await else {
        return Vec::new();
    };
    body.get("data")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|m| m.get("id").and_then(|v| v.as_str()).map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

fn request_messages(params: &SseRequestParams<'_>) -> Vec<Value> {
    params
        .messages
        .map(|messages| {
            messages
                .iter()
                .map(|message| {
                    json!({
                        "role": message.role,
                        "content": message.content.as_str(),
                    })
                })
                .collect()
        })
        .unwrap_or_else(|| {
            vec![json!({
                "role": "user",
                "content": params.prompt,
            })]
        })
}

/// Execute one streaming OpenAI `/v1/chat/completions` request with exact client-side monotonic
/// timers, `stream_options` fallback on 400/422, reasoning vs. answer split, and cancellation.
pub async fn execute_sse_request<F>(
    client: &Client,
    params: &SseRequestParams<'_>,
    cancel_rx: &mut watch::Receiver<bool>,
    mut on_chunk: F,
) -> Result<SseMeasurement, BenchClientError>
where
    F: FnMut(LiveChunkUpdate),
{
    match execute_sse_once(client, params, true, cancel_rx, &mut on_chunk).await {
        Ok(m) => Ok(m),
        Err(BenchClientError::HttpStatus(code, msg))
            if (code == 400 || code == 422) && !looks_like_context_overflow(&msg) =>
        {
            // Retry once without `stream_options` for engines that reject that field.
            execute_sse_once(client, params, false, cancel_rx, &mut on_chunk).await
        }
        Err(e) => Err(e),
    }
}

async fn execute_sse_once<F>(
    client: &Client,
    params: &SseRequestParams<'_>,
    include_stream_options: bool,
    cancel_rx: &mut watch::Receiver<bool>,
    on_chunk: &mut F,
) -> Result<SseMeasurement, BenchClientError>
where
    F: FnMut(LiveChunkUpdate),
{
    if *cancel_rx.borrow() {
        return Err(BenchClientError::Cancelled);
    }

    let url = format!(
        "{}/v1/chat/completions",
        params.base_url.trim_end_matches('/')
    );
    let mut payload = json!({
        "model": params.model,
        "messages": request_messages(params),
        "stream": true,
        "max_tokens": params.max_tokens,
        "temperature": params.temperature,
        "seed": params.seed,
    });
    if include_stream_options {
        payload["stream_options"] = json!({ "include_usage": true });
    }
    if params.reasoning_mode == "no_think" {
        payload["chat_template_kwargs"] = json!({ "enable_thinking": false });
    }

    let mut req = client
        .post(&url)
        .header("Content-Type", "application/json")
        .header("X-GHNT-Client", "ghnt-bench")
        .json(&payload);
    if let Some(k) = params.api_key {
        req = req.bearer_auth(k);
    }

    let t_start = Instant::now();
    let resp = tokio::select! {
        _ = wait_cancelled(cancel_rx) => return Err(BenchClientError::Cancelled),
        res = tokio::time::timeout(params.first_token_timeout, req.send()) => {
            match res {
                Ok(Ok(r)) => r,
                Ok(Err(e)) => return Err(BenchClientError::Network(sanitize_network_error(e))),
                Err(_) => return Err(BenchClientError::Timeout("timed out waiting for response headers".to_string())),
            }
        }
    };

    let status = resp.status();
    if !status.is_success() {
        let code = status.as_u16();
        let text = resp.text().await.unwrap_or_default();
        let snippet: String = text.chars().take(280).collect();
        if status == StatusCode::PAYLOAD_TOO_LARGE
            || (status == StatusCode::BAD_REQUEST && looks_like_context_overflow(&snippet))
        {
            return Err(BenchClientError::ContextOverflow(snippet));
        }
        return Err(BenchClientError::HttpStatus(code, snippet));
    }

    let mut resp = resp;
    let mut buf: Vec<u8> = Vec::with_capacity(4096);
    let mut t_first_tok: Option<Instant> = None;
    let mut t_first_ans: Option<Instant> = None;
    let mut t_last_tok: Option<Instant> = None;
    let mut prev_tok_t: Option<Instant> = None;
    let mut itl_ms: Vec<f64> = Vec::new();
    let mut saw_reasoning = false;
    let mut reasoning_chunks = 0usize;
    let mut answer_chunks = 0usize;
    let mut in_think_tag = false;
    let mut chunk_count = 0usize;
    let mut finish = "stop".to_string();
    let mut prompt_tokens: Option<i64> = None;
    let mut completion_tokens: Option<i64> = None;
    let mut cached_tokens: Option<i64> = None;
    let mut native_pp_tps: Option<f64> = None;
    let mut native_tg_tps: Option<f64> = None;
    let mut done = false;

    while !done {
        let wait_dur = if t_first_tok.is_none() {
            params
                .first_token_timeout
                .saturating_sub(t_start.elapsed())
                .max(Duration::from_secs(1))
        } else {
            params.chunk_timeout
        };

        let next_chunk = tokio::select! {
            _ = wait_cancelled(cancel_rx) => return Err(BenchClientError::Cancelled),
            res = tokio::time::timeout(wait_dur, resp.chunk()) => {
                match res {
                    Ok(Ok(opt)) => opt,
                    Ok(Err(e)) => return Err(BenchClientError::Network(sanitize_network_error(e))),
                    Err(_) => return Err(BenchClientError::Timeout(
                        if t_first_tok.is_none() {
                            "timed out waiting for first token".to_string()
                        } else {
                            "timed out waiting for next stream chunk".to_string()
                        }
                    )),
                }
            }
        };

        let Some(bytes) = next_chunk else {
            break;
        };
        if bytes.is_empty() {
            continue;
        }
        buf.extend_from_slice(&bytes);

        let mut cursor = 0usize;
        while let Some(rel) = memchr(b'\n', &buf[cursor..]) {
            let line_end = cursor + rel;
            let mut line = &buf[cursor..line_end];
            cursor = line_end + 1;
            if line.ends_with(b"\r") {
                line = &line[..line.len() - 1];
            }
            if line.is_empty() || line.starts_with(b":") {
                continue;
            }
            let payload_bytes = if let Some(rest) = line.strip_prefix(b"data:") {
                trim_ascii(rest)
            } else {
                continue;
            };
            if payload_bytes.is_empty() {
                continue;
            }
            if payload_bytes == b"[DONE]" {
                done = true;
                break;
            }
            let Ok(v) = serde_json::from_slice::<Value>(payload_bytes) else {
                continue;
            };
            let now = Instant::now();

            // Extract usage if present
            if let Some(usage) = v.get("usage").and_then(|u| u.as_object()) {
                if let Some(p) = usage.get("prompt_tokens").and_then(|x| x.as_i64()) {
                    prompt_tokens = Some(p);
                }
                if let Some(c) = usage.get("completion_tokens").and_then(|x| x.as_i64()) {
                    completion_tokens = Some(c);
                }
                if let Some(c) = usage
                    .get("prompt_tokens_details")
                    .and_then(|d| d.get("cached_tokens"))
                    .and_then(|x| x.as_i64())
                    .or_else(|| {
                        usage
                            .get("cache_read_input_tokens")
                            .and_then(|x| x.as_i64())
                    })
                    .or_else(|| usage.get("cached_tokens").and_then(|x| x.as_i64()))
                {
                    cached_tokens = Some(c);
                }
            }

            // Optional engine-native timings (llama.cpp / Basalt)
            if let Some(timings) = v.get("timings").and_then(|t| t.as_object()) {
                if let Some(pp) = timings
                    .get("prompt_per_second")
                    .and_then(|x| x.as_f64())
                    .filter(|x| x.is_finite() && *x > 0.0)
                {
                    native_pp_tps = Some(pp);
                }
                if let Some(tg) = timings
                    .get("predicted_per_second")
                    .and_then(|x| x.as_f64())
                    .filter(|x| x.is_finite() && *x > 0.0)
                {
                    native_tg_tps = Some(tg);
                }
                if cached_tokens.is_none() {
                    if let Some(cn) = timings.get("cache_n").and_then(|x| x.as_i64()) {
                        cached_tokens = Some(cn);
                    }
                }
                if prompt_tokens.is_none() {
                    let pn = timings
                        .get("prompt_n")
                        .and_then(|x| x.as_i64())
                        .unwrap_or(0);
                    let cn = timings.get("cache_n").and_then(|x| x.as_i64()).unwrap_or(0);
                    if pn + cn > 0 {
                        prompt_tokens = Some(pn + cn);
                    }
                }
                if completion_tokens.is_none() {
                    if let Some(pred) = timings.get("predicted_n").and_then(|x| x.as_i64()) {
                        if pred > 0 {
                            completion_tokens = Some(pred);
                        }
                    }
                }
            }

            // Inspect delta tokens
            if let Some(choice) = v
                .get("choices")
                .and_then(|c| c.as_array())
                .and_then(|a| a.first())
            {
                if let Some(fr) = choice.get("finish_reason").and_then(|x| x.as_str()) {
                    if !fr.is_empty() {
                        finish = fr.to_string();
                    }
                }
                if let Some(delta) = choice.get("delta").and_then(|d| d.as_object()) {
                    let r_text = delta
                        .get("reasoning_content")
                        .or_else(|| delta.get("reasoning"))
                        .and_then(|x| x.as_str())
                        .unwrap_or("");
                    let c_text = delta.get("content").and_then(|x| x.as_str()).unwrap_or("");
                    let has_tools = delta
                        .get("tool_calls")
                        .and_then(|x| x.as_array())
                        .is_some_and(|a| !a.is_empty());

                    let mut tok_emitted = false;
                    let mut is_ans = false;
                    let mut is_reason = false;

                    if !r_text.is_empty() {
                        tok_emitted = true;
                        is_reason = true;
                        saw_reasoning = true;
                    }
                    if !c_text.is_empty() {
                        tok_emitted = true;
                        // Support inline `<think>...</think>` streams in addition to structured `reasoning_content`.
                        if t_first_ans.is_none() {
                            if !in_think_tag && c_text.contains("<think>") {
                                in_think_tag = true;
                                saw_reasoning = true;
                                is_reason = true;
                            }
                            if in_think_tag {
                                is_reason = true;
                                if let Some(pos) = c_text.find("</think>") {
                                    in_think_tag = false;
                                    let after = &c_text[pos + "</think>".len()..];
                                    if !after.trim().is_empty() {
                                        is_ans = true;
                                    }
                                }
                            } else if !c_text.trim().is_empty() || t_first_tok.is_some() {
                                is_ans = true;
                            }
                        } else {
                            is_ans = true;
                        }
                    }
                    if has_tools {
                        tok_emitted = true;
                        is_ans = true;
                    }

                    if tok_emitted {
                        if is_reason {
                            reasoning_chunks += 1;
                        }
                        if is_ans {
                            answer_chunks += 1;
                        }
                        chunk_count += 1;
                        if t_first_tok.is_none() {
                            t_first_tok = Some(now);
                        }
                        if is_ans && t_first_ans.is_none() {
                            t_first_ans = Some(now);
                        }
                        if let Some(prev) = prev_tok_t {
                            itl_ms.push(now.duration_since(prev).as_secs_f64() * 1000.0);
                        }
                        prev_tok_t = Some(now);
                        t_last_tok = Some(now);

                        let live_tps = t_first_tok.and_then(|tf| {
                            let elapsed = now.duration_since(tf).as_secs_f64();
                            if chunk_count >= 2 && elapsed > 0.05 {
                                Some((chunk_count - 1) as f64 / elapsed)
                            } else {
                                None
                            }
                        });
                        on_chunk(LiveChunkUpdate {
                            phase: if is_reason && !is_ans {
                                "thinking"
                            } else {
                                "generating"
                            },
                            live_tps,
                        });
                    }
                }
            }
        }
        if cursor > 0 {
            buf.drain(..cursor);
        }
    }

    let total_dur = t_start.elapsed();
    let duration_ms = total_dur.as_millis() as i64;
    let ttft_ms = t_first_tok.map(|t| t.duration_since(t_start).as_millis() as i64);
    let ttfa_ms = t_first_ans.map(|t| t.duration_since(t_start).as_millis() as i64);
    let eff_completion = completion_tokens.or((chunk_count > 0).then_some(chunk_count as i64));
    let ttfa_truncated =
        t_first_ans.is_none() && (saw_reasoning || eff_completion.unwrap_or(0) > 0);

    let decode_s = match (t_first_tok, t_last_tok) {
        (Some(a), Some(b)) if b > a => Some(b.duration_since(a).as_secs_f64()),
        _ => None,
    };

    let tg_tps = match (eff_completion, decode_s) {
        (Some(c), Some(ds)) if c >= 2 && ds > 0.005 => Some((c - 1) as f64 / ds),
        _ => native_tg_tps,
    };

    let pp_tps = match (prompt_tokens, ttft_ms) {
        (Some(p), Some(ttft)) if p > 0 && ttft > 0 => {
            let fresh = (p - cached_tokens.unwrap_or(0)).max(0);
            if fresh > 0 {
                Some(fresh as f64 / (ttft as f64 / 1000.0))
            } else {
                native_pp_tps
            }
        }
        _ => native_pp_tps,
    };

    let tpot_ms = match (eff_completion, decode_s) {
        (Some(c), Some(ds)) if c >= 2 && ds > 0.0 => Some((ds * 1000.0) / (c - 1) as f64),
        _ => None,
    };

    let itl_p50_ms = percentile(&mut itl_ms, 0.50);
    let itl_p95_ms = percentile(&mut itl_ms, 0.95);

    Ok(SseMeasurement {
        prompt_tokens,
        completion_tokens: eff_completion,
        cached_tokens,
        ttft_ms,
        ttfa_ms,
        ttfa_truncated,
        tg_tps,
        pp_tps,
        itl_p50_ms,
        itl_p95_ms,
        tpot_ms,
        duration_ms,
        finish,
        native_pp_tps,
        native_tg_tps,
        reasoning_chunks,
        answer_chunks,
    })
}

fn sanitize_network_error(e: reqwest::Error) -> String {
    let clean = crate::bench::export::sanitize_inline_text(&e.without_url().to_string());
    if clean.is_empty() {
        "network request failed".to_string()
    } else {
        clean
    }
}

async fn wait_cancelled(rx: &mut watch::Receiver<bool>) {
    if *rx.borrow() {
        return;
    }
    while rx.changed().await.is_ok() {
        if *rx.borrow() {
            return;
        }
    }
    // Sender dropped without cancelling; wait forever so select! picks the main branch.
    std::future::pending::<()>().await;
}

fn trim_ascii(mut s: &[u8]) -> &[u8] {
    while let Some((&first, rest)) = s.split_first() {
        if first.is_ascii_whitespace() {
            s = rest;
        } else {
            break;
        }
    }
    while let Some((&last, rest)) = s.split_last() {
        if last.is_ascii_whitespace() {
            s = rest;
        } else {
            break;
        }
    }
    s
}

fn looks_like_context_overflow(msg: &str) -> bool {
    let low = msg.to_ascii_lowercase();
    low.contains("context")
        || low.contains("n_ctx")
        || low.contains("too long")
        || low.contains("exceeds")
        || low.contains("maximum context")
        || low.contains("prompt length")
        || low.contains("kv cache")
}

fn percentile(vals: &mut [f64], p: f64) -> Option<f64> {
    if vals.is_empty() {
        return None;
    }
    vals.sort_by(|a, b| a.total_cmp(b));
    let pos = (vals.len() - 1) as f64 * p;
    let lo = pos.floor() as usize;
    let hi = pos.ceil() as usize;
    if lo == hi {
        Some(vals[lo])
    } else {
        Some(vals[lo] + (vals[hi] - vals[lo]) * (pos - lo as f64))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_messages_use_structured_chat_messages_when_provided() {
        let structured = vec![
            crate::bench::prompts::ChatMessage {
                role: "system",
                content: "shared prefix".to_string(),
            },
            crate::bench::prompts::ChatMessage {
                role: "user",
                content: "Follow-up instruction".to_string(),
            },
        ];
        let params = SseRequestParams {
            base_url: "http://127.0.0.1:8080",
            model: "test-model",
            prompt: "fallback prompt",
            messages: Some(&structured),
            max_tokens: 16,
            temperature: 0.2,
            seed: 42,
            reasoning_mode: "default",
            api_key: None,
            first_token_timeout: Duration::from_secs(1),
            chunk_timeout: Duration::from_secs(1),
        };

        let messages = request_messages(&params);
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0]["role"], "system");
        assert_eq!(messages[0]["content"], "shared prefix");
        assert_eq!(messages[1]["role"], "user");
        assert_eq!(messages[1]["content"], "Follow-up instruction");
    }

    #[tokio::test]
    async fn ssrf_validator_rejects_non_loopback_and_bad_schemes() {
        // Metadata IP must be rejected when not allowlisted
        let err = validate_and_resolve_target("http://169.254.169.254/latest", &[])
            .await
            .unwrap_err();
        assert!(err.contains("non-loopback"), "unexpected err: {err}");

        // Private LAN IP must be rejected by default
        let err_lan = validate_and_resolve_target("http://192.168.1.50:8080", &[])
            .await
            .unwrap_err();
        assert!(err_lan.contains("non-loopback"));

        // Non-HTTP scheme rejected
        let err_scheme = validate_and_resolve_target("file:///etc/passwd", &[])
            .await
            .unwrap_err();
        assert!(err_scheme.contains("scheme"));

        // Userinfo rejected
        let err_auth = validate_and_resolve_target("http://user:pass@127.0.0.1:8080", &[])
            .await
            .unwrap_err();
        assert!(err_auth.contains("credentials"));

        // Loopback passes
        let ok = validate_and_resolve_target("http://127.0.0.1:8081/", &[])
            .await
            .unwrap();
        assert_eq!(ok.base_url, "http://127.0.0.1:8081");
        assert!(ok.pinned_addrs.iter().all(|a| a.ip().is_loopback()));

        // Explicit allowlist permits configured LAN runtime
        let ok_lan = validate_and_resolve_target(
            "http://192.168.1.50:8080",
            &["http://192.168.1.50:8080".to_string()],
        )
        .await
        .unwrap();
        assert_eq!(ok_lan.base_url, "http://192.168.1.50:8080");
    }
}
