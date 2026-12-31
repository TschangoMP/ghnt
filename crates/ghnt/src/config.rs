//! Configuration loading for GHNT (`ghnt.toml`, XDG paths, optional legacy cost-model TOML, and env overrides).

use crate::icons::default_icons_dir;
use crate::pricing::{default_prices_path, ModelPrice, BUNDLED_SNAPSHOT_DATE};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

pub const DEFAULT_INTERACTIVE_CLIENTS: &[&str] = &[
    "opencode", "hermes", "vibe", "claude", "codex", "cursor", "cline", "aider", "tau",
];

pub fn expand_tilde(raw: &str) -> PathBuf {
    if let Some(rest) = raw.strip_prefix("~/") {
        if let Ok(home) = env::var("HOME") {
            return PathBuf::from(home).join(rest);
        }
    } else if raw == "~" {
        if let Ok(home) = env::var("HOME") {
            return PathBuf::from(home);
        }
    }
    PathBuf::from(raw)
}

pub fn default_config_path() -> PathBuf {
    if let Ok(ov) = env::var("GHNT_CONFIG") {
        if !ov.trim().is_empty() {
            return expand_tilde(ov.trim());
        }
    }
    let base = env::var("XDG_CONFIG_HOME")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(|s| expand_tilde(s.trim()))
        .unwrap_or_else(|| expand_tilde("~/.config"));
    base.join("ghnt").join("ghnt.toml")
}

pub fn default_db_path() -> PathBuf {
    if let Ok(ov) = env::var("GHNT_DB") {
        if !ov.trim().is_empty() {
            return expand_tilde(ov.trim());
        }
    }
    let base = env::var("XDG_STATE_HOME")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(|s| expand_tilde(s.trim()))
        .unwrap_or_else(|| expand_tilde("~/.local/state"));
    base.join("ghnt").join("ghnt.db")
}

fn currency_symbol_for(code: &str) -> String {
    match code {
        "USD" => "$".to_string(),
        "EUR" => "€".to_string(),
        "GBP" => "£".to_string(),
        "JPY" => "¥".to_string(),
        "CHF" => "CHF ".to_string(),
        other => format!("{other} "),
    }
}

#[derive(Debug, Clone)]
pub struct SourceConfig {
    pub name: String,
    pub path: PathBuf,
    pub kind: String,
    pub format: String,
    pub field_map: BTreeMap<String, String>,
}

#[derive(Debug, Clone)]
pub struct RuntimeConfig {
    pub kind: String,
    pub url: String,
    pub name: String,
    pub timeout_s: f64,
    pub probe_slots: bool,
    pub api_key_env: String,
    pub api_key_file: Option<PathBuf>,
}

impl RuntimeConfig {
    /// Resolve an optional Bearer API key for runtime probes from `api_key_env` or `api_key_file`.
    /// Never persists or logs the secret. For `api_key_file`, ignores blank lines and `#` comments
    /// (compatible with `llama-server --api-key-file` key files).
    pub fn resolve_api_key(&self) -> Option<String> {
        let env_name = self.api_key_env.trim();
        if !env_name.is_empty() {
            match env::var(env_name) {
                Ok(val) => {
                    let trimmed = val.trim();
                    if !trimmed.is_empty() && !trimmed.chars().any(|c| c.is_control()) {
                        return Some(trimmed.to_string());
                    }
                    eprintln!(
                        "ghnt warning: runtime {:?} api_key_env {env_name:?} is empty or invalid",
                        self.name
                    );
                }
                Err(_) => {
                    eprintln!(
                        "ghnt warning: runtime {:?} api_key_env {env_name:?} is not set",
                        self.name
                    );
                }
            }
        }
        if let Some(ref path) = self.api_key_file {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if let Ok(meta) = fs::metadata(path) {
                    if meta.permissions().mode() & 0o004 != 0 {
                        eprintln!(
                            "ghnt warning: runtime {:?} api_key_file {} is world-readable (recommend: chmod 600)",
                            self.name,
                            path.display()
                        );
                    }
                }
            }
            match fs::read_to_string(path) {
                Ok(content) => {
                    for line in content.lines() {
                        let trimmed = line.trim();
                        if trimmed.is_empty() || trimmed.starts_with('#') {
                            continue;
                        }
                        if trimmed.chars().any(|c| c.is_control()) {
                            eprintln!(
                                "ghnt warning: runtime {:?} api_key_file {} contains invalid control characters",
                                self.name,
                                path.display()
                            );
                            return None;
                        }
                        return Some(trimmed.to_string());
                    }
                    eprintln!(
                        "ghnt warning: runtime {:?} api_key_file {} contains no key",
                        self.name,
                        path.display()
                    );
                }
                Err(e) => {
                    eprintln!(
                        "ghnt warning: failed reading runtime {:?} api_key_file {}: {e}",
                        self.name,
                        path.display()
                    );
                }
            }
        }
        None
    }
}

