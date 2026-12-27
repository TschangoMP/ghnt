//! Async vLLM / SGLang RuntimeAdapter with zero-regex Prometheus exposition parser.

use crate::models::{ActiveModel, LivePhase, ModelTotals};
use reqwest::Client;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub struct VllmAdapter {
    pub name: String,
    pub url: String,
    timeout: Duration,
    prev_totals: Mutex<HashMap<String, (Instant, i64, i64)>>,
}

pub struct PromSample {
    pub name: String,
    pub model_name: Option<String>,
    pub value: f64,
}

pub fn parse_prometheus_text(text: &str) -> Vec<PromSample> {
    let mut out = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (metric_part, rest) = match line.find(|c: char| c.is_whitespace()) {
            Some(idx) => (&line[..idx], line[idx..].trim()),
            None => continue,
        };
        let val_str = rest.split_whitespace().next().unwrap_or("");
        let Ok(value) = val_str.parse::<f64>() else {
            continue;
        };
        if !value.is_finite() {
            continue;
        }

        let (name, model_name) = if let Some(lb) = metric_part.find('{') {
            let rb = metric_part.rfind('}').unwrap_or(metric_part.len());
            let labels = &metric_part[lb + 1..rb];
            let mn = extract_label(labels, "model_name");
            (metric_part[..lb].to_string(), mn)
        } else {
            (metric_part.to_string(), None)
        };
        out.push(PromSample {
            name,
            model_name,
            value,
        });
    }
    out
}

fn extract_label(labels: &str, key: &str) -> Option<String> {
    let needle = format!("{key}=\"");
    let start = labels.find(&needle)? + needle.len();
    let tail = &labels[start..];
    let mut out = String::new();
    let mut chars = tail.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(next) = chars.next() {
                out.push(next);
            }
        } else if c == '"' {
            return Some(out);
        } else {
            out.push(c);
        }
    }
    None
}

fn sum_metric(samples: &[PromSample], names: &[&str], model: &str) -> Option<f64> {
    let mut found = false;
    let mut sum = 0.0;
    for s in samples {
        if !names.contains(&s.name.as_str()) {
            continue;
        }
        if let Some(ref mn) = s.model_name {
            if mn != model {
                continue;
            }
        }
        sum += s.value;
        found = true;
    }
    if found {
        Some(sum)
    } else {
        None
    }
}

impl VllmAdapter {
    pub fn new(url: String, name: String, timeout_s: f64) -> Self {
        Self {
            name,
            url: url.trim_end_matches('/').to_string(),
            timeout: Duration::from_secs_f64(timeout_s.max(0.1)),
            prev_totals: Mutex::new(HashMap::new()),
        }
    }

