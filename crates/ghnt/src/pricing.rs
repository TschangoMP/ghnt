//! Bundled offline reference cloud pricing catalog + optional `ghnt prices sync` local cache.
//!
//! Resolution precedence:
//! 1. Explicit `[cost.models.*]` or `cost_model_path` in `ghnt.toml`
//! 2. Synced user-local catalog (`~/.config/ghnt/prices.json`, default source: MIT `models.dev`)
//! 3. Built-in offline fallback rules (`BUILTIN_RULES`, zero network required)

use crate::config::expand_tilde;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const BUNDLED_SNAPSHOT_DATE: &str = "2026-04-01-bundled";
pub const MODELS_DEV_URL: &str = "https://models.dev/api.json";
pub const LITELLM_PRICES_URL: &str =
    "https://raw.githubusercontent.com/BerriAI/litellm/main/model_prices_and_context_window.json";
pub const OPENROUTER_MODELS_URL: &str = "https://openrouter.ai/api/v1/models";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PriceSource {
    ModelsDev,
    LiteLlm,
    OpenRouter,
}

impl PriceSource {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "models.dev" | "modelsdev" | "models-dev" => Ok(Self::ModelsDev),
            "litellm" => Ok(Self::LiteLlm),
            "openrouter" => Ok(Self::OpenRouter),
            other => Err(format!(
                "unknown pricing source {other:?} (expected: models.dev, litellm, openrouter)"
            )),
        }
    }

    pub fn name(&self) -> &'static str {
        match self {
            Self::ModelsDev => "models.dev",
            Self::LiteLlm => "litellm",
            Self::OpenRouter => "openrouter",
        }
    }

    pub fn license(&self) -> &'static str {
        match self {
            Self::ModelsDev => "MIT",
            Self::LiteLlm => "MIT",
            Self::OpenRouter => "user-local fetch (not redistributed)",
        }
    }

    pub fn url(&self) -> &'static str {
        match self {
            Self::ModelsDev => MODELS_DEV_URL,
            Self::LiteLlm => LITELLM_PRICES_URL,
            Self::OpenRouter => OPENROUTER_MODELS_URL,
        }
    }
}