#[derive(Debug, Clone)]
pub struct ProxyRouteConfig {
    pub name: String,
    pub upstream: String,
    pub engine: String,
    pub models: Vec<String>,
    pub paths: Vec<String>,
    pub strip_prefix: String,
    pub api_key_env: String,
    pub api_key_header: String,
    pub default: bool,
}

impl Default for ProxyRouteConfig {
    fn default() -> Self {
        Self {
            name: String::new(),
            upstream: String::new(),
            engine: String::new(),
            models: Vec::new(),
            paths: Vec::new(),
            strip_prefix: String::new(),
            api_key_env: String::new(),
            api_key_header: "authorization".to_string(),
            default: false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ProxyConfig {
    pub enabled: bool,
    pub host: String,
    pub port: u16,
    pub upstream: String,
    pub default_client: String,
    pub engine_label: String,
    pub upstream_api_key_env: String,
    pub timeout_s: f64,
    pub routes: Vec<ProxyRouteConfig>,
}

impl Default for ProxyConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            host: "127.0.0.1".to_string(),
            port: 8964,
            upstream: String::new(),
            default_client: "proxy".to_string(),
            engine_label: String::new(),
            upstream_api_key_env: String::new(),
            timeout_s: 300.0,
            routes: Vec::new(),
        }
    }
}

impl ProxyConfig {
    pub fn has_upstreams(&self) -> bool {
        !self.upstream.trim().is_empty() || !self.routes.is_empty()
    }
}

#[derive(Debug, Clone)]
pub struct HardwareConfig {
    pub enabled: bool,
    pub nvidia_smi: bool,
    pub host_proc: bool,
}

impl Default for HardwareConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            nvidia_smi: true,
            host_proc: true,
        }
    }
}

#[derive(Debug, Clone)]
pub struct CostConfig {
    pub currency: String,
    pub currency_symbol: String,
    pub fx_per_usd: f64,
    pub pricing_snapshot: String,
    #[allow(dead_code)]
    pub cost_model_path: Option<PathBuf>,
    pub prices_path: Option<PathBuf>,
    pub mappings: BTreeMap<String, ModelPrice>,
}

impl Default for CostConfig {
    fn default() -> Self {
        Self {
            currency: "USD".to_string(),
            currency_symbol: "$".to_string(),
            fx_per_usd: 1.0,
            pricing_snapshot: BUNDLED_SNAPSHOT_DATE.to_string(),
            cost_model_path: None,
            prices_path: None,
            mappings: BTreeMap::new(),
        }
    }
}

impl CostConfig {
    pub fn resolved_prices_path(&self) -> PathBuf {
        self.prices_path.clone().unwrap_or_else(default_prices_path)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CostPayload {
    pub currency: String,
    pub currency_symbol: String,
    pub fx_per_usd: f64,
    pub snapshot_date: String,
    pub mappings: BTreeMap<String, ModelPrice>,
    pub eur_per_usd: f64,
}

impl CostConfig {
    pub fn to_payload(&self, effective_mappings: BTreeMap<String, ModelPrice>) -> CostPayload {
        CostPayload {
            currency: self.currency.clone(),
            currency_symbol: self.currency_symbol.clone(),
            fx_per_usd: self.fx_per_usd,
            snapshot_date: self.pricing_snapshot.clone(),
            mappings: effective_mappings,
            eur_per_usd: self.fx_per_usd,
        }
    }
}

#[derive(Debug, Clone)]
pub struct BenchConfig {
    pub allow_http_trigger: bool,
    pub allow_lan_bench: bool,
    pub read_only: bool,
    pub allowed_targets: Vec<String>,
    pub max_run_duration_s: u64,
}

impl Default for BenchConfig {
    fn default() -> Self {
        Self {
            allow_http_trigger: true,
            allow_lan_bench: false,
            read_only: false,
            allowed_targets: Vec::new(),
            max_run_duration_s: 900,
        }
    }
}

#[derive(Debug, Clone)]
pub struct McpConfig {
    pub enabled: bool,
    pub allow_bench: bool,
    pub allow_lan: bool,
}

impl Default for McpConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            allow_bench: false,
            allow_lan: false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct OtlpConfig {
    pub enabled: bool,
    pub allow_lan: bool,
    pub max_body_bytes: usize,
}

impl Default for OtlpConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            allow_lan: false,
            max_body_bytes: crate::otlp::DEFAULT_MAX_OTLP_BYTES,
        }
    }
}

