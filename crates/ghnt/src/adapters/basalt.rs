//! Async Basalt / Strata router adapter (preserves MoE VRAM/RAM breakdown and multi-GPU telemetry).

use crate::models::{
    ActiveModel, GpuTelemetry, HardwareSnapshot, LivePhase, ModelTotals, VramParts,
};
use reqwest::Client;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub struct BasaltAdapter {
    pub name: String,
    pub url: String,
    timeout: Duration,
    prev_totals: Mutex<HashMap<String, (Instant, i64, i64)>>,
}

impl BasaltAdapter {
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
        let mut new_totals = HashMap::new();
        let mut active = Vec::new();

        if let Some(health) = get_json(client, &format!("{}/health", self.url), self.timeout).await
        {
            if let Some(models) = health.get("models").and_then(|v| v.as_object()) {
                let mut keys: Vec<&String> = models.keys().collect();
                keys.sort();
                for mid in keys {
                    let Some(meta) = models.get(mid).and_then(|v| v.as_object()) else {
                        continue;
                    };
                    let state = meta
                        .get("state")
                        .and_then(|v| v.as_str())
                        .unwrap_or("unknown");
                    if state != "loaded" && state != "loading" {
                        continue;
                    }
                    let engine = meta
                        .get("engine")
                        .and_then(|v| v.as_str())
                        .unwrap_or("basalt");
                    let mut entry = ActiveModel::new(mid.clone(), self.name.clone(), engine);
                    entry.state = state.to_string();

                    if let Some(port) = meta.get("port").and_then(|v| v.as_u64()) {
                        if port > 0 {
                            let metrics_url = same_host_port(&self.url, port as u16, "/metrics");
                            if let Some(d) = get_json(client, &metrics_url, self.timeout).await {
                                let prev = self.prev_totals.lock().unwrap();
                                populate_basalt(&mut entry, &d, now, &prev, &mut new_totals);
                            }
                        }
                    }
                    active.push(entry);
                }
                *self.prev_totals.lock().unwrap() = new_totals;
                return (true, active);
            }
        }

        // Direct single-instance Basalt engine exposing /metrics
        if let Some(direct) = get_json(client, &format!("{}/metrics", self.url), self.timeout).await
        {
            if let Some(eng) = direct.get("engine").and_then(|v| v.as_object()) {
                let mid = eng
                    .get("model")
                    .or_else(|| eng.get("name"))
                    .and_then(|v| v.as_str())
                    .unwrap_or(&self.name)
                    .to_string();
                let mut entry = ActiveModel::new(mid, self.name.clone(), "basalt");
                {
                    let prev = self.prev_totals.lock().unwrap();
                    populate_basalt(&mut entry, &direct, now, &prev, &mut new_totals);
                }
                *self.prev_totals.lock().unwrap() = new_totals;
                return (true, vec![entry]);
            }
        }

        (false, Vec::new())
    }
}

async fn get_json(client: &Client, url: &str, timeout: Duration) -> Option<Value> {
    let resp = client.get(url).timeout(timeout).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    resp.json::<Value>().await.ok()
}

fn same_host_port(base_url: &str, port: u16, path: &str) -> String {
    if let Ok(parsed) = reqwest::Url::parse(base_url) {
        let scheme = parsed.scheme();
        let host = parsed.host_str().unwrap_or("127.0.0.1");
        return format!("{scheme}://{host}:{port}{path}");
    }
    format!("http://127.0.0.1:{port}{path}")
}

fn oi(v: Option<&Value>) -> Option<i64> {
    v.and_then(|x| x.as_i64().or_else(|| x.as_f64().map(|f| f.round() as i64)))
}

fn of(v: Option<&Value>) -> Option<f64> {
    v.and_then(|x| x.as_f64().or_else(|| x.as_i64().map(|i| i as f64)))
}

fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

