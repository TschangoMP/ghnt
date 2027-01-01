//! Async llama.cpp / llama-server adapter (never calls `/metrics` to avoid autoloading).

use crate::models::{ActiveModel, LivePhase};
use reqwest::Client;
use serde_json::Value;
use std::time::Duration;

pub struct LlamaCppAdapter {
    pub name: String,
    pub url: String,
    timeout: Duration,
    probe_slots: bool,
    api_key: Option<String>,
    /// Engine identity reported on discovered models ("llama.cpp" or "ik_llama.cpp").
    pub engine: String,
}

impl LlamaCppAdapter {
    pub fn new(
        url: String,
        name: String,
        timeout_s: f64,
        probe_slots: bool,
        api_key: Option<String>,
    ) -> Self {
        Self {
            name,
            url: url.trim_end_matches('/').to_string(),
            timeout: Duration::from_secs_f64(timeout_s.max(0.1)),
            probe_slots,
            api_key,
            engine: "llama.cpp".to_string(),
        }
    }

    /// Preserve a fork's identity (e.g. ik_llama.cpp) instead of reporting llama.cpp.
    pub fn with_engine(mut self, engine: &str) -> Self {
        self.engine = engine.to_string();
        self
    }

    pub async fn probe(&self, client: &Client) -> (bool, Vec<ActiveModel>) {
        let key = self.api_key.as_deref();
        let mut resp = get_json(client, &format!("{}/models", self.url), self.timeout, key).await;
        if resp.is_none() {
            resp = get_json(
                client,
                &format!("{}/v1/models", self.url),
                self.timeout,
                key,
            )
            .await;
        }
        let Some(data) = resp else {
            return (false, Vec::new());
        };
        let Some(arr) = data.get("data").and_then(|v| v.as_array()) else {
            return (true, Vec::new());
        };

        let mut active_slots = 0i64;
        let mut total_slots = 0i64;
        let mut kv_used = 0i64;
        let mut kv_cap: Option<i64> = None;

        // Probe /props for build info and model ftype (engine version, quant fallback).
        let mut props_build_info: Option<String> = None;
        let mut props_model_ftype: Option<String> = None;
        if let Some(props) =
            get_json(client, &format!("{}/props", self.url), self.timeout, key).await
        {
            props_build_info = props
                .get("build_info")
                .and_then(|v| v.as_str())
                .map(str::to_string);
            props_model_ftype = props
                .get("model_ftype")
                .and_then(|v| v.as_str())
                .map(str::to_string);
        }

        if self.probe_slots {
            if let Some(slots) = get_json(client, &format!("{}/slots", self.url), self.timeout, key)
                .await
                .and_then(|v| v.as_array().cloned())
            {
                total_slots = slots.len() as i64;
                for s in &slots {
                    if s.get("is_processing")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false)
                    {
                        active_slots += 1;
                    }
                    if let Some(nc) = s.get("n_ctx").and_then(|v| v.as_i64()) {
                        kv_cap = Some(kv_cap.unwrap_or(0).max(nc));
                    }
                    let used = s
                        .get("next_token")
                        .and_then(|v| v.as_array())
                        .and_then(|a| a.first())
                        .and_then(|nt| nt.get("n_decoded"))
                        .and_then(|v| v.as_i64())
                        .or_else(|| s.get("n_past").and_then(|v| v.as_i64()))
                        .unwrap_or(0);
                    kv_used = kv_used.max(used);
                }
            }
        }

        let mut active = Vec::new();
        for m in arr {
            let st = match m.get("status") {
                Some(Value::Object(obj)) => obj
                    .get("value")
                    .and_then(|v| v.as_str())
                    .unwrap_or("unknown")
                    .to_string(),
                Some(Value::String(s)) => s.clone(),
                Some(_) => "unknown".to_string(),
                None => "loaded".to_string(),
            };
            if st != "loaded" && st != "loading" {
                continue;
            }
            let id = m
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or("unknown")
                .to_string();
            let meta = m.get("meta");
            let ctx = meta
                .and_then(|mt| mt.get("n_ctx_train"))
                .and_then(|v| v.as_i64())
                .or(kv_cap);
            let params_total = meta
                .and_then(|mt| mt.get("n_params"))
                .and_then(|v| v.as_i64());
            let model_size_bytes = meta.and_then(|mt| mt.get("size")).and_then(|v| v.as_i64());
            let meta_ftype = meta.and_then(|mt| mt.get("ftype")).and_then(|v| {
                // Upstream may return ftype as a string (e.g. "Q4_K_M") or as
                // an integer llama_ftype enum. Handle both.
                v.as_str()
                    .map(str::to_string)
                    .or_else(|| v.as_i64().map(ftype_enum_to_string))
            });
            let mut entry = ActiveModel::new(id, self.name.clone(), self.engine.clone());
            entry.state = st;
            entry.context = ctx;
            entry.params_total = params_total;
            entry.model_size_bytes = model_size_bytes;
            // Quant fallback: meta.ftype > props.model_ftype
            if entry.quant.is_empty() {
                entry.quant = meta_ftype.or(props_model_ftype.clone()).unwrap_or_default();
            }
            // Engine version from build_info (e.g. "b1234-abc123" -> "b1234").
            if entry.version.is_empty() {
                if let Some(bi) = props_build_info.as_deref() {
                    entry.version = bi
                        .split('-')
                        .next()
                        .filter(|s| s.starts_with('b'))
                        .unwrap_or(bi)
                        .to_string();
                }
            }
            entry.active_slots = active_slots;
            entry.total_slots = total_slots;
            entry.live = Some(LivePhase {
                state: if active_slots > 0 {
                    "generating"
                } else {
                    "idle"
                }
                .to_string(),
                phase: if active_slots > 0 {
                    Some("generating".to_string())
                } else {
                    None
                },
                kv_used,
                kv_capacity: kv_cap,
                ..Default::default()
            });
            active.push(entry);
        }
        (true, active)
    }
}

