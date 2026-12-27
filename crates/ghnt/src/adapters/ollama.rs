//! Async Ollama RuntimeAdapter (polls `/api/ps` strictly read-only).

use crate::models::{ActiveModel, LivePhase};
use reqwest::Client;
use serde_json::Value;
use std::time::Duration;

pub struct OllamaAdapter {
    pub name: String,
    pub url: String,
    timeout: Duration,
}

impl OllamaAdapter {
    pub fn new(url: String, name: String, timeout_s: f64) -> Self {
        Self {
            name,
            url: url.trim_end_matches('/').to_string(),
            timeout: Duration::from_secs_f64(timeout_s.max(0.1)),
        }
    }

    pub async fn probe(&self, client: &Client) -> (bool, Vec<ActiveModel>) {
        let Ok(resp) = client
            .get(format!("{}/api/ps", self.url))
            .timeout(self.timeout)
            .send()
            .await
        else {
            return (false, Vec::new());
        };
        if !resp.status().is_success() {
            return (false, Vec::new());
        }
        let Ok(data) = resp.json::<Value>().await else {
            return (false, Vec::new());
        };
        let Some(models) = data.get("models").and_then(|v| v.as_array()) else {
            return (false, Vec::new());
        };

        let mut active = Vec::new();
        for item in models {
            let model_id = item
                .get("name")
                .or_else(|| item.get("model"))
                .and_then(|v| v.as_str())
                .unwrap_or("unknown")
                .to_string();
            let details = item.get("details");
            let size_total = item.get("size").and_then(|v| v.as_i64()).unwrap_or(0);
            let size_vram = item.get("size_vram").and_then(|v| v.as_i64()).unwrap_or(0);
            let ram_offload = (size_total - size_vram).max(0);
            let ctx = item.get("context_length").and_then(|v| v.as_i64());

            let mut entry = ActiveModel::new(model_id, self.name.clone(), "ollama");
            entry.version = details
                .and_then(|d| d.get("parameter_size"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            entry.quant = details
                .and_then(|d| d.get("quantization_level"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            entry.context = ctx;
            entry.ram_experts_mib = if ram_offload > 0 {
                Some((ram_offload as f64 / (1024.0 * 1024.0)).round() as i64)
            } else {
                None
            };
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
