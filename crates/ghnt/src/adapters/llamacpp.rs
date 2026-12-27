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
}

impl LlamaCppAdapter {
    pub fn new(url: String, name: String, timeout_s: f64, probe_slots: bool) -> Self {
        Self {
            name,
            url: url.trim_end_matches('/').to_string(),
            timeout: Duration::from_secs_f64(timeout_s.max(0.1)),
            probe_slots,
        }
    }

    pub async fn probe(&self, client: &Client) -> (bool, Vec<ActiveModel>) {
        let mut resp = get_json(client, &format!("{}/models", self.url), self.timeout).await;
        if resp.is_none() {
            resp = get_json(client, &format!("{}/v1/models", self.url), self.timeout).await;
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

        if self.probe_slots {
            if let Some(slots) = get_json(client, &format!("{}/slots", self.url), self.timeout)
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
            let ctx = m
                .get("meta")
                .and_then(|mt| mt.get("n_ctx_train"))
                .and_then(|v| v.as_i64())
                .or(kv_cap);
            let mut entry = ActiveModel::new(id, self.name.clone(), "llama.cpp");
            entry.state = st;
            entry.context = ctx;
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

async fn get_json(client: &Client, url: &str, timeout: Duration) -> Option<Value> {
    let resp = client.get(url).timeout(timeout).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    resp.json::<Value>().await.ok()
}
