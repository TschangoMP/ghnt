//! Normalized JSONL log parser supporting Strata/Gateway, LiteLLM, and generic schemas.

use crate::models::RequestRecord;
use chrono::DateTime;
use serde_json::Value;
use std::collections::BTreeMap;

pub const GENERATION_PATHS: &[&str] = &[
    "/v1/chat/completions",
    "/v1/completions",
    "/v1/messages",
    "/v1/responses",
    "/api/chat",
    "/api/generate",
];

pub fn is_generation_path(path: &str) -> bool {
    GENERATION_PATHS.contains(&path)
}

#[derive(Debug)]
pub enum LineParse {
    Record(Box<RequestRecord>),
    Ignore,
    Malformed,
}

pub fn parse_timestamp(val: &Value) -> Option<i64> {
    if let Some(i) = val.as_i64() {
        if i <= 0 {
            return None;
        }
        return Some(if i > 1_000_000_000_000 { i / 1000 } else { i });
    }
    if let Some(f) = val.as_f64() {
        if f <= 0.0 || !f.is_finite() {
            return None;
        }
        let secs = if f > 1e12 { f / 1000.0 } else { f };
        return Some(secs as i64);
    }
    let s = val.as_str()?.trim();
    if s.is_empty() {
        return None;
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        return Some(dt.timestamp());
    }
    // Support naive ISO-8601 treated as UTC
    if let Ok(ndt) = chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S%.f") {
        return Some(ndt.and_utc().timestamp());
    }
    if let Ok(num) = s.parse::<f64>() {
        if num > 0.0 && num.is_finite() {
            return Some(if num > 1e12 {
                (num / 1000.0) as i64
            } else {
                num as i64
            });
        }
    }
    None
}

fn get_nested<'a>(obj: &'a Value, dotted: &str) -> Option<&'a Value> {
    let mut cur = obj;
    for part in dotted.split('.') {
        cur = cur.as_object()?.get(part)?;
    }
    if cur.is_null() {
        None
    } else {
        Some(cur)
    }
}

fn first_present<'a>(obj: &'a Value, keys: &[&str]) -> Option<&'a Value> {
    for k in keys {
        let hit = if k.contains('.') {
            get_nested(obj, k)
        } else {
            obj.as_object()
                .and_then(|m| m.get(*k))
                .filter(|v| !v.is_null())
        };
        if hit.is_some() {
            return hit;
        }
    }
    None
}

fn opt_i64(val: Option<&Value>) -> Option<i64> {
    let v = val?;
    if v.is_boolean() {
        return None;
    }
    v.as_i64()
        .or_else(|| v.as_f64().map(|f| f.round() as i64))
        .or_else(|| {
            v.as_str()
                .and_then(|s| s.trim().parse::<f64>().ok())
                .map(|f| f.round() as i64)
        })
}

fn opt_ms(val: Option<&Value>, already_ms: bool) -> Option<i64> {
    let v = val?;
    if v.is_boolean() {
        return None;
    }
    let f = v
        .as_f64()
        .or_else(|| v.as_i64().map(|i| i as f64))
        .or_else(|| v.as_str().and_then(|s| s.trim().parse::<f64>().ok()))?;
    if !f.is_finite() {
        return None;
    }
    Some(if already_ms {
        f.round() as i64
    } else {
        (f * 1000.0).round() as i64
    })
}

fn opt_x10(val: Option<&Value>) -> Option<i64> {
    let v = val?;
    if v.is_boolean() {
        return None;
    }
    let f = v
        .as_f64()
        .or_else(|| v.as_i64().map(|i| i as f64))
        .or_else(|| v.as_str().and_then(|s| s.trim().parse::<f64>().ok()))?;
    if !f.is_finite() {
        return None;
    }
    Some((f * 10.0).round() as i64)
}