fn populate_basalt(
    entry: &mut ActiveModel,
    d: &Value,
    now: Instant,
    prev_totals: &HashMap<String, (Instant, i64, i64)>,
    new_totals: &mut HashMap<String, (Instant, i64, i64)>,
) {
    let eng = d.get("engine");
    let live = d.get("live");
    let slots = live.and_then(|l| l.get("slots"));
    let tot = d.get("totals");
    let conv = d.get("conversation");
    let best = d.get("best");
    let hw = d.get("hardware");

    let written = oi(tot.and_then(|t| t.get("written"))).unwrap_or(0);
    let prompt = oi(tot.and_then(|t| t.get("prompt"))).unwrap_or(0);
    let reused = oi(tot.and_then(|t| t.get("reused"))).unwrap_or(0);
    let reqs = oi(tot.and_then(|t| t.get("requests"))).unwrap_or(0);
    let prompt_ms = of(tot.and_then(|t| t.get("prompt_ms"))).unwrap_or(0.0);
    let decode_ms = of(tot.and_then(|t| t.get("decode_ms"))).unwrap_or(0.0);
    let fresh_prompt = (prompt - reused).max(0);

    entry.version = eng
        .and_then(|e| e.get("version"))
        .and_then(|v| v.as_str())
        .or_else(|| eng.and_then(|e| e.get("engine")).and_then(|v| v.as_str()))
        .or_else(|| {
            d.get("build")
                .and_then(|b| b.get("version"))
                .and_then(|v| v.as_str())
        })
        .unwrap_or("")
        .to_string();
    entry.commit = eng
        .and_then(|e| e.get("commit"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    entry.quant = eng
        .and_then(|e| e.get("quant"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    entry.kv = eng
        .and_then(|e| e.get("kv"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    entry.context = oi(eng.and_then(|e| e.get("context")));
    entry.started = oi(d.get("started"));
    entry.expert_slots = oi(eng.and_then(|e| e.get("expert_slots")));
    entry.expert_total = oi(eng.and_then(|e| e.get("expert_total")));
    entry.ram_experts_mib = oi(eng.and_then(|e| e.get("ram_experts_mib")));
    entry.active_slots = oi(slots.and_then(|s| s.get("active"))).unwrap_or(0);
    entry.total_slots = oi(slots.and_then(|s| s.get("total"))).unwrap_or(0);
    entry.queue_depth = oi(slots
        .and_then(|s| s.get("queue_depth"))
        .or_else(|| live.and_then(|l| l.get("queued"))))
    .unwrap_or(0);
    entry.live_tok_s = of(live.and_then(|l| l.get("tok_s")))
        .map(round1)
        .unwrap_or(0.0);

    let live_kv = live.and_then(|l| l.get("kv"));
    entry.live = Some(LivePhase {
        state: live
            .and_then(|l| l.get("state"))
            .and_then(|v| v.as_str())
            .unwrap_or("idle")
            .to_string(),
        phase: live
            .and_then(|l| l.get("phase"))
            .and_then(|v| v.as_str())
            .map(str::to_string),
        prompt_tokens: oi(live.and_then(|l| l.get("prompt_tokens"))),
        generated: oi(live.and_then(|l| l.get("generated"))),
        elapsed_s: of(live.and_then(|l| l.get("elapsed_s"))).map(|v| (v * 100.0).round() / 100.0),
        tok_s: entry.live_tok_s,
        prefill_tok_s_mean: of(live.and_then(|l| l.get("prefill_tok_s_mean"))).map(round1),
        kv_used: oi(live_kv.and_then(|k| k.get("used_tokens"))).unwrap_or(0),
        kv_capacity: oi(live_kv.and_then(|k| k.get("capacity_tokens"))),
    });

    if let Some(b) = best {
        entry.best = Some(serde_json::json!({
            "decode_tps": of(b.get("decode").and_then(|x| x.get("tok_s"))).map(round1),
            "prefill_tps": of(b.get("prefill").and_then(|x| x.get("tok_s"))).map(round1),
        }));
    }

    if let Some(reqs_list) = d.get("requests").and_then(|v| v.as_array()) {
        if let Some(last_r) = reqs_list.last() {
            let lr_pt = oi(last_r.get("prompt_tokens")).unwrap_or(0);
            let lr_ru = oi(last_r.get("reused")).unwrap_or(0);
            let lr_fresh = (lr_pt - lr_ru).max(0);
            let lr_pms = of(last_r.get("prompt_ms")).unwrap_or(0.0);
            let lr_pre = if lr_fresh >= 64 && lr_pms > 0.0 {
                Some(round1(lr_fresh as f64 / (lr_pms / 1000.0)))
            } else {
                None
            };
            entry.last_req = Some(serde_json::json!({
                "decode_tok_s": of(last_r.get("decode_tok_s")).map(round1),
                "ttft_s": of(last_r.get("ttft_s")).map(|v| (v * 100.0).round() / 100.0),
                "prompt_tokens": lr_pt,
                "reused": lr_ru,
                "prompt_ms": if lr_pms > 0.0 { Some(round1(lr_pms)) } else { None },
                "prefill_tok_s": lr_pre,
                "output_tokens": oi(last_r.get("output_tokens")).unwrap_or(0),
                "hit_rate": of(last_r.get("hit_rate")).map(|v| (v * 1000.0).round() / 1000.0),
                "pcie_share": of(last_r.get("pcie_share")).map(|v| (v * 1000.0).round() / 1000.0),
                "finish": last_r.get("finish").and_then(|v| v.as_str()).unwrap_or("unlogged"),
                "time": oi(last_r.get("time")),
            }));
        }
        for r in reqs_list.iter().rev() {
            let r_pt = oi(r.get("prompt_tokens")).unwrap_or(0);
            let r_ru = oi(r.get("reused")).unwrap_or(0);
            let r_fresh = r_pt - r_ru;
            let r_pms = of(r.get("prompt_ms")).unwrap_or(0.0);
            if r_fresh >= 64 && r_pms > 0.0 {
                entry.last_prefill = Some(serde_json::json!({
                    "tok_s": round1(r_fresh as f64 / (r_pms / 1000.0)),
                    "read_tokens": r_fresh,
                    "prompt_ms": round1(r_pms),
                    "time": oi(r.get("time")),
                }));
                break;
            }
        }
    }

    if let Some(h) = hw {
        let mut hsnap = HardwareSnapshot {
            cpu: of(h.get("cpu")).map(round1),
            ram_used: oi(h.get("ram_used")),
            ram_total: oi(h.get("ram_total")),
            ..Default::default()
        };
        if let Some(gpus_arr) = h.get("gpus").and_then(|v| v.as_array()) {
            for (idx, g) in gpus_arr.iter().enumerate() {
                let vp = g.get("vram_parts").map(|v| VramParts {
                    experts: oi(v.get("experts")).unwrap_or(0),
                    kv: oi(v.get("kv")).unwrap_or(0),
                    other: oi(v.get("other")).unwrap_or(0),
                });
                hsnap.gpus.push(GpuTelemetry {
                    index: idx as u32,
                    name: g
                        .get("name")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string(),
                    util: oi(g.get("util")),
                    temp: oi(g.get("temp")),
                    power: of(g.get("power")).map(round1),
                    power_limit: of(g.get("power_limit")).map(|v| v.round()),
                    sm_clock: oi(g.get("sm_clock")),
                    vram_used: oi(g.get("mem_used")),
                    vram_total: oi(g.get("mem_total")),
                    vram_parts: vp,
                    pcie_rx_mb: of(g.get("pcie_rx_mb")).map(round1),
                    pcie_tx_mb: of(g.get("pcie_tx_mb")).map(round1),
                });
            }
            hsnap.sync_primary_gpu_fields();
        }
        entry.hardware = Some(hsnap);
    }

    entry.parked_convs = oi(conv.and_then(|c| c.get("parked")));
    entry.parked_bytes = oi(conv.and_then(|c| c.get("bytes")));
    entry.restored_convs = oi(conv.and_then(|c| c.get("restored")));
    entry.totals = ModelTotals {
        requests: reqs,
        prompt,
        reused,
        written,
        prompt_ms: round1(prompt_ms),
        decode_ms: round1(decode_ms),
        mean_decode_tps: if decode_ms > 0.0 && written > 0 {
            Some(round1(written as f64 / (decode_ms / 1000.0)))
        } else {
            None
        },
        mean_prefill_tps: if prompt_ms > 0.0 && fresh_prompt > 0 {
            Some(round1(fresh_prompt as f64 / (prompt_ms / 1000.0)))
        } else {
            None
        },
        cache_hit_pct: if prompt > 0 {
            Some(round1((reused as f64 / prompt as f64) * 100.0))
        } else {
            None
        },
    };

    if let Some(&(p_now, p_w, p_p)) = prev_totals.get(&entry.model) {
        let dt_s = now.saturating_duration_since(p_now).as_secs_f64();
        if dt_s > 0.0 && written >= p_w && prompt >= p_p {
            entry.delta_written = written - p_w;
            entry.delta_prompt = prompt - p_p;
            entry.live_write_tps = round1(entry.delta_written as f64 / dt_s);
        }
    }
    new_totals.insert(entry.model.clone(), (now, written, prompt));
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn run_populate(d: serde_json::Value) -> ActiveModel {
        let mut entry = ActiveModel::new("test-model", "basalt", "basalt");
        let now = Instant::now();
        let prev = HashMap::new();
        let mut new_totals = HashMap::new();
        populate_basalt(&mut entry, &d, now, &prev, &mut new_totals);
        entry
    }

    #[test]
    fn version_fallback_uses_engine_engine_for_v012_shape() {
        // Basalt v0.12 exposes the version under `engine.engine` instead of `engine.version`.
        let d = json!({
            "engine": {
                "engine": "0.12.0",
                "model": "test-model"
            }
        });
        let entry = run_populate(d);
        assert_eq!(entry.version, "0.12.0");
    }

    #[test]
    fn version_fallback_preserves_legacy_engine_version_precedence() {
        // Legacy `engine.version` must take precedence over `engine.engine`.
        let d = json!({
            "engine": {
                "version": "1.5.0",
                "engine": "0.12.0",
                "model": "test-model"
            }
        });
        let entry = run_populate(d);
        assert_eq!(entry.version, "1.5.0");
    }

    #[test]
    fn version_fallback_uses_top_level_build_version() {
        // When neither `engine.version` nor `engine.engine` exists, fall back to top-level `build.version`.
        let d = json!({
            "build": {
                "version": "2.3.1"
            },
            "engine": {
                "model": "test-model"
            }
        });
        let entry = run_populate(d);
        assert_eq!(entry.version, "2.3.1");
    }

    #[test]
    fn version_fallback_defaults_to_empty_string() {
        // When no version field exists anywhere, default to empty string.
        let d = json!({
            "engine": {
                "model": "test-model"
            }
        });
        let entry = run_populate(d);
        assert_eq!(entry.version, "");
    }
}