#[derive(Debug, Clone)]
pub struct AuthConfig {
    pub bearer_token_env: String,
    pub bearer_token_file: Option<PathBuf>,
    pub basic_auth_env: String,
    pub protect_proxy: bool,
    pub public_health: bool,
}

impl Default for AuthConfig {
    fn default() -> Self {
        Self {
            bearer_token_env: String::new(),
            bearer_token_file: None,
            basic_auth_env: String::new(),
            protect_proxy: true,
            public_health: false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct GhntConfig {
    pub host: String,
    pub port: u16,
    pub poll_interval: f64,
    pub max_sse_clients: usize,
    pub db_path: Option<PathBuf>,
    pub in_memory: bool,
    pub timezone: String,
    pub interactive_clients: Vec<String>,
    pub cost: CostConfig,
    pub proxy: ProxyConfig,
    pub hardware: HardwareConfig,
    pub bench: BenchConfig,
    pub mcp: McpConfig,
    pub otlp: OtlpConfig,
    pub auth: AuthConfig,
    pub sources: Vec<SourceConfig>,
    pub runtimes: Vec<RuntimeConfig>,
    pub auto_discover: bool,
    pub scan_agents: bool,
    pub retention_days: u32,
    pub icons_dir: Option<PathBuf>,
    pub config_path: Option<PathBuf>,
}

impl Default for GhntConfig {
    fn default() -> Self {
        Self {
            host: "127.0.0.1".to_string(),
            port: 8963,
            poll_interval: 1.0,
            max_sse_clients: 64,
            db_path: None,
            in_memory: false,
            timezone: "auto".to_string(),
            interactive_clients: DEFAULT_INTERACTIVE_CLIENTS
                .iter()
                .map(|s| s.to_string())
                .collect(),
            cost: CostConfig::default(),
            proxy: ProxyConfig::default(),
            hardware: HardwareConfig::default(),
            bench: BenchConfig::default(),
            mcp: McpConfig::default(),
            otlp: OtlpConfig::default(),
            auth: AuthConfig::default(),
            sources: Vec::new(),
            runtimes: Vec::new(),
            auto_discover: true,
            scan_agents: false,
            retention_days: 0,
            icons_dir: None,
            config_path: None,
        }
    }
}

impl GhntConfig {
    pub fn resolved_db_path(&self) -> Option<PathBuf> {
        if self.in_memory {
            return None;
        }
        Some(self.db_path.clone().unwrap_or_else(default_db_path))
    }

    pub fn resolved_icons_dir(&self) -> PathBuf {
        self.icons_dir.clone().unwrap_or_else(default_icons_dir)
    }
}

pub fn load_legacy_cost_model(path: &Path) -> CostConfig {
    let mut cfg = CostConfig {
        currency: "EUR".to_string(),
        currency_symbol: "€".to_string(),
        fx_per_usd: 0.922,
        pricing_snapshot: String::new(),
        cost_model_path: Some(path.to_path_buf()),
        prices_path: None,
        mappings: BTreeMap::new(),
    };
    let Ok(text) = fs::read_to_string(path) else {
        return cfg;
    };
    let Ok(val) = text.parse::<toml::Value>() else {
        return cfg;
    };
    if let Some(v) = val
        .get("currency")
        .and_then(|t| t.get("eur_per_usd"))
        .and_then(toml_f64)
    {
        cfg.fx_per_usd = v;
    }
    if let Some(or_sec) = val.get("openrouter").and_then(|t| t.as_table()) {
        if let Some(s) = or_sec.get("snapshot_date").and_then(|v| v.as_str()) {
            cfg.pricing_snapshot = s.to_string();
        }
        if let Some(maps) = or_sec.get("mappings").and_then(|v| v.as_table()) {
            for (model_id, raw_m) in maps {
                let Some(m) = raw_m.as_table() else { continue };
                let raw_in = m.get("usd_input_per_1m").and_then(toml_f64).unwrap_or(0.0);
                let raw_cached = m.get("usd_cached_input_per_1m").and_then(toml_f64);
                let out = m.get("usd_output_per_1m").and_then(toml_f64).unwrap_or(0.0);
                let reference = m
                    .get("openrouter")
                    .or_else(|| m.get("reference"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                cfg.mappings.insert(
                    model_id.clone(),
                    ModelPrice {
                        reference,
                        input_per_1m: raw_in,
                        cached: raw_cached.unwrap_or(raw_in),
                        cached_fallback: raw_cached.is_none(),
                        out,
                    },
                );
            }
        }
    }
    cfg
}

fn toml_f64(v: &toml::Value) -> Option<f64> {
    v.as_float().or_else(|| v.as_integer().map(|i| i as f64))
}

pub fn load_config(explicit_path: Option<&Path>) -> Result<GhntConfig, String> {
    let cfg_path = explicit_path
        .map(|p| expand_tilde(&p.to_string_lossy()))
        .unwrap_or_else(default_config_path);

    let mut cfg = GhntConfig::default();

    let raw_val = if cfg_path.is_file() {
        let text = fs::read_to_string(&cfg_path)
            .map_err(|e| format!("failed reading {}: {e}", cfg_path.display()))?;
        let parsed: toml::Value = text
            .parse()
            .map_err(|e| format!("invalid TOML in {}: {e}", cfg_path.display()))?;
        cfg.config_path = Some(cfg_path);
        Some(parsed)
    } else if explicit_path.is_some() {
        return Err(format!("config file not found: {}", cfg_path.display()));
    } else {
        None
    };

    if let Some(root) = raw_val {
        if let Some(srv) = root.get("server").and_then(|v| v.as_table()) {
            if let Some(h) = srv.get("host").and_then(|v| v.as_str()) {
                cfg.host = h.trim().to_string();
            }
            if let Some(p) = srv.get("port").and_then(|v| v.as_integer()) {
                cfg.port = p.clamp(0, 65535) as u16;
            }
            if let Some(pi) = srv.get("poll_interval").and_then(toml_f64) {
                cfg.poll_interval = pi.max(0.2);
            }
            if let Some(m) = srv.get("max_sse_clients").and_then(|v| v.as_integer()) {
                cfg.max_sse_clients = m.max(1) as usize;
            }
            if let Some(db) = srv.get("db_path").and_then(|v| v.as_str()) {
                let trimmed = db.trim();
                if trimmed == ":memory:" {
                    cfg.in_memory = true;
                } else if !trimmed.is_empty() {
                    cfg.db_path = Some(expand_tilde(trimmed));
                }
            }
            if let Some(ad) = srv.get("auto_discover").and_then(|v| v.as_bool()) {
                cfg.auto_discover = ad;
            }
            if let Some(sa) = srv.get("scan_agents").and_then(|v| v.as_bool()) {
                cfg.scan_agents = sa;
            }
            if let Some(rd) = srv.get("retention_days").and_then(|v| v.as_integer()) {
                cfg.retention_days = rd.max(0) as u32;
            }
        }

        let disp = root.get("display").and_then(|v| v.as_table());
        if let Some(d) = disp {
            if let Some(tz) = d.get("timezone").and_then(|v| v.as_str()) {
                if !tz.trim().is_empty() {
                    cfg.timezone = tz.trim().to_string();
                }
            }
            if let Some(ic) = d.get("interactive_clients").and_then(|v| v.as_array()) {
                cfg.interactive_clients = ic
                    .iter()
                    .filter_map(|v| v.as_str())
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
            }
            if let Some(idir) = d.get("icons_dir").and_then(|v| v.as_str()) {
                if !idir.trim().is_empty() {
                    cfg.icons_dir = Some(expand_tilde(idir.trim()));
                }
            }
        }

        let cost_raw = root.get("cost").and_then(|v| v.as_table());
        let currency = disp
            .and_then(|d| d.get("currency"))
            .and_then(|v| v.as_str())
            .unwrap_or("USD")
            .trim()
            .to_ascii_uppercase();
        let symbol = disp
            .and_then(|d| d.get("currency_symbol"))
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .unwrap_or_else(|| currency_symbol_for(&currency));
        let default_fx = if currency == "EUR" { 0.922 } else { 1.0 };
        let fx = disp
            .and_then(|d| d.get("fx_per_usd"))
            .and_then(toml_f64)
            .unwrap_or(default_fx);

        if let Some(c_path) = cost_raw
            .and_then(|c| c.get("cost_model_path"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let mut legacy = load_legacy_cost_model(&expand_tilde(c_path));
            if disp.and_then(|d| d.get("currency")).is_some() {
                legacy.currency = currency;
                legacy.currency_symbol = symbol;
            }
            if disp.and_then(|d| d.get("fx_per_usd")).is_some() {
                legacy.fx_per_usd = fx;
            }
            cfg.cost = legacy;
        } else {
            cfg.cost.currency = currency;
            cfg.cost.currency_symbol = symbol;
            cfg.cost.fx_per_usd = fx;
            if let Some(c) = cost_raw {
                if let Some(s) = c.get("pricing_snapshot").and_then(|v| v.as_str()) {
                    if !s.trim().is_empty() {
                        cfg.cost.pricing_snapshot = s.trim().to_string();
                    }
                }
                if let Some(pf) = c.get("prices_file").and_then(|v| v.as_str()) {
                    if !pf.trim().is_empty() {
                        cfg.cost.prices_path = Some(expand_tilde(pf.trim()));
                    }
                }
            }
        }

        if let Some(models) = cost_raw
            .and_then(|c| c.get("models"))
            .and_then(|v| v.as_table())
        {
            for (model_id, raw_m) in models {
                let Some(m) = raw_m.as_table() else { continue };
                let raw_in = m.get("usd_input_per_1m").and_then(toml_f64).unwrap_or(0.0);
                let raw_cached = m.get("usd_cached_input_per_1m").and_then(toml_f64);
                let out = m.get("usd_output_per_1m").and_then(toml_f64).unwrap_or(0.0);
                let reference = m
                    .get("reference")
                    .or_else(|| m.get("openrouter"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                cfg.cost.mappings.insert(
                    model_id.clone(),
                    ModelPrice {
                        reference,
                        input_per_1m: raw_in,
                        cached: raw_cached.unwrap_or(raw_in),
                        cached_fallback: raw_cached.is_none(),
                        out,
                    },
                );
            }
        }

        if let Some(prx) = root.get("proxy").and_then(|v| v.as_table()) {
            if let Some(b) = prx.get("enabled").and_then(|v| v.as_bool()) {
                cfg.proxy.enabled = b;
            }
            if let Some(h) = prx.get("host").and_then(|v| v.as_str()) {
                cfg.proxy.host = h.trim().to_string();
            }
            if let Some(p) = prx.get("port").and_then(|v| v.as_integer()) {
                cfg.proxy.port = p.clamp(0, 65535) as u16;
            }
            if let Some(u) = prx.get("upstream").and_then(|v| v.as_str()) {
                cfg.proxy.upstream = u.trim().trim_end_matches('/').to_string();
            }
            if let Some(dc) = prx.get("default_client").and_then(|v| v.as_str()) {
                if !dc.trim().is_empty() {
                    cfg.proxy.default_client = dc.trim().to_string();
                }
            }
            if let Some(el) = prx.get("engine_label").and_then(|v| v.as_str()) {
                cfg.proxy.engine_label = el.trim().to_string();
            }
            if let Some(ek) = prx.get("upstream_api_key_env").and_then(|v| v.as_str()) {
                cfg.proxy.upstream_api_key_env = ek.trim().to_string();
            }
            if let Some(t) = prx.get("timeout_s").and_then(toml_f64) {
                cfg.proxy.timeout_s = t.max(1.0);
            }
            if let Some(rts) = prx.get("routes").and_then(|v| v.as_array()) {
                for (idx, item) in rts.iter().enumerate() {
                    let Some(t) = item.as_table() else { continue };
                    let Some(up) = t
                        .get("upstream")
                        .and_then(|v| v.as_str())
                        .map(|s| s.trim().trim_end_matches('/').to_string())
                        .filter(|s| !s.is_empty())
                    else {
                        continue;
                    };
                    let name = t
                        .get("name")
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .unwrap_or_else(|| format!("route-{}", idx + 1));
                    let engine = t
                        .get("engine")
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .unwrap_or_else(|| name.clone());
                    let models = t
                        .get("models")
                        .and_then(|v| v.as_array())
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|v| v.as_str())
                                .map(|s| s.trim().to_string())
                                .filter(|s| !s.is_empty())
                                .collect()
                        })
                        .unwrap_or_default();
                    let paths = t
                        .get("paths")
                        .and_then(|v| v.as_array())
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|v| v.as_str())
                                .map(|s| s.trim().to_string())
                                .filter(|s| !s.is_empty())
                                .collect()
                        })
                        .unwrap_or_default();
                    let strip_prefix = t
                        .get("strip_prefix")
                        .and_then(|v| v.as_str())
                        .map(|s| s.trim().to_string())
                        .unwrap_or_default();
                    let api_key_env = t
                        .get("api_key_env")
                        .and_then(|v| v.as_str())
                        .map(|s| s.trim().to_string())
                        .unwrap_or_default();
                    let api_key_header = t
                        .get("api_key_header")
                        .and_then(|v| v.as_str())
                        .map(|s| s.trim().to_ascii_lowercase())
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| "authorization".to_string());
                    let default = t.get("default").and_then(|v| v.as_bool()).unwrap_or(false);
                    cfg.proxy.routes.push(ProxyRouteConfig {
                        name,
                        upstream: up,
                        engine,
                        models,
                        paths,
                        strip_prefix,
                        api_key_env,
                        api_key_header,
                        default,
                    });
                }
            }
        }

        if let Some(hw) = root.get("hardware").and_then(|v| v.as_table()) {
            if let Some(b) = hw.get("enabled").and_then(|v| v.as_bool()) {
                cfg.hardware.enabled = b;
            }
            if let Some(b) = hw.get("nvidia_smi").and_then(|v| v.as_bool()) {
                cfg.hardware.nvidia_smi = b;
            }
            if let Some(b) = hw.get("host_proc").and_then(|v| v.as_bool()) {
                cfg.hardware.host_proc = b;
            }
        }

        if let Some(bm) = root.get("bench").and_then(|v| v.as_table()) {
            if let Some(b) = bm.get("allow_http_trigger").and_then(|v| v.as_bool()) {
                cfg.bench.allow_http_trigger = b;
            }
            if let Some(b) = bm.get("allow_lan_bench").and_then(|v| v.as_bool()) {
                cfg.bench.allow_lan_bench = b;
            }
            if let Some(b) = bm.get("read_only").and_then(|v| v.as_bool()) {
                cfg.bench.read_only = b;
            }
            if let Some(arr) = bm.get("allowed_targets").and_then(|v| v.as_array()) {
                cfg.bench.allowed_targets = arr
                    .iter()
                    .filter_map(|v| v.as_str())
                    .map(|s| s.trim().trim_end_matches('/').to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
            }
            if let Some(sec) = bm.get("max_run_duration_s").and_then(|v| v.as_integer()) {
                cfg.bench.max_run_duration_s = sec.clamp(30, 3600) as u64;
            }
        }

        if let Some(mc) = root.get("mcp").and_then(|v| v.as_table()) {
            if let Some(b) = mc.get("enabled").and_then(|v| v.as_bool()) {
                cfg.mcp.enabled = b;
            }
            if let Some(b) = mc.get("allow_bench").and_then(|v| v.as_bool()) {
                cfg.mcp.allow_bench = b;
            }
            if let Some(b) = mc.get("allow_lan").and_then(|v| v.as_bool()) {
                cfg.mcp.allow_lan = b;
            }
        }

        if let Some(ot) = root.get("otlp").and_then(|v| v.as_table()) {
            if let Some(b) = ot.get("enabled").and_then(|v| v.as_bool()) {
                cfg.otlp.enabled = b;
            }
            if let Some(b) = ot.get("allow_lan").and_then(|v| v.as_bool()) {
                cfg.otlp.allow_lan = b;
            }
            if let Some(sz) = ot.get("max_body_bytes").and_then(|v| v.as_integer()) {
                cfg.otlp.max_body_bytes = sz.clamp(64 * 1024, 16 * 1024 * 1024) as usize;
            }
        }

        if let Some(au) = root.get("auth").and_then(|v| v.as_table()) {
            if let Some(s) = au.get("bearer_token_env").and_then(|v| v.as_str()) {
                cfg.auth.bearer_token_env = s.trim().to_string();
            }
            if let Some(s) = au
                .get("bearer_token_file")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                cfg.auth.bearer_token_file = Some(expand_tilde(s));
            }
            if let Some(s) = au.get("basic_auth_env").and_then(|v| v.as_str()) {
                cfg.auth.basic_auth_env = s.trim().to_string();
            }
            if let Some(b) = au.get("protect_proxy").and_then(|v| v.as_bool()) {
                cfg.auth.protect_proxy = b;
            }
            if let Some(b) = au.get("public_health").and_then(|v| v.as_bool()) {
                cfg.auth.public_health = b;
            }
        }

        if let Some(srcs) = root.get("sources").and_then(|v| v.as_array()) {
            for item in srcs {
                let Some(t) = item.as_table() else { continue };
                let Some(raw_p) = t.get("path").and_then(|v| v.as_str()) else {
                    continue;
                };
                let path = expand_tilde(raw_p.trim());
                let name = t
                    .get("name")
                    .and_then(|v| v.as_str())
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| {
                        path.file_stem()
                            .and_then(|s| s.to_str())
                            .unwrap_or("source")
                            .to_string()
                    });
                let kind = t
                    .get("kind")
                    .and_then(|v| v.as_str())
                    .unwrap_or("jsonl")
                    .trim()
                    .to_ascii_lowercase();
                let format = t
                    .get("format")
                    .and_then(|v| v.as_str())
                    .unwrap_or("auto")
                    .trim()
                    .to_ascii_lowercase();
                let mut field_map = BTreeMap::new();
                if let Some(fm) = t.get("field_map").and_then(|v| v.as_table()) {
                    for (k, v) in fm {
                        if let Some(vs) = v.as_str() {
                            field_map.insert(k.clone(), vs.to_string());
                        }
                    }
                }
                cfg.sources.push(SourceConfig {
                    name,
                    path,
                    kind,
                    format,
                    field_map,
                });
            }
        }

        if let Some(rts) = root.get("runtimes").and_then(|v| v.as_array()) {
            for item in rts {
                let Some(t) = item.as_table() else { continue };
                let Some(kind) = t.get("kind").and_then(|v| v.as_str()) else {
                    continue;
                };
                let Some(url) = t.get("url").and_then(|v| v.as_str()) else {
                    continue;
                };
                let k = kind.trim().to_ascii_lowercase();
                let name = t
                    .get("name")
                    .and_then(|v| v.as_str())
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| k.clone());
                let api_key_env = t
                    .get("api_key_env")
                    .and_then(|v| v.as_str())
                    .map(|s| s.trim().to_string())
                    .unwrap_or_default();
                let api_key_file = t
                    .get("api_key_file")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(expand_tilde);
                cfg.runtimes.push(RuntimeConfig {
                    kind: k,
                    url: url.trim().trim_end_matches('/').to_string(),
                    name,
                    timeout_s: t.get("timeout_s").and_then(toml_f64).unwrap_or(0.6),
                    probe_slots: t
                        .get("probe_slots")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false),
                    api_key_env,
                    api_key_file,
                });
            }
        }
    }

    // Environment variable overrides
    if let Ok(h) = env::var("GHNT_HOST") {
        if !h.trim().is_empty() {
            cfg.host = h.trim().to_string();
        }
    }
    if let Ok(p) = env::var("GHNT_PORT") {
        if let Ok(parsed) = p.trim().parse::<u16>() {
            cfg.port = parsed;
        }
    }
    if let Ok(db) = env::var("GHNT_DB") {
        let t = db.trim();
        if t == ":memory:" {
            cfg.in_memory = true;
            cfg.db_path = None;
        } else if !t.is_empty() {
            cfg.in_memory = false;
            cfg.db_path = Some(expand_tilde(t));
        }
    }
    if let Ok(tz) = env::var("GHNT_TZ") {
        if !tz.trim().is_empty() {
            cfg.timezone = tz.trim().to_string();
        }
    }
    if let Ok(pp) = env::var("GHNT_PROXY_PORT") {
        if let Ok(parsed) = pp.trim().parse::<u16>() {
            cfg.proxy.port = parsed;
        }
    }
    if let Ok(up) = env::var("GHNT_UPSTREAM") {
        if !up.trim().is_empty() {
            cfg.proxy.upstream = up.trim().trim_end_matches('/').to_string();
            cfg.proxy.enabled = true;
        }
    }
    if env_truthy("GHNT_ALLOW_NONLOOPBACK_BENCH") {
        cfg.bench.allow_lan_bench = true;
    }
    if env_truthy("GHNT_NO_BENCH_TRIGGER") {
        cfg.bench.allow_http_trigger = false;
    }
    if env_truthy("GHNT_READ_ONLY") {
        cfg.bench.read_only = true;
    }
    if env_truthy("GHNT_NO_MCP") {
        cfg.mcp.enabled = false;
    }
    if env_truthy("GHNT_MCP_ALLOW_BENCH") {
        cfg.mcp.allow_bench = true;
    }
    if env_truthy("GHNT_ALLOW_LAN_MCP") {
        cfg.mcp.allow_lan = true;
    }
    if env_truthy("GHNT_NO_OTLP") {
        cfg.otlp.enabled = false;
    }
    if env_truthy("GHNT_ALLOW_LAN_OTLP") {
        cfg.otlp.allow_lan = true;
    }
    if cfg.auth.bearer_token_env.is_empty()
        && env::var("GHNT_AUTH_TOKEN")
            .ok()
            .is_some_and(|v| !v.trim().is_empty())
    {
        cfg.auth.bearer_token_env = "GHNT_AUTH_TOKEN".to_string();
    }
    if cfg.auth.bearer_token_file.is_none() {
        if let Ok(tf) = env::var("GHNT_AUTH_TOKEN_FILE") {
            if !tf.trim().is_empty() {
                cfg.auth.bearer_token_file = Some(expand_tilde(tf.trim()));
            }
        }
    }
    if cfg.auth.basic_auth_env.is_empty()
        && env::var("GHNT_BASIC_AUTH")
            .ok()
            .is_some_and(|v| !v.trim().is_empty())
    {
        cfg.auth.basic_auth_env = "GHNT_BASIC_AUTH".to_string();
    }

    Ok(cfg)
}

