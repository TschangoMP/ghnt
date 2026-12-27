//! Async LM Studio (`/api/v0/models` + `/v1/models`) and `mlx_lm.server` RuntimeAdapters.

use crate::models::{ActiveModel, LivePhase};
use reqwest::Client;
use serde_json::Value;
use std::time::Duration;

pub struct LmStudioAdapter {
    pub name: String,
    pub url: String,
    timeout: Duration,
}

impl LmStudioAdapter {
    pub fn new(url: String, name: String, timeout_s: f64) -> Self {
        Self {
            name,
            url: url.trim_end_matches('/').to_string(),
            timeout: Duration::from_secs_f64(timeout_s.max(0.1)),
        }
    }

    pub async fn probe(&self, client: &Client) -> (bool, Vec<ActiveModel>) {
        // Prefer LM Studio's rich /api/v0/models endpoint (reports loaded state, quant, loaded context).
        if let Some(v0) =
            get_json(client, &format!("{}/api/v0/models", self.url), self.timeout).await
        {
            if let Some(arr) = v0.get("data").and_then(|v| v.as_array()) {
                let mut active = Vec::new();
                for m in arr {
                    let st = m
                        .get("state")
                        .and_then(|v| v.as_str())
                        .unwrap_or("not-loaded");
                    if st != "loaded" && st != "loading" {
                        continue;
                    }
                    let id = m
                        .get("id")
                        .and_then(|v| v.as_str())
                        .unwrap_or("unknown")
                        .to_string();
                    let quant = m
                        .get("quantization")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    let arch = m
                        .get("arch")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    let ctx = m
                        .get("loaded_context_length")
                        .or_else(|| m.get("max_context_length"))
                        .and_then(|v| v.as_i64());

                    let mut entry = ActiveModel::new(id, self.name.clone(), "lmstudio");
                    entry.state = st.to_string();
                    entry.quant = quant;
                    entry.version = arch;
                    entry.context = ctx;
                    entry.live = Some(LivePhase {
                        state: "idle".to_string(),
                        kv_capacity: ctx,
                        ..Default::default()
                    });
                    active.push(entry);
                }
                return (true, active);
            }
        }

        // Fallback to OpenAI-compatible /v1/models
        if let Some(v1) = get_json(client, &format!("{}/v1/models", self.url), self.timeout).await {
            if let Some(arr) = v1.get("data").and_then(|v| v.as_array()) {
                let mut active = Vec::new();
                for m in arr {
                    let Some(id) = m.get("id").and_then(|v| v.as_str()) else {
                        continue;
                    };
                    let mut entry = ActiveModel::new(id.to_string(), self.name.clone(), "lmstudio");
                    entry.live = Some(LivePhase {
                        state: "idle".to_string(),
                        ..Default::default()
                    });
                    active.push(entry);
                }
                return (true, active);
            }
        }

        (false, Vec::new())
    }
}

pub struct MlxLmAdapter {
    pub name: String,
    pub url: String,
    timeout: Duration,
}

impl MlxLmAdapter {
    pub fn new(url: String, name: String, timeout_s: f64) -> Self {
        Self {
            name,
            url: url.trim_end_matches('/').to_string(),
            timeout: Duration::from_secs_f64(timeout_s.max(0.1)),
        }
    }

    pub async fn probe(&self, client: &Client) -> (bool, Vec<ActiveModel>) {
        let Some(v1) = get_json(client, &format!("{}/v1/models", self.url), self.timeout).await
        else {
            return (false, Vec::new());
        };
        let Some(arr) = v1.get("data").and_then(|v| v.as_array()) else {
            return (true, Vec::new());
        };
        let mut active = Vec::new();
        for m in arr {
            let Some(id) = m.get("id").and_then(|v| v.as_str()) else {
                continue;
            };
            let ctx = m
                .get("context_length")
                .or_else(|| m.get("max_model_len"))
                .and_then(|v| v.as_i64());
            let mut entry = ActiveModel::new(id.to_string(), self.name.clone(), "mlx_lm");
            entry.context = ctx;
            entry.live = Some(LivePhase {
                state: "idle".to_string(),
                kv_capacity: ctx,
                ..Default::default()
            });
            active.push(entry);
        }
        (true, active)
    }
}

async fn get_json(client: &Client, url: &str, timeout: Duration) -> Option<Value> {
    let resp = client.get(url).timeout(timeout).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    resp.json::<Value>().await.ok()
}