pub fn default_prices_path() -> PathBuf {
    if let Ok(ov) = env::var("GHNT_PRICES_FILE") {
        if !ov.trim().is_empty() {
            return expand_tilde(ov.trim());
        }
    }
    let base = env::var("XDG_CONFIG_HOME")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(|s| expand_tilde(s.trim()))
        .unwrap_or_else(|| expand_tilde("~/.config"));
    base.join("ghnt").join("prices.json")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelPrice {
    #[serde(alias = "openrouter")]
    pub reference: String,
    #[serde(rename = "in")]
    pub input_per_1m: f64,
    pub cached: f64,
    pub cached_fallback: bool,
    pub out: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DbPriceOverride {
    #[serde(default)]
    pub alias_key: String,
    pub price: ModelPrice,
    pub updated_ts: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PriceMatchSource {
    Override,
    Config,
    Synced,
    Bundled,
    Unmapped,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CatalogPriceEntry {
    pub id: String,
    pub reference: String,
    #[serde(rename = "in")]
    pub input_per_1m: f64,
    pub cached: f64,
    pub cached_fallback: bool,
    pub out: f64,
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PriceCatalog {
    pub source: String,
    pub license: String,
    pub synced_at: String,
    pub models: BTreeMap<String, ModelPrice>,
}

struct BuiltinRule {
    needles: &'static [&'static str],
    reference: &'static str,
    input_per_1m: f64,
    cached_per_1m: f64,
    output_per_1m: f64,
}

/// Curated offline fallback USD/1M token reference rates for popular local & hybrid models.
const BUILTIN_RULES: &[BuiltinRule] = &[
    BuiltinRule {
        needles: &["qwen3-coder", "qwen3_coder"],
        reference: "qwen/qwen3-coder",
        input_per_1m: 0.20,
        cached_per_1m: 0.05,
        output_per_1m: 0.80,
    },
    BuiltinRule {
        needles: &["qwen4-35b", "qwen3.6", "qwen3-32b", "qwen3:32b"],
        reference: "qwen/qwen3-32b",
        input_per_1m: 0.10,
        cached_per_1m: 0.025,
        output_per_1m: 0.30,
    },
    BuiltinRule {
        needles: &["qwen3-235b", "qwen3:235b"],
        reference: "qwen/qwen3-235b-a22b",
        input_per_1m: 0.18,
        cached_per_1m: 0.045,
        output_per_1m: 0.54,
    },
    BuiltinRule {
        needles: &["qwen2.5-coder-32b", "qwen2.5-coder:32b"],
        reference: "qwen/qwen-2.5-coder-32b-instruct",
        input_per_1m: 0.07,
        cached_per_1m: 0.07,
        output_per_1m: 0.16,
    },
    BuiltinRule {
        needles: &["mistral-5-nano", "mistral-medium", "devstral"],
        reference: "mistralai/mistral-medium",
        input_per_1m: 0.40,
        cached_per_1m: 0.10,
        output_per_1m: 2.00,
    },
    BuiltinRule {
        needles: &["mistral-small", "ministral"],
        reference: "mistralai/mistral-small-3.1-24b-instruct",
        input_per_1m: 0.10,
        cached_per_1m: 0.025,
        output_per_1m: 0.30,
    },
    BuiltinRule {
        needles: &["llama-3.3-70b", "llama3.3:70b", "llama3.3-70b"],
        reference: "meta-llama/llama-3.3-70b-instruct",
        input_per_1m: 0.12,
        cached_per_1m: 0.06,
        output_per_1m: 0.30,
    },
    BuiltinRule {
        needles: &["llama-3.1-8b", "llama3.1:8b", "llama3:8b"],
        reference: "meta-llama/llama-3.1-8b-instruct",
        input_per_1m: 0.02,
        cached_per_1m: 0.02,
        output_per_1m: 0.05,
    },
    BuiltinRule {
        needles: &["deepseek-r1", "deepseek_r1"],
        reference: "deepseek/deepseek-r1",
        input_per_1m: 0.55,
        cached_per_1m: 0.14,
        output_per_1m: 2.19,
    },
    BuiltinRule {
        needles: &["deepseek-v3", "deepseek-chat"],
        reference: "deepseek/deepseek-chat-v3",
        input_per_1m: 0.27,
        cached_per_1m: 0.07,
        output_per_1m: 1.10,
    },
    BuiltinRule {
        needles: &["gemma-4-26b", "gemma-3-27b", "gemma3:27b"],
        reference: "google/gemma-3-27b-it",
        input_per_1m: 0.10,
        cached_per_1m: 0.025,
        output_per_1m: 0.20,
    },
    BuiltinRule {
        needles: &["gemma-4-12b", "gemma-3-12b", "gemma3:12b"],
        reference: "google/gemma-3-12b-it",
        input_per_1m: 0.05,
        cached_per_1m: 0.015,
        output_per_1m: 0.10,
    },
    BuiltinRule {
        needles: &["gpt-oss-120b"],
        reference: "openai/gpt-oss-120b",
        input_per_1m: 0.15,
        cached_per_1m: 0.075,
        output_per_1m: 0.60,
    },
    BuiltinRule {
        needles: &["gpt-oss-20b"],
        reference: "openai/gpt-oss-20b",
        input_per_1m: 0.05,
        cached_per_1m: 0.025,
        output_per_1m: 0.20,
    },
    BuiltinRule {
        needles: &[
            "claude-sonnet-5",
            "claude-sonnet-4",
            "claude-3.7-sonnet",
            "claude-3-5-sonnet",
        ],
        reference: "anthropic/claude-sonnet",
        input_per_1m: 3.00,
        cached_per_1m: 0.30,
        output_per_1m: 15.00,
    },
    BuiltinRule {
        needles: &["claude-opus-5", "claude-opus-4"],
        reference: "anthropic/claude-opus",
        input_per_1m: 15.00,
        cached_per_1m: 1.50,
        output_per_1m: 75.00,
    },
    BuiltinRule {
        needles: &["claude-haiku-5", "claude-haiku-4", "claude-3-5-haiku"],
        reference: "anthropic/claude-haiku",
        input_per_1m: 0.80,
        cached_per_1m: 0.08,
        output_per_1m: 4.00,
    },
    BuiltinRule {
        needles: &["gpt-5-codex", "gpt-5"],
        reference: "openai/gpt-5",
        input_per_1m: 1.25,
        cached_per_1m: 0.125,
        output_per_1m: 10.00,
    },
];

fn normalize_model_key(raw: &str) -> String {
    let low = raw.trim().to_ascii_lowercase();
    let short = low.rsplit('/').next().unwrap_or(&low);
    let mut s = short
        .strip_suffix(".gguf")
        .unwrap_or(short)
        .replace([':', '_'], "-");
    const SUFFIXES: &[&str] = &[
        "-mxfp4-vl",
        "-nvfp4-vl",
        "-mxfp4",
        "-nvfp4",
        "-fp8",
        "-fp4",
        "-bf16",
        "-fp16",
        "-gguf",
        "-q4-k-xl",
        "-q4-k-l",
        "-q4-k-m",
        "-q4-k-s",
        "-q4-0",
        "-q5-k-xl",
        "-q5-k-m",
        "-q5-k-s",
        "-q6-k-xl",
        "-q6-k",
        "-q8-0",
        "-iq4-xs",
        "-iq4-nl",
        "-iq3-xxs",
        "-iq3-xs",
        "-iq3-m",
        "-iq2-xxs",
        "-iq2-xs",
        "-iq2-m",
        "-q4",
        "-q8",
        "-ud",
        "-vl",
        "-latest",
    ];
    loop {
        let mut changed = false;
        for suffix in SUFFIXES {
            if let Some(stripped) = s.strip_suffix(suffix) {
                if !stripped.is_empty() {
                    s = stripped.to_string();
                    changed = true;
                    break;
                }
            }
        }
        if !changed {
            break;
        }
    }
    s
}

fn provider_priority(provider: &str) -> usize {
    match provider {
        "anthropic" => 1,
        "openai" => 2,
        "mistral" => 3,
        "google" => 4,
        "deepseek" => 5,
        "xai" => 6,
        "moonshotai" => 7,
        "alibaba" | "qwen" => 8,
        "meta" => 9,
        "nvidia" => 10,
        "openrouter" => 20,
        _ => 50,
    }
}

fn round_rate(v: f64) -> f64 {
    (v * 100_000.0).round() / 100_000.0
}

/// Parse MIT-licensed `https://models.dev/api.json` into a normalized `PriceCatalog`.
pub fn parse_models_dev_json(text: &str, synced_at: &str) -> Result<PriceCatalog, String> {
    let root: serde_json::Value =
        serde_json::from_str(text).map_err(|e| format!("invalid models.dev JSON: {e}"))?;
    let Some(providers) = root.as_object() else {
        return Err("models.dev root payload is not a JSON object".to_string());
    };

    let mut provider_keys: Vec<(&String, &serde_json::Value)> = providers.iter().collect();
    provider_keys.sort_by_key(|(k, _)| (provider_priority(k), k.as_str()));

    let mut models: BTreeMap<String, ModelPrice> = BTreeMap::new();
    for (prov_id, prov_val) in provider_keys {
        let Some(prov_models) = prov_val.get("models").and_then(|v| v.as_object()) else {
            continue;
        };
        for (mod_key, mod_val) in prov_models {
            let Some(cost) = mod_val.get("cost").and_then(|v| v.as_object()) else {
                continue;
            };
            let inp = cost.get("input").and_then(|v| v.as_f64()).unwrap_or(0.0);
            let out = cost.get("output").and_then(|v| v.as_f64()).unwrap_or(0.0);
            if inp <= 0.0 && out <= 0.0 {
                continue;
            }
            let raw_cache = cost.get("cache_read").and_then(|v| v.as_f64());
            let (cached, cached_fallback) = match raw_cache {
                Some(c) if c > 0.0 => (round_rate(c), false),
                _ => (round_rate(inp), true),
            };
            let model_id = mod_val
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or(mod_key)
                .trim();
            let canonical = if model_id.contains('/') {
                model_id.to_ascii_lowercase()
            } else {
                format!(
                    "{}/{}",
                    prov_id.to_ascii_lowercase(),
                    model_id.to_ascii_lowercase()
                )
            };
            let price = ModelPrice {
                reference: format!("models.dev:{canonical}"),
                input_per_1m: round_rate(inp),
                cached,
                cached_fallback,
                out: round_rate(out),
            };
            models
                .entry(canonical.clone())
                .or_insert_with(|| price.clone());
            let bare = canonical
                .rsplit('/')
                .next()
                .unwrap_or(&canonical)
                .to_string();
            models.entry(bare).or_insert(price);
        }
    }

    Ok(PriceCatalog {
        source: PriceSource::ModelsDev.name().to_string(),
        license: PriceSource::ModelsDev.license().to_string(),
        synced_at: synced_at.to_string(),
        models,
    })
}

/// Parse MIT-licensed LiteLLM `model_prices_and_context_window.json` (per-token -> USD/1M).
pub fn parse_litellm_json(text: &str, synced_at: &str) -> Result<PriceCatalog, String> {
    let root: serde_json::Value =
        serde_json::from_str(text).map_err(|e| format!("invalid litellm JSON: {e}"))?;
    let Some(obj) = root.as_object() else {
        return Err("litellm root payload is not a JSON object".to_string());
    };

    let mut models: BTreeMap<String, ModelPrice> = BTreeMap::new();
    for (id, val) in obj {
        if id == "sample_spec" {
            continue;
        }
        let Some(m) = val.as_object() else { continue };
        let inp_tok = m
            .get("input_cost_per_token")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        let out_tok = m
            .get("output_cost_per_token")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        if inp_tok <= 0.0 && out_tok <= 0.0 {
            continue;
        }
        let inp = round_rate(inp_tok * 1_000_000.0);
        let out = round_rate(out_tok * 1_000_000.0);
        let raw_cache = m
            .get("cache_read_input_token_cost")
            .and_then(|v| v.as_f64());
        let (cached, cached_fallback) = match raw_cache {
            Some(c) if c > 0.0 => (round_rate(c * 1_000_000.0), false),
            _ => (inp, true),
        };
        let key = id.trim().to_ascii_lowercase();
        let price = ModelPrice {
            reference: format!("litellm:{key}"),
            input_per_1m: inp,
            cached,
            cached_fallback,
            out,
        };
        models.entry(key.clone()).or_insert_with(|| price.clone());
        if let Some(bare) = key.rsplit('/').next() {
            models.entry(bare.to_string()).or_insert(price);
        }
    }

    Ok(PriceCatalog {
        source: PriceSource::LiteLlm.name().to_string(),
        license: PriceSource::LiteLlm.license().to_string(),
        synced_at: synced_at.to_string(),
        models,
    })
}

/// Parse user-local OpenRouter `/api/v1/models` JSON (string per-token -> USD/1M).
pub fn parse_openrouter_json(text: &str, synced_at: &str) -> Result<PriceCatalog, String> {
    let root: serde_json::Value =
        serde_json::from_str(text).map_err(|e| format!("invalid openrouter JSON: {e}"))?;
    let Some(arr) = root.get("data").and_then(|v| v.as_array()) else {
        return Err("openrouter payload missing data array".to_string());
    };

    let parse_f = |v: Option<&serde_json::Value>| -> Option<f64> {
        v.and_then(|x| {
            x.as_f64()
                .or_else(|| x.as_str().and_then(|s| s.parse::<f64>().ok()))
        })
    };

    let mut models: BTreeMap<String, ModelPrice> = BTreeMap::new();
    for item in arr {
        let Some(id) = item.get("id").and_then(|v| v.as_str()) else {
            continue;
        };
        let Some(pr) = item.get("pricing").and_then(|v| v.as_object()) else {
            continue;
        };
        let inp_tok = parse_f(pr.get("prompt")).unwrap_or(0.0);
        let out_tok = parse_f(pr.get("completion")).unwrap_or(0.0);
        if inp_tok <= 0.0 && out_tok <= 0.0 {
            continue;
        }
        let inp = round_rate(inp_tok * 1_000_000.0);
        let out = round_rate(out_tok * 1_000_000.0);
        let raw_cache = parse_f(pr.get("input_cache_read"));
        let (cached, cached_fallback) = match raw_cache {
            Some(c) if c > 0.0 => (round_rate(c * 1_000_000.0), false),
            _ => (inp, true),
        };
        let key = id.trim().to_ascii_lowercase();
        let price = ModelPrice {
            reference: format!("openrouter:{key}"),
            input_per_1m: inp,
            cached,
            cached_fallback,
            out,
        };
        models.entry(key.clone()).or_insert_with(|| price.clone());
        if let Some(bare) = key.rsplit('/').next() {
            models.entry(bare.to_string()).or_insert(price);
        }
    }

    Ok(PriceCatalog {
        source: PriceSource::OpenRouter.name().to_string(),
        license: PriceSource::OpenRouter.license().to_string(),
        synced_at: synced_at.to_string(),
        models,
    })
}

pub fn load_price_catalog(path: &Path) -> Option<PriceCatalog> {
    let text = fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

pub fn save_price_catalog(path: &Path, catalog: &PriceCatalog) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("failed creating {}: {e}", parent.display()))?;
        }
    }
    let json = serde_json::to_string_pretty(catalog)
        .map_err(|e| format!("failed serializing price catalog: {e}"))?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, json).map_err(|e| format!("failed writing {}: {e}", tmp.display()))?;
    fs::rename(&tmp, path).map_err(|e| format!("failed moving {}: {e}", path.display()))?;
    Ok(())
}