fn env_truthy(key: &str) -> bool {
    env::var(key)
        .ok()
        .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn runtime_api_key_file_skips_comments_and_blank_lines() {
        let mut tmp = tempfile::NamedTempFile::new().unwrap();
        writeln!(tmp, "# router key comment").unwrap();
        writeln!(tmp).unwrap();
        writeln!(tmp, "  sk-router-test-123  ").unwrap();
        writeln!(tmp, "sk-second-ignored").unwrap();

        let rc = RuntimeConfig {
            kind: "llamacpp".to_string(),
            url: "http://127.0.0.1:8080".to_string(),
            name: "llama".to_string(),
            timeout_s: 0.6,
            probe_slots: false,
            api_key_env: String::new(),
            api_key_file: Some(tmp.path().to_path_buf()),
        };
        assert_eq!(rc.resolve_api_key().as_deref(), Some("sk-router-test-123"));
    }

    #[test]
    fn load_config_parses_runtime_api_key_fields() {
        let mut tmp = tempfile::NamedTempFile::new().unwrap();
        writeln!(
            tmp,
            r#"
[[runtimes]]
name = "llama"
kind = "llamacpp"
url = "http://127.0.0.1:8080"
api_key_env = "MY_LLAMA_KEY"
api_key_file = "/tmp/llama.key"
"#
        )
        .unwrap();
        let cfg = load_config(Some(tmp.path())).unwrap();
        assert_eq!(cfg.runtimes.len(), 1);
        assert_eq!(cfg.runtimes[0].api_key_env, "MY_LLAMA_KEY");
        assert_eq!(
            cfg.runtimes[0].api_key_file,
            Some(PathBuf::from("/tmp/llama.key"))
        );
    }
}