    pub async fn probe(&self, client: &Client) -> (bool, Vec<ActiveModel>) {
        let now = Instant::now();
        let models_fut = async {
            let r = client
                .get(format!("{}/v1/models", self.url))
                .timeout(self.timeout)
                .send()
                .await
                .ok()?;
            if !r.status().is_success() {
                return None;
            }
            r.json::<Value>().await.ok()
        };
        let metrics_fut = async {
            let r = client
                .get(format!("{}/metrics", self.url))
                .timeout(self.timeout)
                .send()
                .await
                .ok()?;
            if !r.status().is_success() {
                return None;
            }
            r.text().await.ok()
        };

        let (models_resp, metrics_txt) = tokio::join!(models_fut, metrics_fut);
        if models_resp.is_none() && metrics_txt.is_none() {
            return (false, Vec::new());
        }

        let samples = metrics_txt
            .as_deref()
            .map(parse_prometheus_text)
            .unwrap_or_default();
        let engine = if samples.iter().any(|s| s.name.starts_with("sglang:")) {
            "sglang"
        } else {
            "vllm"
        };

        let mut model_rows: Vec<(String, Option<i64>)> = Vec::new();
        if let Some(arr) = models_resp
            .as_ref()
            .and_then(|v| v.get("data"))
            .and_then(|v| v.as_array())
        {
            for m in arr {
                if let Some(id) = m.get("id").and_then(|v| v.as_str()) {
                    let max_len = m.get("max_model_len").and_then(|v| v.as_i64());
                    model_rows.push((id.to_string(), max_len));
                }
            }
        }
        if model_rows.is_empty() {
            let mut seen = HashSet::new();
            for s in &samples {
                if let Some(ref mn) = s.model_name {
                    if seen.insert(mn.clone()) {
                        model_rows.push((mn.clone(), None));
                    }
                }
            }
        }

        let prev = self.prev_totals.lock().unwrap().clone();
        let mut new_totals = HashMap::new();
        let mut active = Vec::new();

        for (model_id, max_len) in model_rows {
            let running = sum_metric(
                &samples,
                &["vllm:num_requests_running", "sglang:num_running_reqs"],
                &model_id,
            );
            let waiting = sum_metric(
                &samples,
                &["vllm:num_requests_waiting", "sglang:num_queue_reqs"],
                &model_id,
            );
            let kv_pct = sum_metric(
                &samples,
                &[
                    "vllm:gpu_cache_usage_perc",
                    "vllm:kv_cache_usage_perc",
                    "sglang:token_usage",
                ],
                &model_id,
            );
            let prompt_tok = sum_metric(&samples, &["vllm:prompt_tokens_total"], &model_id)
                .unwrap_or(0.0)
                .round() as i64;
            let gen_tok = sum_metric(&samples, &["vllm:generation_tokens_total"], &model_id)
                .unwrap_or(0.0)
                .round() as i64;
            let cache_hits = sum_metric(
                &samples,
                &[
                    "vllm:prefix_cache_hits_total",
                    "vllm:gpu_prefix_cache_hits_total",
                ],
                &model_id,
            );
            let cache_queries = sum_metric(
                &samples,
                &[
                    "vllm:prefix_cache_queries_total",
                    "vllm:gpu_prefix_cache_queries_total",
                ],
                &model_id,
            );
            let cache_hit_pct = match (cache_hits, cache_queries) {
                (Some(h), Some(q)) if q > 0.0 => Some(((h / q) * 1000.0).round() / 10.0),
                _ => None,
            };

            let mut live_tps = 0.0;
            let mut delta_w = 0i64;
            let mut delta_p = 0i64;
            if let Some(&(p_now, p_w, p_p)) = prev.get(&model_id) {
                let dt_s = now.saturating_duration_since(p_now).as_secs_f64();
                if dt_s > 0.0 && gen_tok >= p_w && prompt_tok >= p_p {
                    delta_w = gen_tok - p_w;
                    delta_p = prompt_tok - p_p;
                    live_tps = ((delta_w as f64 / dt_s) * 10.0).round() / 10.0;
                }
            }
            new_totals.insert(model_id.clone(), (now, gen_tok, prompt_tok));

            let active_slots = running.unwrap_or(0.0).round() as i64;
            let queue_depth = waiting.unwrap_or(0.0).round() as i64;
            let is_busy = active_slots > 0 || delta_w > 0;
            let kv_used = kv_pct.map(|p| (p * 1000.0).round() as i64).unwrap_or(0);
            let kv_cap = if kv_pct.is_some() {
                Some(1000)
            } else {
                max_len
            };

            let mut entry = ActiveModel::new(model_id, self.name.clone(), engine);
            entry.context = max_len;
            entry.active_slots = active_slots;
            entry.total_slots = if is_busy { active_slots.max(1) } else { 0 };
            entry.queue_depth = queue_depth;
            entry.live_tok_s = live_tps;
            entry.live_write_tps = live_tps;
            entry.delta_written = delta_w;
            entry.delta_prompt = delta_p;
            entry.live = Some(LivePhase {
                state: if is_busy { "generating" } else { "idle" }.to_string(),
                phase: if is_busy {
                    Some("generating".to_string())
                } else {
                    None
                },
                tok_s: live_tps,
                kv_used,
                kv_capacity: kv_cap,
                ..Default::default()
            });
            entry.totals = ModelTotals {
                prompt: prompt_tok,
                reused: cache_hits.unwrap_or(0.0).round() as i64,
                written: gen_tok,
                cache_hit_pct,
                ..Default::default()
            };
            active.push(entry);
        }

        *self.prev_totals.lock().unwrap() = new_totals;
        (true, active)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_vllm_and_sglang_prometheus_metrics() {
        let prom = r#"
# HELP vllm:num_requests_running Running
vllm:num_requests_running{model_name="qwen/qwen3-32b"} 3
vllm:gpu_cache_usage_perc{model_name="qwen/qwen3-32b"} 0.65
vllm:prefix_cache_hits_total{model_name="qwen/qwen3-32b"} 8000
vllm:prefix_cache_queries_total{model_name="qwen/qwen3-32b"} 10000
"#;
        let samples = parse_prometheus_text(prom);
        assert_eq!(samples.len(), 4);
        assert_eq!(
            sum_metric(&samples, &["vllm:num_requests_running"], "qwen/qwen3-32b"),
            Some(3.0)
        );
        assert_eq!(
            sum_metric(&samples, &["vllm:gpu_cache_usage_perc"], "qwen/qwen3-32b"),
            Some(0.65)
        );
    }
}