fn clean_label(val: Option<&Value>, default: &str) -> String {
    let raw = match val {
        Some(Value::String(s)) => s.trim().to_string(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    };
    if raw.is_empty() || raw == "-" {
        default.to_string()
    } else {
        raw
    }
}

pub fn parse_jsonl_line(
    line: &str,
    source_name: &str,
    fmt: &str,
    field_map: &BTreeMap<String, String>,
) -> LineParse {
    let stripped = line.trim();
    if stripped.is_empty() {
        return LineParse::Ignore;
    }
    let Ok(raw) = serde_json::from_str::<Value>(stripped) else {
        return LineParse::Malformed;
    };
    if !raw.is_object() {
        return LineParse::Malformed;
    }

    let pick = |canonical: &str, fallbacks: &[&str]| -> Option<&Value> {
        if let Some(mapped) = field_map.get(canonical) {
            if let Some(v) = get_nested(&raw, mapped) {
                return Some(v);
            }
        }
        first_present(&raw, fallbacks)
    };

    if let Some(path_v) = pick("path", &["path", "endpoint", "call_type"]) {
        if let Some(p_str) = path_v.as_str().map(str::trim) {
            if p_str.starts_with('/') {
                if !is_generation_path(p_str) {
                    return LineParse::Ignore;
                }
            } else if fmt == "litellm"
                && !matches!(
                    p_str,
                    "completion" | "acompletion" | "text_completion" | "responses"
                )
            {
                return LineParse::Ignore;
            }
        }
    } else if fmt == "strata" || fmt == "gateway" {
        return LineParse::Ignore;
    }

    let Some(raw_ts_val) = pick("ts", &["ts", "timestamp", "startTime", "created", "time"]) else {
        return LineParse::Malformed;
    };
    let Some(ts) = parse_timestamp(raw_ts_val) else {
        return LineParse::Malformed;
    };
    let raw_ts = match raw_ts_val {
        Value::String(s) => s.trim().to_string(),
        other => other.to_string(),
    };

    let model = clean_label(
        pick("model", &["model", "model_id", "request_model"]),
        "unknown",
    );
    let client = clean_label(
        pick(
            "client",
            &[
                "client",
                "harness",
                "user",
                "metadata.client",
                "metadata.user_api_key_alias",
            ],
        ),
        "unknown",
    );
    let engine = clean_label(
        pick("engine", &["engine", "custom_llm_provider", "provider"]),
        source_name,
    );
    let via = clean_label(pick("via", &["via"]), source_name);
    let finish = clean_label(pick("finish", &["finish", "finish_reason"]), "unlogged");
    let status = opt_i64(pick("status", &["status", "status_code", "http_status"])).unwrap_or(200);

    let inp = opt_i64(pick(
        "input_tokens",
        &[
            "input_tokens",
            "prompt_tokens",
            "usage.prompt_tokens",
            "usage.input_tokens",
        ],
    ))
    .unwrap_or(0)
    .max(0);
    let out = opt_i64(pick(
        "output_tokens",
        &[
            "output_tokens",
            "completion_tokens",
            "usage.completion_tokens",
            "usage.output_tokens",
        ],
    ))
    .unwrap_or(0)
    .max(0);
    let cached = opt_i64(pick(
        "cached_tokens",
        &[
            "cached_tokens",
            "usage.prompt_tokens_details.cached_tokens",
            "usage.cache_read_input_tokens",
            "cache_read_input_tokens",
        ],
    ))
    .unwrap_or(0)
    .max(0);
    let reasoning = opt_i64(pick(
        "reasoning_tokens",
        &[
            "reasoning_tokens",
            "usage.completion_tokens_details.reasoning_tokens",
            "usage.output_tokens_details.reasoning_tokens",
        ],
    ))
    .unwrap_or(0)
    .max(0);

    let dur_ms = opt_ms(pick("duration_ms", &["duration_ms", "latency_ms"]), true).or_else(|| {
        opt_ms(
            pick("duration_s", &["duration_s", "response_time", "latency_s"]),
            false,
        )
    });
    let ttft_ms = opt_ms(pick("ttft_ms", &["ttft_ms"]), true)
        .or_else(|| opt_ms(pick("ttft_s", &["ttft_s"]), false));
    let ttfa_ms = opt_ms(pick("ttfa_ms", &["ttfa_ms"]), true)
        .or_else(|| opt_ms(pick("ttfa_s", &["ttfa_s"]), false));
    let decode_x10 = opt_x10(pick(
        "decode_tok_s",
        &[
            "decode_tok_s",
            "tokens_per_second",
            "timings.predicted_per_second",
        ],
    ));
    let trace_id = pick("trace_id", &["trace_id", "request_id", "id"])
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let session_key = pick("session_key", &["session_key", "session_id"])
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    LineParse::Record(Box::new(RequestRecord {
        ts,
        source: source_name.to_string(),
        model,
        client,
        engine,
        via,
        status,
        input_tokens: inp,
        output_tokens: out,
        cached_tokens: cached,
        reasoning_tokens: reasoning,
        duration_ms: dur_ms,
        ttft_ms,
        ttfa_ms,
        decode_x10,
        finish,
        trace_id,
        session_key,
        raw_ts,
    }))
}