/// Map a `llama_ftype` integer enum value to its quant name string.
/// Values from ggml-org/llama.cpp `enum llama_ftype` (include/llama.h).
fn ftype_enum_to_string(n: i64) -> String {
    match n {
        0 => "F32",
        1 => "F16",
        2 => "Q4_0",
        3 => "Q4_1",
        7 => "Q8_0",
        8 => "Q5_0",
        9 => "Q5_1",
        10 => "Q2_K",
        11 => "Q3_K_S",
        12 => "Q3_K_M",
        13 => "Q3_K_L",
        14 => "Q4_K_S",
        15 => "Q4_K_M",
        16 => "Q5_K_S",
        17 => "Q5_K_M",
        18 => "Q6_K",
        19 => "IQ2_XXS",
        20 => "IQ2_XS",
        21 => "Q2_K_S",
        22 => "IQ3_XS",
        23 => "IQ3_XXS",
        24 => "IQ1_S",
        25 => "IQ4_NL",
        26 => "IQ3_S",
        27 => "IQ3_M",
        28 => "IQ2_S",
        29 => "IQ2_M",
        30 => "IQ4_XS",
        31 => "IQ1_M",
        32 => "BF16",
        36 => "TQ1_0",
        37 => "TQ2_0",
        38 => "MXFP4_MOE",
        39 => "NVFP4",
        40 => "Q1_0",
        41 => "Q2_0",
        42 => "F8_E4M3",
        143 => "PTQ1_0",
        _ => return format!("ftype_{n}"),
    }
    .to_string()
}

async fn get_json(
    client: &Client,
    url: &str,
    timeout: Duration,
    api_key: Option<&str>,
) -> Option<Value> {
    let mut req = client.get(url).timeout(timeout);
    if let Some(k) = api_key {
        req = req.bearer_auth(k);
    }
    let resp = req.send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    resp.json::<Value>().await.ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        http::{header, HeaderMap, StatusCode},
        routing::get,
        Json, Router,
    };
    use serde_json::json;

    #[tokio::test]
    async fn probe_sends_bearer_token_when_configured() {
        let app = Router::new().route(
            "/models",
            get(|headers: HeaderMap| async move {
                let auth = headers
                    .get(header::AUTHORIZATION)
                    .and_then(|v| v.to_str().ok());
                if auth != Some("Bearer test-router-key") {
                    return (
                        StatusCode::UNAUTHORIZED,
                        Json(json!({"error": "Invalid API Key"})),
                    );
                }
                (
                    StatusCode::OK,
                    Json(json!({
                        "data": [
                            { "id": "qwen/qwen3-embedding-0.6b", "status": { "value": "loaded" } }
                        ]
                    })),
                )
            }),
        );

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let client = Client::builder().no_proxy().build().unwrap();
        let url = format!("http://{addr}");

        let unauth = LlamaCppAdapter::new(url.clone(), "llama".into(), 1.0, false, None);
        let (up, models) = unauth.probe(&client).await;
        assert!(!up);
        assert!(models.is_empty());

        let authed = LlamaCppAdapter::new(
            url,
            "llama".into(),
            1.0,
            false,
            Some("test-router-key".into()),
        );
        let (up, models) = authed.probe(&client).await;
        assert!(up);
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].model, "qwen/qwen3-embedding-0.6b");

        srv.abort();
    }

    #[tokio::test]
    async fn probe_extracts_meta_params_size_and_props_build_info() {
        let app = Router::new()
            .route(
                "/models",
                get(|| async move {
                    Json(json!({
                        "data": [
                            {
                                "id": "test-model",
                                "status": { "value": "loaded" },
                                "meta": {
                                    "n_params": 35000000000i64,
                                    "size": 19000000000i64,
                                    "n_ctx_train": 32768,
                                    "ftype": "Q4_K_M"
                                }
                            }
                        ]
                    }))
                }),
            )
            .route(
                "/props",
                get(|| async move {
                    Json(json!({
                        "build_info": "b5555-abc123def",
                        "model_ftype": "Q4_K_M"
                    }))
                }),
            );

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let client = Client::builder().no_proxy().build().unwrap();
        let url = format!("http://{addr}");

        let adapter = LlamaCppAdapter::new(url, "llama".into(), 1.0, false, None);
        let (up, models) = adapter.probe(&client).await;
        assert!(up);
        assert_eq!(models.len(), 1);
        let m = &models[0];
        assert_eq!(m.model, "test-model");
        assert_eq!(m.params_total, Some(35_000_000_000));
        assert_eq!(m.model_size_bytes, Some(19_000_000_000));
        assert_eq!(m.context, Some(32768));
        assert_eq!(m.quant, "Q4_K_M");
        assert_eq!(m.version, "b5555");

        srv.abort();
    }
}
