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
            // Ollama `/api/ps` exposes no server version; `parameter_size` is model
            // footprint metadata, not an engine version, so keep `version` empty and
            // record the parameter count / on-disk size in dedicated fields.
            let param_size_str = details
                .and_then(|d| d.get("parameter_size"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let (params_total, params_active) = parse_parameter_size(param_size_str);
            entry.params_total = params_total;
            entry.params_active = params_active;
            entry.model_size_bytes = if size_total > 0 {
                Some(size_total)
            } else {
                None
            };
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

/// Parse an Ollama `parameter_size` string into `(params_total, params_active)`.
/// Handles plain sizes (`"32B"`, `"1.5B"`) and MoE total-active forms (`"35B-A3B"`).
fn parse_parameter_size(raw: &str) -> (Option<i64>, Option<i64>) {
    fn parse_b(tok: &str) -> Option<i64> {
        let trimmed = tok.trim();
        // Strip optional "A" prefix for "active" params (e.g. "A3B" in "35B-A3B")
        let stripped = trimmed.strip_prefix(['A', 'a']).unwrap_or(trimmed).trim();
        let (num_str, multiplier) = if let Some(s) = stripped.strip_suffix(['B', 'b']) {
            (s, 1_000_000_000.0)
        } else if let Some(s) = stripped.strip_suffix(['M', 'm']) {
            (s, 1_000_000.0)
        } else {
            // Bare numbers are interpreted as billions, matching prior behavior.
            (stripped, 1_000_000_000.0)
        };
        let num: f64 = num_str.parse().ok()?;
        if !num.is_finite() || num <= 0.0 {
            return None;
        }
        Some((num * multiplier).round() as i64)
    }
    let s = raw.trim();
    if s.is_empty() {
        return (None, None);
    }
    match s.split_once('-') {
        Some((total, active)) => (parse_b(total), parse_b(active)),
        None => (parse_b(s), None),
    }
}

#[cfg(test)]
mod tests {
    use super::parse_parameter_size;

    #[test]
    fn parses_parameter_size_total_and_moe_active() {
        assert_eq!(parse_parameter_size("32B"), (Some(32_000_000_000), None));
        assert_eq!(parse_parameter_size("1.5B"), (Some(1_500_000_000), None));
        assert_eq!(
            parse_parameter_size("35B-A3B"),
            (Some(35_000_000_000), Some(3_000_000_000))
        );
        assert_eq!(parse_parameter_size(""), (None, None));
        assert_eq!(parse_parameter_size("unknown"), (None, None));
        assert_eq!(parse_parameter_size("596M"), (Some(596_000_000), None));
        assert_eq!(
            parse_parameter_size("8.2B-A1.5B"),
            (Some(8_200_000_000), Some(1_500_000_000))
        );
    }
}