pub async fn sync_prices(source: PriceSource, out_path: &Path) -> Result<PriceCatalog, String> {
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(25))
        .user_agent(concat!("ghnt/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| format!("failed building HTTP client: {e}"))?;

    let resp = client
        .get(source.url())
        .send()
        .await
        .map_err(|e| format!("failed fetching {}: {e}", source.url()))?;
    if !resp.status().is_success() {
        return Err(format!("{} returned HTTP {}", source.url(), resp.status()));
    }
    let body = resp
        .text()
        .await
        .map_err(|e| format!("failed reading response body: {e}"))?;

    let synced_at = Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let catalog = match source {
        PriceSource::ModelsDev => parse_models_dev_json(&body, &synced_at)?,
        PriceSource::LiteLlm => parse_litellm_json(&body, &synced_at)?,
        PriceSource::OpenRouter => parse_openrouter_json(&body, &synced_at)?,
    };
    save_price_catalog(out_path, &catalog)?;
    Ok(catalog)
}

/// Look up a reference catalog entry by ID (checks synced catalog first, then built-in rules).
pub fn lookup_catalog_price(key: &str, synced: Option<&PriceCatalog>) -> Option<ModelPrice> {
    let low = key.trim().to_ascii_lowercase();
    if low.is_empty() {
        return None;
    }
    if let Some(cat) = synced {
        if let Some(hit) = cat.models.get(&low) {
            return Some(hit.clone());
        }
        let stripped = low
            .strip_prefix("models.dev:")
            .or_else(|| low.strip_prefix("litellm:"))
            .or_else(|| low.strip_prefix("openrouter:"))
            .unwrap_or(&low);
        if let Some(hit) = cat.models.get(stripped) {
            return Some(hit.clone());
        }
    }
    for rule in BUILTIN_RULES {
        if rule.reference.eq_ignore_ascii_case(&low) {
            return Some(ModelPrice {
                reference: rule.reference.to_string(),
                input_per_1m: rule.input_per_1m,
                cached: rule.cached_per_1m,
                cached_fallback: (rule.cached_per_1m - rule.input_per_1m).abs() < 1e-12,
                out: rule.output_per_1m,
            });
        }
    }
    None
}

/// Search available reference catalog models (synced catalog + offline built-in fallback rules).
/// Returns `(total_matching, top_entries)` deduplicated by canonical reference.
pub fn search_price_catalog(
    synced: Option<&PriceCatalog>,
    query: &str,
    limit: usize,
) -> (usize, Vec<CatalogPriceEntry>) {
    let mut by_ref: BTreeMap<String, CatalogPriceEntry> = BTreeMap::new();

    if let Some(cat) = synced {
        // Insert canonical provider/model entries first so bare aliases do not shadow them.
        for (key, price) in &cat.models {
            if !key.contains('/') {
                continue;
            }
            by_ref
                .entry(price.reference.clone())
                .or_insert_with(|| CatalogPriceEntry {
                    id: key.clone(),
                    reference: price.reference.clone(),
                    input_per_1m: price.input_per_1m,
                    cached: price.cached,
                    cached_fallback: price.cached_fallback,
                    out: price.out,
                    source: cat.source.clone(),
                });
        }
        for (key, price) in &cat.models {
            if key.contains('/') {
                continue;
            }
            by_ref
                .entry(price.reference.clone())
                .or_insert_with(|| CatalogPriceEntry {
                    id: key.clone(),
                    reference: price.reference.clone(),
                    input_per_1m: price.input_per_1m,
                    cached: price.cached,
                    cached_fallback: price.cached_fallback,
                    out: price.out,
                    source: cat.source.clone(),
                });
        }
    }

    for rule in BUILTIN_RULES {
        let already = by_ref.values().any(|e| {
            e.id.eq_ignore_ascii_case(rule.reference)
                || e.reference
                    .to_ascii_lowercase()
                    .ends_with(&format!(":{}", rule.reference.to_ascii_lowercase()))
        });
        if !already {
            by_ref
                .entry(format!("bundled:{}", rule.reference))
                .or_insert_with(|| CatalogPriceEntry {
                    id: rule.reference.to_string(),
                    reference: rule.reference.to_string(),
                    input_per_1m: rule.input_per_1m,
                    cached: rule.cached_per_1m,
                    cached_fallback: (rule.cached_per_1m - rule.input_per_1m).abs() < 1e-12,
                    out: rule.output_per_1m,
                    source: "bundled".to_string(),
                });
        }
    }

    let tokens: Vec<String> = query
        .split_whitespace()
        .map(|t| t.to_ascii_lowercase())
        .filter(|t| !t.is_empty())
        .collect();
    let full_q = query.trim().to_ascii_lowercase();

    let mut scored: Vec<(u8, CatalogPriceEntry)> = by_ref
        .into_values()
        .filter_map(|entry| {
            let hay_id = entry.id.to_ascii_lowercase();
            let hay_ref = entry.reference.to_ascii_lowercase();
            if !tokens
                .iter()
                .all(|tok| hay_id.contains(tok) || hay_ref.contains(tok))
            {
                return None;
            }
            let rank = if full_q.is_empty() {
                3
            } else if hay_id == full_q || hay_id.rsplit('/').next() == Some(full_q.as_str()) {
                0
            } else if hay_id.starts_with(&full_q)
                || hay_id
                    .rsplit('/')
                    .next()
                    .is_some_and(|b| b.starts_with(&full_q))
            {
                1
            } else {
                2
            };
            Some((rank, entry))
        })
        .collect();

    scored.sort_by(|a, b| {
        let a_bundled = u8::from(a.1.source == "bundled");
        let b_bundled = u8::from(b.1.source == "bundled");
        a.0.cmp(&b.0)
            .then_with(|| a_bundled.cmp(&b_bundled))
            .then_with(|| a.1.id.cmp(&b.1.id))
    });
    let total = scored.len();
    let cap = limit.clamp(1, 200);
    let items = scored.into_iter().take(cap).map(|(_, e)| e).collect();
    (total, items)
}

/// Resolve model pricing with full precedence and provenance:
/// 1. UI / SQLite overrides (`model_price_overrides`) — refreshing linked `alias_key` from synced catalog when present
/// 2. Explicit config (`[cost.models.*]` or `cost_model_path`)
/// 3. Synced local catalog (`~/.config/ghnt/prices.json`)
/// 4. Bundled offline fallback rules (`BUILTIN_RULES`)
pub fn resolve_model_price_detailed(
    model_id: &str,
    db_overrides: &BTreeMap<String, DbPriceOverride>,
    explicit: &BTreeMap<String, ModelPrice>,
    synced: Option<&PriceCatalog>,
) -> (PriceMatchSource, String, Option<ModelPrice>) {
    let low = model_id.trim().to_ascii_lowercase();

    let db_hit = db_overrides.get(model_id).or_else(|| {
        db_overrides
            .iter()
            .find(|(k, _)| k.to_ascii_lowercase() == low)
            .map(|(_, v)| v)
    });
    if let Some(ov) = db_hit {
        let resolved = if !ov.alias_key.trim().is_empty() {
            lookup_catalog_price(&ov.alias_key, synced).unwrap_or_else(|| ov.price.clone())
        } else {
            ov.price.clone()
        };
        return (
            PriceMatchSource::Override,
            ov.alias_key.clone(),
            Some(resolved),
        );
    }

    if let Some(exact) = explicit.get(model_id) {
        return (PriceMatchSource::Config, String::new(), Some(exact.clone()));
    }
    for (k, v) in explicit {
        if k.to_ascii_lowercase() == low {
            return (PriceMatchSource::Config, String::new(), Some(v.clone()));
        }
    }

    if let Some(cat) = synced {
        if let Some(hit) = cat.models.get(&low) {
            return (PriceMatchSource::Synced, String::new(), Some(hit.clone()));
        }
        let bare = low.rsplit('/').next().unwrap_or(&low);
        if let Some(hit) = cat.models.get(bare) {
            return (PriceMatchSource::Synced, String::new(), Some(hit.clone()));
        }
        let norm = normalize_model_key(&low);
        if let Some(hit) = cat.models.get(&norm) {
            return (PriceMatchSource::Synced, String::new(), Some(hit.clone()));
        }
    }

    for rule in BUILTIN_RULES {
        if rule.needles.iter().any(|n| low.contains(n)) {
            return (
                PriceMatchSource::Bundled,
                String::new(),
                Some(ModelPrice {
                    reference: rule.reference.to_string(),
                    input_per_1m: rule.input_per_1m,
                    cached: rule.cached_per_1m,
                    cached_fallback: (rule.cached_per_1m - rule.input_per_1m).abs() < 1e-12,
                    out: rule.output_per_1m,
                }),
            );
        }
    }

    (PriceMatchSource::Unmapped, String::new(), None)
}

/// Resolve model pricing with full precedence:
/// explicit config > synced local catalog (`~/.config/ghnt/prices.json`) > bundled fallback rules.
pub fn resolve_model_price_with_catalog(
    model_id: &str,
    explicit: &BTreeMap<String, ModelPrice>,
    synced: Option<&PriceCatalog>,
) -> Option<ModelPrice> {
    let empty_ov = BTreeMap::new();
    resolve_model_price_detailed(model_id, &empty_ov, explicit, synced).2
}

#[cfg(test)]
pub fn resolve_model_price(
    model_id: &str,
    explicit: &BTreeMap<String, ModelPrice>,
) -> Option<ModelPrice> {
    resolve_model_price_with_catalog(model_id, explicit, None)
}

pub fn effective_mappings_for_models_with_overrides(
    models: &[String],
    db_overrides: &BTreeMap<String, DbPriceOverride>,
    explicit: &BTreeMap<String, ModelPrice>,
    synced: Option<&PriceCatalog>,
) -> BTreeMap<String, ModelPrice> {
    let mut out = explicit.clone();
    for (k, ov) in db_overrides {
        let resolved = if !ov.alias_key.trim().is_empty() {
            lookup_catalog_price(&ov.alias_key, synced).unwrap_or_else(|| ov.price.clone())
        } else {
            ov.price.clone()
        };
        out.insert(k.clone(), resolved);
    }
    for m in models {
        if !out.contains_key(m) {
            if let Some(matched) = resolve_model_price_detailed(m, db_overrides, explicit, synced).2
            {
                out.insert(m.clone(), matched);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fuzzy_matches_quantized_tags_and_respects_explicit_override() {
        let mut explicit = BTreeMap::new();
        let matched = resolve_model_price("qwen3-coder:32b-q4_K_M", &explicit).unwrap();
        assert_eq!(matched.reference, "qwen/qwen3-coder");

        explicit.insert(
            "qwen3-coder:32b-q4_K_M".to_string(),
            ModelPrice {
                reference: "custom/ref".to_string(),
                input_per_1m: 1.0,
                cached: 0.5,
                cached_fallback: false,
                out: 2.0,
            },
        );
        let overridden = resolve_model_price("qwen3-coder:32b-q4_K_M", &explicit).unwrap();
        assert_eq!(overridden.reference, "custom/ref");
        assert!((overridden.input_per_1m - 1.0).abs() < 1e-9);
    }

    #[test]
    fn parses_models_dev_litellm_and_openrouter_and_honors_precedence() {
        let md_json = r#"{
            "thirdparty": {
                "models": {
                    "claude-sonnet-4": { "id": "claude-sonnet-4", "cost": { "input": 9.99, "output": 99.0 } }
                }
            },
            "anthropic": {
                "models": {
                    "claude-sonnet-4": { "id": "claude-sonnet-4", "cost": { "input": 3.0, "output": 15.0, "cache_read": 0.3 } }
                }
            },
            "mistral": {
                "models": {
                    "mistral-5-nano": { "id": "mistral-5-nano", "cost": { "input": 0.25, "output": 1.25, "cache_read": 0.05 } }
                }
            }
        }"#;
        let cat = parse_models_dev_json(md_json, "2026-12-23T00:00:00Z").unwrap();
        assert_eq!(cat.source, "models.dev");
        assert_eq!(cat.license, "MIT");
        // Canonical provider (`anthropic`) must win over thirdparty for bare slug
        assert!((cat.models["claude-sonnet-4"].input_per_1m - 3.0).abs() < 1e-9);
        assert!((cat.models["claude-sonnet-4"].cached - 0.3).abs() < 1e-9);

        // Quant-stripped lookup matches synced catalog ahead of BUILTIN_RULES
        let explicit = BTreeMap::new();
        let synced_hit =
            resolve_model_price_with_catalog("mistral-5-nano-mxfp4", &explicit, Some(&cat))
                .unwrap();
        assert_eq!(synced_hit.reference, "models.dev:mistral/mistral-5-nano");
        assert!((synced_hit.input_per_1m - 0.25).abs() < 1e-9);

        // LiteLLM parser converts per-token to per-1M
        let ll_json = r#"{
            "sample_spec": { "input_cost_per_token": 0.0 },
            "deepseek/deepseek-chat": { "input_cost_per_token": 0.00000027, "output_cost_per_token": 0.0000011, "cache_read_input_token_cost": 0.00000007 }
        }"#;
        let ll_cat = parse_litellm_json(ll_json, "2026-12-23T00:00:00Z").unwrap();
        assert!((ll_cat.models["deepseek/deepseek-chat"].input_per_1m - 0.27).abs() < 1e-6);
        assert!((ll_cat.models["deepseek-chat"].cached - 0.07).abs() < 1e-6);

        // OpenRouter parser converts string per-token to per-1M
        let or_json = r#"{
            "data": [
                { "id": "qwen/qwen3-coder", "pricing": { "prompt": "0.0000002", "completion": "0.0000008", "input_cache_read": "0.00000005" } }
            ]
        }"#;
        let or_cat = parse_openrouter_json(or_json, "2026-12-23T00:00:00Z").unwrap();
        assert!((or_cat.models["qwen/qwen3-coder"].out - 0.8).abs() < 1e-6);
        assert!((or_cat.models["qwen3-coder"].cached - 0.05).abs() < 1e-6);
    }

    #[test]
    fn stacked_gguf_suffixes_catalog_search_and_live_alias_overrides() {
        let md_json = r#"{
            "qwen": {
                "models": {
                    "qwen3-32b": { "id": "qwen3-32b", "cost": { "input": 0.12, "output": 0.36, "cache_read": 0.03 } }
                }
            }
        }"#;
        let cat = parse_models_dev_json(md_json, "2026-12-23T00:00:00Z").unwrap();
        let explicit = BTreeMap::new();

        // Stacked `.gguf` + `-Q4_K_XL` + `-UD` suffixes normalize cleanly against synced catalog
        let hit = resolve_model_price_with_catalog(
            "unsloth/Qwen3-32B-UD-Q4_K_XL.gguf",
            &explicit,
            Some(&cat),
        )
        .unwrap();
        assert_eq!(hit.reference, "models.dev:qwen/qwen3-32b");
        assert!((hit.input_per_1m - 0.12).abs() < 1e-9);

        // Catalog search returns synced entries deduplicated alongside bundled rules
        let (total, entries) = search_price_catalog(Some(&cat), "qwen3", 10);
        assert!(total >= 1);
        assert_eq!(entries[0].id, "qwen/qwen3-32b");

        // Linked alias DB override picks up refreshed synced catalog price automatically
        let mut overrides = BTreeMap::new();
        overrides.insert(
            "my-local-alias".to_string(),
            DbPriceOverride {
                alias_key: "qwen/qwen3-32b".to_string(),
                price: ModelPrice {
                    reference: "stale".to_string(),
                    input_per_1m: 0.99,
                    cached: 0.99,
                    cached_fallback: true,
                    out: 9.99,
                },
                updated_ts: 100,
            },
        );
        let (src, alias, price) =
            resolve_model_price_detailed("my-local-alias", &overrides, &explicit, Some(&cat));
        assert_eq!(src, PriceMatchSource::Override);
        assert_eq!(alias, "qwen/qwen3-32b");
        let p = price.unwrap();
        assert_eq!(p.reference, "models.dev:qwen/qwen3-32b");
        assert!((p.input_per_1m - 0.12).abs() < 1e-9);
    }
}
