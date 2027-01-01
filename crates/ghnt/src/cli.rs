//! CLI entrypoint for GHNT (`serve`, `demo`, `export`, `ingest`, `stats`, `statusline`, `init`).

use crate::adapters::hardware::HardwareProber;
use crate::adapters::RuntimeCoordinator;
use crate::agents::{discover_installed_agents, AgentKind};
use crate::bench::export::{
    fmt_gb, fmt_ms, fmt_tps, to_comparison_markdown, to_portable_json, to_reddit_markdown,
};
use crate::bench::harness::{build_dry_run_plan, run_harness_benchmark, HarnessBenchOptions};
use crate::bench::import::parse_import_bytes;
use crate::bench::runner::{BenchCoordinator, BenchPolicy};
use crate::bench::{
    BenchLeaderboardQuery, BenchListFilter, BenchRunRequest, CaptureSessionRequest,
};
use crate::config::{
    default_config_path, expand_tilde, load_config, GhntConfig, ProxyRouteConfig, RuntimeConfig,
    SourceConfig,
};
use crate::demo::{demo_config, seed_demo_store, DemoRuntimeEngine};
use crate::mcp::{render_client_config, run_mcp_stdio, McpContext, RuntimeSource};
use crate::pricing::{
    default_prices_path, load_price_catalog, resolve_model_price_with_catalog, sync_prices,
    PriceSource, BUNDLED_SNAPSHOT_DATE,
};
use crate::render::render_export_html;
use crate::server::serve_dashboard;
use crate::service::{
    install_service, service_status, uninstall_service, ServiceSpec, ServiceTarget,
};
use crate::store::{format_date, CaptureSessionError, QueryFilter, SnapshotOpts, UsageStore};
use crate::tui::run_top;
use clap::{Args, Parser, Subcommand};
use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

const STARTER_TOML: &str = r#"# GHNT configuration (https://github.com/TschangoMP/ghnt)

[server]
host = "127.0.0.1"
port = 8963
poll_interval = 1.0
auto_discover = true

[display]
# "auto" detects your system timezone automatically
timezone = "auto"
currency = "USD"
currency_symbol = "$"
fx_per_usd = 1.0

[proxy]
enabled = false
host = "127.0.0.1"
port = 8964
upstream = "http://127.0.0.1:11434"
default_client = "proxy"

[hardware]
enabled = true
nvidia_smi = true
host_proc = true

# Explicit runtime adapters (leave commented to auto-discover running local engines):
# [[runtimes]]
# kind = "ollama"
# url = "http://127.0.0.1:11434"
"#;

#[derive(Parser)]
#[command(
    name = "ghnt",
    version,
    about = "Observability and benchmarking dashboard for local and hybrid LLMs."
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Commands,
}

#[derive(Args, Clone)]
pub struct CommonDataArgs {
    /// Path to ghnt.toml (default: ~/.config/ghnt/ghnt.toml)
    #[arg(long)]
    pub config: Option<PathBuf>,
    /// SQLite WAL store path (default: ~/.local/state/ghnt/ghnt.db)
    #[arg(long)]
    pub db: Option<PathBuf>,
    /// Use in-memory SQLite only
    #[arg(long)]
    pub no_db: bool,
    /// Display timezone (default: auto, or IANA zone like UTC or America/New_York)
    #[arg(long)]
    pub tz: Option<String>,
    /// Read-only JSONL log file to tail ([NAME=]PATH, repeatable)
    #[arg(long, value_name = "[NAME=]PATH")]
    pub jsonl: Vec<String>,
    /// Live engine probe (KIND=URL, e.g. ollama=http://127.0.0.1:11434, repeatable)
    #[arg(long, value_name = "KIND=URL")]
    pub runtime: Vec<String>,
}

#[derive(Subcommand)]
pub enum Commands {
    /// Run live HTTP + SSE dashboard (and optional OpenAI-compatible reverse proxy)
    Serve {
        #[command(flatten)]
        common: CommonDataArgs,
        #[arg(long)]
        host: Option<String>,
        #[arg(long)]
        port: Option<u16>,
        #[arg(long)]
        poll: Option<f64>,
        /// Disable live runtime/hardware polling
        #[arg(long)]
        no_probe: bool,
        /// Disable automatic local engine discovery
        #[arg(long)]
        no_discover: bool,
        /// Also scan installed native coding-agent logs (Claude Code, OpenCode, Codex, Mistral Vibe)
        #[arg(long)]
        scan_agents: bool,
        /// Enable transparent OpenAI-compatible proxy forwarding to this base URL
        #[arg(long)]
        upstream: Option<String>,
        /// Hybrid multi-upstream proxy route ([NAME@]PATTERN=URL, e.g. claude-*=https://api.anthropic.com, repeatable)
        #[arg(long, value_name = "[NAME@]PATTERN=URL")]
        proxy_route: Vec<String>,
        /// Proxy listen port (default: 8964)
        #[arg(long)]
        proxy_port: Option<u16>,
        /// Proxy bind host (default: 127.0.0.1)
        #[arg(long)]
        proxy_host: Option<String>,
        /// Disable triggering benchmarks over HTTP (POST /api/bench/run)
        #[arg(long)]
        no_bench_trigger: bool,
        /// Disable all HTTP benchmark mutations (run/cancel/delete)
        #[arg(long)]
        read_only: bool,
        /// Allow HTTP benchmark mutations when bound to a non-loopback address
        #[arg(long)]
        allow_lan_bench: bool,
        /// Disable the Streamable HTTP MCP endpoint (`POST /mcp`)
        #[arg(long)]
        no_mcp: bool,
        /// Opt-in: allow MCP HTTP clients on `/mcp` to run/cancel benchmarks and capture sessions
        #[arg(long)]
        mcp_allow_bench: bool,
        /// Allow `/mcp` when bound to a non-loopback address
        #[arg(long)]
        allow_lan_mcp: bool,
        /// Disable the OTLP/HTTP GenAI receiver (`POST /v1/traces`, `POST /v1/logs`)
        #[arg(long)]
        no_otlp: bool,
        /// Allow OTLP/HTTP ingest on non-loopback binds
        #[arg(long)]
        allow_lan_otlp: bool,
        /// Environment variable name holding Bearer token for LAN auth (auto-reads GHNT_AUTH_TOKEN if set)
        #[arg(long, value_name = "ENV_VAR")]
        auth_token_env: Option<String>,
        /// Path to file containing Bearer token for LAN auth (chmod 600 recommended)
        #[arg(long, value_name = "PATH")]
        auth_token_file: Option<PathBuf>,
        /// Environment variable name holding HTTP Basic Auth `user:password` (auto-reads GHNT_BASIC_AUTH if set)
        #[arg(long, value_name = "ENV_VAR")]
        basic_auth_env: Option<String>,
        /// Do not require auth on the embedded proxy port even when dashboard auth is configured
        #[arg(long)]
        no_proxy_auth: bool,
        /// Allow unauthenticated GET /health returning minimal `{"ok":true}` when auth is enabled
        #[arg(long)]
        public_health: bool,
        /// Run with synthetic demo history and live traffic
        #[arg(long)]
        demo: bool,
    },
    /// Run MCP (Model Context Protocol) server over stdio for LLMs and coding agents
    Mcp {
        #[command(flatten)]
        common: CommonDataArgs,
        /// Opt-in: allow MCP clients to run/cancel local benchmarks and capture sessions (read-only by default)
        #[arg(long)]
        allow_bench: bool,
        /// Disable live hardware and runtime engine probing (SQLite telemetry only)
        #[arg(long)]
        no_probe: bool,
        /// Disable automatic local engine discovery
        #[arg(long)]
        no_discover: bool,
        /// Run with seeded synthetic demo history and simulated live GPU/runtime
        #[arg(long)]
        demo: bool,
        /// Print ready-to-paste MCP client configuration (claude, cursor, opencode, codex, http, all) and exit
        #[arg(long, num_args = 0..=1, default_missing_value = "all", value_name = "CLIENT")]
        print_config: Option<String>,
    },
    /// Launch zero-setup live dashboard with synthetic local-LLM telemetry
    Demo {
        #[arg(long, default_value = "127.0.0.1")]
        host: String,
        #[arg(long, default_value_t = 8963)]
        port: u16,
        #[arg(long, default_value_t = 1.0)]
        poll: f64,
    },
    /// Write a self-contained zero-CDN single-file offline HTML report
    Export {
        #[command(flatten)]
        common: CommonDataArgs,
        #[arg(long, default_value = "ghnt-report.html")]
        out: PathBuf,
        /// Seed deterministic synthetic demo telemetry instead of reading local SQLite data
        #[arg(long)]
        demo: bool,
    },
    /// Sync configured JSONL logs into SQLite and exit
    Ingest {
        #[command(flatten)]
        common: CommonDataArgs,
    },
    /// Scan native coding-agent logs (Claude Code, OpenCode, Codex CLI, Mistral Vibe) read-only into SQLite
    Scan {
        #[command(flatten)]
        common: CommonDataArgs,
        /// Comma-separated agent filter (claude,opencode,codex,vibe); default: auto-discover all installed
        #[arg(long)]
        agents: Option<String>,
        /// Emit machine-readable JSON report
        #[arg(long)]
        json: bool,
    },
    /// Launch interactive live terminal dashboard (ratatui TUI, zero browser needed)
    Top {
        #[command(flatten)]
        common: CommonDataArgs,
        #[arg(long, default_value = "24h")]
        range: String,
        #[arg(long)]
        no_probe: bool,
        #[arg(long)]
        no_discover: bool,
        #[arg(long)]
        demo: bool,
    },
    /// Run, inspect, rank, capture, import, and export standardized model benchmarks (`ghnt bench run|list|best|capture|import|harness|export|delete`)
    Bench {
        #[command(subcommand)]
        action: Box<BenchCommands>,
    },
    /// Database maintenance commands (`ghnt db compact`, `ghnt db stats`)
    Db {
        #[command(subcommand)]
        action: DbCommands,
    },
    /// Reference cloud pricing commands (`ghnt prices sync`, `ghnt prices show`)
    Prices {
        #[command(subcommand)]
        action: PricesCommands,
    },
    /// Print terminal usage, cache, speed, and local-vs-cloud savings summary
    Stats {
        #[command(flatten)]
        common: CommonDataArgs,
        #[arg(long, default_value = "24h")]
        range: String,
        #[arg(long)]
        model: Option<String>,
        #[arg(long)]
        client: Option<String>,
        /// Emit machine-readable JSON
        #[arg(long)]
        json: bool,
    },
    /// Print a compact single-line telemetry summary for tmux / shell / agent statuslines
    Statusline {
        #[command(flatten)]
        common: CommonDataArgs,
        #[arg(long, default_value = "24h")]
        range: String,
    },
    /// Write a starter ghnt.toml config file
    Init {
        #[arg(long)]
        out: Option<PathBuf>,
        #[arg(long)]
        force: bool,
    },
    /// Install, inspect, or remove a user-level background service (Linux systemd / macOS launchd)
    Service {
        #[command(subcommand)]
        action: ServiceCommands,
    },
}

#[derive(Subcommand)]
pub enum ServiceCommands {
    /// Install and enable user-level ghnt service (systemd --user on Linux, launchd LaunchAgent on macOS)
    Install {
        /// Service manager target (`systemd` or `launchd`; defaults to current OS)
        #[arg(long)]
        target: Option<String>,
        /// Explicit path to `ghnt` executable (defaults to current binary)
        #[arg(long)]
        bin: Option<PathBuf>,
        /// Optional `--config` path passed to `ghnt serve`
        #[arg(long)]
        config: Option<PathBuf>,
        /// Optional `--host` bind address passed to `ghnt serve`
        #[arg(long)]
        host: Option<String>,
        /// Optional `--port` passed to `ghnt serve`
        #[arg(long)]
        port: Option<u16>,
        /// Pass `--scan-agents` to `ghnt serve`
        #[arg(long)]
        scan_agents: bool,
        /// Pass `--upstream` to `ghnt serve`
        #[arg(long)]
        upstream: Option<String>,
        /// Pass `--proxy-port` to `ghnt serve`
        #[arg(long)]
        proxy_port: Option<u16>,
        /// Optional EnvironmentFile path (systemd) holding GHNT_AUTH_TOKEN / API keys (chmod 600)
        #[arg(long)]
        env_file: Option<PathBuf>,
        /// Override destination unit file path
        #[arg(long)]
        out: Option<PathBuf>,
        /// Preview unit file without writing or enabling
        #[arg(long)]
        dry_run: bool,
        /// Write unit file without calling systemctl/launchctl enable
        #[arg(long)]
        no_enable: bool,
        /// Overwrite existing unit file
        #[arg(long)]
        force: bool,
    },
    /// Stop, disable, and remove the user-level ghnt service
    Uninstall {
        #[arg(long)]
        target: Option<String>,
        #[arg(long)]
        out: Option<PathBuf>,
        #[arg(long)]
        dry_run: bool,
    },
    /// Show user-level service unit path and active state
    Status {
        #[arg(long)]
        target: Option<String>,
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Print the generated systemd or launchd service unit to stdout
    Print {
        #[arg(long)]
        target: Option<String>,
        #[arg(long)]
        bin: Option<PathBuf>,
        #[arg(long)]
        config: Option<PathBuf>,
        #[arg(long)]
        host: Option<String>,
        #[arg(long)]
        port: Option<u16>,
        #[arg(long)]
        scan_agents: bool,
        #[arg(long)]
        upstream: Option<String>,
        #[arg(long)]
        proxy_port: Option<u16>,
        #[arg(long)]
        env_file: Option<PathBuf>,
    },
}

#[derive(Subcommand)]
pub enum BenchCommands {
    /// Run a standardized synthetic engine/model benchmark (direct API or simulated agent-cache suite)
    Run {
        #[command(flatten)]
        common: CommonDataArgs,
        /// Built-in suite ID (`quick`, `standard`, `context-sweep`, or `agent-cache`)
        #[arg(long, default_value = "standard")]
        suite: String,
        /// Target runtime name (e.g. ollama, strata) or loopback OpenAI-compat URL
        #[arg(long)]
        target: Option<String>,
        /// Model identifier (auto-detected if omitted)
        #[arg(long)]
        model: Option<String>,
        /// Engine display label override
        #[arg(long)]
        engine: Option<String>,
        /// Engine version override
        #[arg(long)]
        engine_version: Option<String>,
        /// Model quantization label (e.g. MXFP4, Q4_K_M)
        #[arg(long)]
        quant: Option<String>,
        /// KV cache quantization label (e.g. fp8, q8_0)
        #[arg(long)]
        kv_quant: Option<String>,
        /// FlashAttention state (`true` or `false`)
        #[arg(long)]
        flash_attn: Option<bool>,
        /// Configured context length override
        #[arg(long)]
        context_len: Option<i64>,
        /// Speculative decoding / MTP label
        #[arg(long)]
        speculative: Option<String>,
        /// Compute backend override (e.g. CUDA, ROCm, Vulkan, Metal, CPU)
        #[arg(long)]
        backend: Option<String>,
        /// Driver/runtime version override
        #[arg(long)]
        driver_version: Option<String>,
        /// KV cache value quantization label (e.g. q4_0 for asymmetric type_k/type_v)
        #[arg(long)]
        kv_quant_v: Option<String>,
        /// Multi-GPU split mode (e.g. layer, tensor)
        #[arg(long)]
        split_mode: Option<String>,
        /// Tensor-parallel degree
        #[arg(long)]
        tensor_parallel: Option<i64>,
        /// Pipeline-parallel degree
        #[arg(long)]
        pipeline_parallel: Option<i64>,
        /// Batch size override (n_batch)
        #[arg(long)]
        n_batch: Option<i64>,
        /// Micro-batch size override (n_ubatch)
        #[arg(long)]
        n_ubatch: Option<i64>,
        /// Send `chat_template_kwargs.enable_thinking = false` and record `reasoning_mode=no_think`
        #[arg(long)]
        no_think: bool,
        /// Override repetitions per cold depth (1..=10)
        #[arg(long)]
        reps: Option<u32>,
        /// Skip depths above this prompt token count
        #[arg(long)]
        max_depth: Option<usize>,
        /// Optional short run note
        #[arg(long)]
        notes: Option<String>,
        /// Optional environment variable holding Bearer token (never persisted)
        #[arg(long)]
        api_key_env: Option<String>,
        /// Print sanitized `ghnt_bench_v1` JSON to stdout
        #[arg(long)]
        json: bool,
        /// Print Reddit/GitHub Markdown to stdout (default when neither --json nor --markdown is set)
        #[arg(long)]
        markdown: bool,
    },
    /// List recorded benchmark runs
    List {
        #[command(flatten)]
        common: CommonDataArgs,
        #[arg(long)]
        suite: Option<String>,
        #[arg(long)]
        model: Option<String>,
        #[arg(long)]
        engine: Option<String>,
        #[arg(long)]
        status: Option<String>,
        #[arg(long, default_value_t = 25)]
        limit: usize,
        #[arg(long)]
        json: bool,
    },
    /// Show Best-Of benchmark leaderboard
    Best {
        #[command(flatten)]
        common: CommonDataArgs,
        #[arg(long, default_value = "standard")]
        suite: String,
        /// Ranking metric: tg_tps, pp_tps, ttft_ms, ttfa_ms, tok_per_watt, cache_hit_pct, peak_vram_bytes
        #[arg(long, default_value = "tg_tps")]
        metric: String,
        /// Optional prompt depth filter (e.g. 512, 2048, 8192)
        #[arg(long)]
        depth: Option<i64>,
        /// Show all hardware rigs instead of only this machine
        #[arg(long)]
        all_hardware: bool,
        /// Include community runs imported via `ghnt bench import`
        #[arg(long)]
        include_imported: bool,
        #[arg(long)]
        engine: Option<String>,
        #[arg(long, default_value_t = 25)]
        limit: usize,
        #[arg(long)]
        json: bool,
    },
    /// Promote a real timed coding-harness session from SQLite into a `harness-session` benchmark
    Capture {
        #[command(flatten)]
        common: CommonDataArgs,
        /// Observed session_key from `ghnt` logs/sessions
        session_key: String,
        #[arg(long)]
        quant: Option<String>,
        #[arg(long)]
        kv_quant: Option<String>,
        #[arg(long)]
        context_len: Option<i64>,
        #[arg(long)]
        engine_version: Option<String>,
        #[arg(long)]
        notes: Option<String>,
        #[arg(long)]
        json: bool,
        #[arg(long)]
        markdown: bool,
    },
    /// Import community `ghnt_bench_v1` JSON or `llama-bench -o json` runs into SQLite
    Import {
        #[command(flatten)]
        common: CommonDataArgs,
        /// Path to JSON file (or `-` to read from stdin)
        path: String,
        #[arg(long)]
        json: bool,
    },
    /// Run a coding harness CLI against an isolated task through an ephemeral loopback proxy (CLI-only)
    Harness {
        #[command(flatten)]
        common: CommonDataArgs,
        /// Harness preset (`opencode`, `vibe`, `claude`, `hermes`, or `custom`)
        #[arg(long, default_value = "opencode")]
        cmd: String,
        /// Upstream runtime name (from ghnt.toml) or loopback OpenAI-compatible base URL
        #[arg(long, default_value = "")]
        upstream: String,
        /// Optional model override
        #[arg(long)]
        model: Option<String>,
        #[arg(long)]
        engine: Option<String>,
        #[arg(long)]
        engine_version: Option<String>,
        #[arg(long)]
        quant: Option<String>,
        #[arg(long)]
        kv_quant: Option<String>,
        #[arg(long)]
        context_len: Option<i64>,
        #[arg(long)]
        notes: Option<String>,
        /// Optional custom task prompt (defaults to built-in isolated bug-fix fixture)
        #[arg(long)]
        prompt: Option<String>,
        /// Hard timeout in seconds (10..=900)
        #[arg(long, default_value_t = 300)]
        timeout_s: u64,
        /// Optional environment variable holding upstream Bearer API key (never persisted)
        #[arg(long, default_value = "")]
        api_key_env: String,
        /// Print resolved proxy + isolated workspace plan and exit without launching the harness
        #[arg(long)]
        dry_run: bool,
        #[arg(long)]
        json: bool,
        #[arg(long)]
        markdown: bool,
        /// Optional explicit command argv after `--` (overrides preset; supports `{prompt}` placeholder)
        #[arg(last = true)]
        exec: Vec<String>,
    },
    /// Export a benchmark run as Reddit/GitHub Markdown or portable `ghnt_bench_v1` JSON
    Export {
        #[command(flatten)]
        common: CommonDataArgs,
        /// Benchmark run ID
        id: String,
        /// Output format: `markdown` or `json`
        #[arg(long, default_value = "markdown")]
        format: String,
        /// Write output to a file instead of stdout
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Compare multiple benchmark runs as a Markdown table (one column per run)
    Compare {
        #[command(flatten)]
        common: CommonDataArgs,
        /// Benchmark run IDs to compare (at least 2)
        ids: Vec<String>,
        /// Write output to a file instead of stdout
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Delete a benchmark run (and its points) from SQLite
    Delete {
        #[command(flatten)]
        common: CommonDataArgs,
        /// Benchmark run ID
        id: String,
    },
}

#[derive(Subcommand)]
pub enum DbCommands {
    /// Prune raw requests older than retention_days (preserving rollups_hour), checkpoint WAL, and VACUUM
    Compact {
        #[command(flatten)]
        common: CommonDataArgs,
        /// Override retention days (0 = vacuum only, keep all raw requests)
        #[arg(long)]
        retention_days: Option<u32>,
    },
    /// Show SQLite database sizes and row counts
    Stats {
        #[command(flatten)]
        common: CommonDataArgs,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
pub enum PricesCommands {
    /// Sync reference cloud model pricing into `~/.config/ghnt/prices.json` (default: MIT `models.dev`)
    Sync {
        /// Pricing catalog source: models.dev (MIT, default), litellm (MIT), or openrouter (user-local fetch)
        #[arg(long, default_value = "models.dev")]
        source: String,
        /// Destination file path (default: ~/.config/ghnt/prices.json)
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Inspect active pricing source or resolve one model ID's effective USD/1M reference rates
    Show {
        #[command(flatten)]
        common: CommonDataArgs,
        /// Model ID to resolve (e.g. mistral-5-nano-mxfp4, qwen3-coder:32b-q4_K_M)
        #[arg(long)]
        model: Option<String>,
        /// Emit machine-readable JSON
        #[arg(long)]
        json: bool,
    },
}

fn parse_jsonl_spec(spec: &str) -> SourceConfig {
    if let Some((name, raw_path)) = spec.split_once('=') {
        let path = expand_tilde(raw_path.trim());
        let label = if name.trim().is_empty() {
            path.file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("jsonl")
                .to_string()
        } else {
            name.trim().to_string()
        };
        SourceConfig {
            name: label,
            path,
            kind: "jsonl".to_string(),
            format: "auto".to_string(),
            field_map: BTreeMap::new(),
        }
    } else {
        let path = expand_tilde(spec.trim());
        let name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("jsonl")
            .to_string();
        SourceConfig {
            name,
            path,
            kind: "jsonl".to_string(),
            format: "auto".to_string(),
            field_map: BTreeMap::new(),
        }
    }
}

fn parse_runtime_spec(spec: &str) -> Result<RuntimeConfig, String> {
    let Some((kind, url)) = spec.split_once('=') else {
        return Err(format!(
            "expected KIND=URL for --runtime (got {spec:?}, e.g. ollama=http://127.0.0.1:11434)"
        ));
    };
    let k = kind.trim().to_ascii_lowercase();
    Ok(RuntimeConfig {
        name: k.clone(),
        kind: k,
        url: url.trim().trim_end_matches('/').to_string(),
        timeout_s: 0.6,
        probe_slots: false,
        api_key_env: String::new(),
        api_key_file: None,
    })
}

fn parse_proxy_route_spec(spec: &str, idx: usize) -> Result<ProxyRouteConfig, String> {
    let Some((lhs, raw_url)) = spec.split_once('=') else {
        return Err(format!(
            "expected [NAME@]PATTERN=URL for --proxy-route (got {spec:?}, e.g. claude-*=https://api.anthropic.com)"
        ));
    };
    let url = raw_url.trim().trim_end_matches('/').to_string();
    if url.is_empty() {
        return Err(format!("empty URL in --proxy-route {spec:?}"));
    }
    let (name, pattern) = if let Some((n, p)) = lhs.split_once('@') {
        (n.trim().to_string(), p.trim().to_string())
    } else {
        let p = lhs.trim().to_string();
        let derived = p
            .trim_matches('*')
            .trim_matches('/')
            .trim_matches('-')
            .to_string();
        let n = if derived.is_empty() {
            format!("route-{}", idx + 1)
        } else {
            derived
        };
        (n, p)
    };
    let mut models = Vec::new();
    let mut paths = Vec::new();
    let mut default = false;
    if pattern == "*" || pattern.is_empty() {
        default = true;
    } else if pattern.starts_with('/') {
        paths.push(pattern);
    } else {
        for part in pattern.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            models.push(part.to_string());
        }
    }
    Ok(ProxyRouteConfig {
        engine: name.clone(),
        name,
        upstream: url,
        models,
        paths,
        default,
        ..Default::default()
    })
}

fn load_with_overrides(common: &CommonDataArgs) -> Result<GhntConfig, String> {
    let mut cfg = load_config(common.config.as_deref())?;
    if let Some(ref db) = common.db {
        cfg.db_path = Some(expand_tilde(&db.to_string_lossy()));
        cfg.in_memory = false;
    }
    if common.no_db {
        cfg.in_memory = true;
    }
    if let Some(ref tz) = common.tz {
        cfg.timezone = tz.clone();
    }
    for spec in &common.jsonl {
        cfg.sources.push(parse_jsonl_spec(spec));
    }
    for spec in &common.runtime {
        cfg.runtimes.push(parse_runtime_spec(spec)?);
    }
    Ok(cfg)
}

fn fmt_tok(n: i64) -> String {
    let f = n as f64;
    if f >= 1e9 {
        format!("{:.2}B", f / 1e9)
    } else if f >= 1e6 {
        format!("{:.1}M", f / 1e6)
    } else if f >= 1e3 {
        format!("{:.1}K", f / 1e3)
    } else {
        n.to_string()
    }
}

fn fmt_money(sym: &str, v: f64) -> String {
    if v > 0.0 && v < 1.0 {
        format!("{sym}{v:.3}")
    } else {
        format!("{sym}{v:.2}")
    }
}

pub async fn run(cli: Cli) -> i32 {
    match cli.command {
        Commands::Init { out, force } => {
            let target = out
                .map(|p| expand_tilde(&p.to_string_lossy()))
                .unwrap_or_else(default_config_path);
            if target.exists() && !force {
                eprintln!(
                    "error: {} already exists (pass --force to overwrite)",
                    target.display()
                );
                return 2;
            }
            if let Some(parent) = target.parent() {
                if let Err(e) = fs::create_dir_all(parent) {
                    eprintln!("error: {e}");
                    return 1;
                }
            }
            if let Err(e) = fs::write(&target, STARTER_TOML) {
                eprintln!("error: {e}");
                return 1;
            }
            println!("wrote {}", target.display());
            0
        }
        Commands::Demo { host, port, poll } => {
            let cfg = demo_config(host, port, poll);
            match serve_dashboard(cfg, true, true).await {
                Ok(()) => 0,
                Err(e) => {
                    eprintln!("error: {e}");
                    1
                }
            }
        }
        Commands::Ingest { common } => match load_with_overrides(&common) {
            Ok(cfg) => match UsageStore::open(&cfg, false) {
                Ok(store) => {
                    println!(
                        "ingested into {} ({} total requests, {} skipped lines)",
                        store.db_path_display(),
                        store.total_records(),
                        store.skipped_lines()
                    );
                    0
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    1
                }
            },
            Err(e) => {
                eprintln!("error: {e}");
                2
            }
        },
        Commands::Scan {
            common,
            agents,
            json,
        } => match load_with_overrides(&common) {
            Ok(cfg) => match UsageStore::open(&cfg, false) {
                Ok(store) => {
                    let targets = if let Some(raw_list) = agents {
                        let mut v = Vec::new();
                        for part in raw_list.split(',') {
                            if let Some(k) = AgentKind::from_str_opt(part) {
                                let p = k.default_path();
                                if p.exists() {
                                    v.push((k, p));
                                }
                            } else if !part.trim().is_empty() {
                                eprintln!("error: unknown agent {:?} (expected claude, opencode, codex, vibe)", part.trim());
                                return 2;
                            }
                        }
                        v
                    } else {
                        discover_installed_agents()
                    };
                    let reports = store.scan_native_agents(&targets);
                    if json {
                        let out: Vec<serde_json::Value> = reports
                            .iter()
                            .map(|r| {
                                serde_json::json!({
                                    "agent": r.agent,
                                    "path": r.path.display().to_string(),
                                    "scanned": r.scanned_records,
                                    "inserted": r.inserted_records,
                                    "error": r.error,
                                })
                            })
                            .collect();
                        println!("{}", serde_json::to_string_pretty(&out).unwrap_or_default());
                        return 0;
                    }
                    if reports.is_empty() {
                        println!("no installed coding-agent logs found (checked Claude Code, OpenCode, Codex CLI, Mistral Vibe)");
                        return 0;
                    }
                    let mut total_ins = 0usize;
                    for r in &reports {
                        total_ins += r.inserted_records;
                        if let Some(ref err) = r.error {
                            eprintln!("  {:<10} error: {err} ({})", r.agent, r.path.display());
                        } else {
                            println!(
                                "  {:<10} {:>5} scanned · {:>5} new  ({})",
                                r.agent,
                                r.scanned_records,
                                r.inserted_records,
                                r.path.display()
                            );
                        }
                    }
                    println!(
                        "db: {} ({} total requests, +{} new)",
                        store.db_path_display(),
                        store.total_records(),
                        total_ins
                    );
                    0
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    1
                }
            },
            Err(e) => {
                eprintln!("error: {e}");
                2
            }
        },
        Commands::Top {
            common,
            range,
            no_probe,
            no_discover,
            demo,
        } => {
            if demo {
                let dcfg = demo_config("127.0.0.1".into(), 8963, 1.0);
                return match run_top(dcfg, &range, true, true).await {
                    Ok(()) => 0,
                    Err(e) => {
                        eprintln!("error: {e}");
                        1
                    }
                };
            }
            match load_with_overrides(&common) {
                Ok(mut cfg) => {
                    if no_discover {
                        cfg.auto_discover = false;
                    }
                    match run_top(cfg, &range, false, !no_probe).await {
                        Ok(()) => 0,
                        Err(e) => {
                            eprintln!("error: {e}");
                            1
                        }
                    }
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    2
                }
            }
        }
        Commands::Bench { action } => run_bench_cli(*action).await,
        Commands::Db { action } => match action {
            DbCommands::Compact {
                common,
                retention_days,
            } => match load_with_overrides(&common) {
                Ok(cfg) => {
                    let days = retention_days.unwrap_or(cfg.retention_days);
                    match UsageStore::open(&cfg, false).and_then(|s| s.compact(days)) {
                        Ok(rep) => {
                            println!(
                                "compacted (retention={}d): pruned {} requests, {} hw_samples; {} hourly rollups preserved; {:.1} KiB -> {:.1} KiB",
                                rep.retention_days,
                                rep.pruned_requests,
                                rep.pruned_hw_samples,
                                rep.rollups_preserved,
                                rep.bytes_before as f64 / 1024.0,
                                rep.bytes_after as f64 / 1024.0,
                            );
                            0
                        }
                        Err(e) => {
                            eprintln!("error: {e}");
                            1
                        }
                    }
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    2
                }
            },
            DbCommands::Stats { common, json } => match load_with_overrides(&common) {
                Ok(cfg) => match UsageStore::open(&cfg, false).and_then(|s| s.db_stats()) {
                    Ok(st) => {
                        if json {
                            println!("{}", serde_json::to_string_pretty(&st).unwrap_or_default());
                        } else {
                            println!("GHNT DB: {}", st.db_path);
                            println!(
                                "  Size:     {:.1} KiB main + {:.1} KiB WAL",
                                st.size_bytes as f64 / 1024.0,
                                st.wal_bytes as f64 / 1024.0
                            );
                            println!(
                                "  Rows:     {} requests · {} rollups_hour · {} hw_samples · {} cursors · {} bench_runs ({} points)",
                                st.requests,
                                st.rollups_hour,
                                st.hw_samples,
                                st.cursors,
                                st.bench_runs,
                                st.bench_points
                            );
                        }
                        0
                    }
                    Err(e) => {
                        eprintln!("error: {e}");
                        1
                    }
                },
                Err(e) => {
                    eprintln!("error: {e}");
                    2
                }
            },
        },
        Commands::Prices { action } => match action {
            PricesCommands::Sync { source, out } => match PriceSource::parse(&source) {
                Ok(src) => {
                    let target = out
                        .map(|p| expand_tilde(&p.to_string_lossy()))
                        .unwrap_or_else(default_prices_path);
                    match sync_prices(src, &target).await {
                        Ok(cat) => {
                            println!(
                                "synced {} model entries from {} ({}) -> {}",
                                cat.models.len(),
                                cat.source,
                                cat.license,
                                target.display()
                            );
                            0
                        }
                        Err(e) => {
                            eprintln!("error: {e}");
                            1
                        }
                    }
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    2
                }
            },
            PricesCommands::Show {
                common,
                model,
                json,
            } => match load_with_overrides(&common) {
                Ok(cfg) => {
                    let p_path = cfg.cost.resolved_prices_path();
                    let synced = load_price_catalog(&p_path);
                    if let Some(mid) = model {
                        let resolved = resolve_model_price_with_catalog(
                            &mid,
                            &cfg.cost.mappings,
                            synced.as_ref(),
                        );
                        if json {
                            println!(
                                "{}",
                                serde_json::to_string_pretty(&serde_json::json!({
                                    "model": mid,
                                    "price": resolved,
                                }))
                                .unwrap_or_default()
                            );
                            return 0;
                        }
                        match resolved {
                            Some(p) => {
                                println!("{mid} -> {}", p.reference);
                                println!(
                                    "  Input:  ${:.4} / 1M · Cached: ${:.4} / 1M{} · Output: ${:.4} / 1M",
                                    p.input_per_1m,
                                    p.cached,
                                    if p.cached_fallback { " (same as in)" } else { "" },
                                    p.out
                                );
                            }
                            None => println!("{mid}: unmapped (no reference price found)"),
                        }
                        return 0;
                    }
                    let summary = serde_json::json!({
                        "prices_file": p_path.display().to_string(),
                        "synced": synced.as_ref().map(|c| serde_json::json!({
                            "source": c.source,
                            "license": c.license,
                            "synced_at": c.synced_at,
                            "entries": c.models.len(),
                        })),
                        "explicit_overrides": cfg.cost.mappings.len(),
                        "fallback_snapshot": BUNDLED_SNAPSHOT_DATE,
                    });
                    if json {
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&summary).unwrap_or_default()
                        );
                    } else if let Some(ref cat) = synced {
                        println!(
                            "GHNT Pricing: {} ({}) · {} entries · synced {}",
                            cat.source,
                            cat.license,
                            cat.models.len(),
                            cat.synced_at
                        );
                        println!("  Cache file: {}", p_path.display());
                        println!("  Explicit overrides: {}", cfg.cost.mappings.len());
                    } else {
                        println!(
                            "GHNT Pricing: bundled offline fallback ({BUNDLED_SNAPSHOT_DATE})"
                        );
                        println!("  Sync full MIT catalog: ghnt prices sync");
                        println!("  Explicit overrides: {}", cfg.cost.mappings.len());
                    }
                    0
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    2
                }
            },
        },
        Commands::Export { common, out, demo } => {
            let (store, opts) = if demo {
                let dcfg = demo_config("127.0.0.1".into(), 8963, 1.0);
                let store = match UsageStore::open(&dcfg, true) {
                    Ok(s) => s,
                    Err(e) => {
                        eprintln!("error: {e}");
                        return 1;
                    }
                };
                if let Err(e) = seed_demo_store(&store, 320, 72, 42) {
                    eprintln!("error: {e}");
                    return 1;
                }
                let mut eng = DemoRuntimeEngine::new(7);
                let (rt, _) = eng.tick();
                let recent = store.recent_window_stats(Some(rt.ts), 300).ok();
                (
                    store,
                    SnapshotOpts {
                        live: false,
                        live_runtime: Some(rt),
                        demo: true,
                        recent,
                        ..Default::default()
                    },
                )
            } else {
                let cfg = match load_with_overrides(&common) {
                    Ok(c) => c,
                    Err(e) => {
                        eprintln!("error: {e}");
                        return 2;
                    }
                };
                match UsageStore::open(&cfg, false) {
                    Ok(s) => (s, SnapshotOpts::default()),
                    Err(e) => {
                        eprintln!("error: {e}");
                        return 1;
                    }
                }
            };
            match store.snapshot(opts) {
                Ok(payload) => match render_export_html(&payload) {
                    Ok(html) => {
                        if let Some(parent) = out.parent() {
                            if !parent.as_os_str().is_empty() {
                                let _ = fs::create_dir_all(parent);
                            }
                        }
                        if let Err(e) = fs::write(&out, &html) {
                            eprintln!("error: {e}");
                            return 1;
                        }
                        let span = match (payload.min_ts, payload.max_ts) {
                            (Some(a), Some(b)) if !payload.records.is_empty() => {
                                format!(
                                    "{} -> {}",
                                    format_date(a, store.timezone()),
                                    format_date(b, store.timezone())
                                )
                            }
                            _ => "empty".to_string(),
                        };
                        println!(
                            "wrote {} ({} requests, {} models, {} harnesses, {}, {} KiB)",
                            out.display(),
                            payload.records.len(),
                            payload.models.len(),
                            payload.clients.len(),
                            span,
                            html.len() / 1024
                        );
                        0
                    }
                    Err(e) => {
                        eprintln!("error: {e}");
                        1
                    }
                },
                Err(e) => {
                    eprintln!("error: {e}");
                    1
                }
            }
        }
        Commands::Stats {
            common,
            range,
            model,
            client,
            json,
        } => match load_with_overrides(&common) {
            Ok(cfg) => match UsageStore::open(&cfg, false) {
                Ok(store) => {
                    let filter = QueryFilter {
                        range: Some(range.clone()),
                        model,
                        client,
                        ..Default::default()
                    };
                    let Ok(summary) = store.query_summary(&filter) else {
                        eprintln!("error: failed querying summary");
                        return 1;
                    };
                    let models = store.query_breakdown(&filter, "model").unwrap_or_default();
                    if json {
                        let out = serde_json::json!({
                            "range": range,
                            "summary": summary,
                            "models": models,
                        });
                        println!("{}", serde_json::to_string_pretty(&out).unwrap_or_default());
                        return 0;
                    }
                    let c = &summary.current;
                    let sym = &summary.currency_symbol;
                    println!("GHNT stats ({range}) — db: {}", store.db_path_display());
                    println!("  Requests:  {} ({} ok, {} err)", c.reqs, c.ok, c.errs);
                    println!(
                        "  Tokens:    {} total ({} prompt, {} output, {} cached{})",
                        fmt_tok(c.total_tokens),
                        fmt_tok(c.input_tokens),
                        fmt_tok(c.output_tokens),
                        fmt_tok(c.cached_tokens),
                        c.cache_rate
                            .map(|r| format!(" / {:.1}%", r * 100.0))
                            .unwrap_or_default()
                    );
                    println!(
                        "  Speed:     decode p50 {} · TTFT p50 {} · 1st-out p50 {}",
                        c.decode_p50
                            .map(|v| format!("{v:.1} t/s"))
                            .unwrap_or_else(|| "—".into()),
                        c.ttft_p50
                            .map(|v| format!("{v:.2}s"))
                            .unwrap_or_else(|| "—".into()),
                        c.ttfa_p50
                            .map(|v| format!("{v:.2}s"))
                            .unwrap_or_else(|| "—".into()),
                    );
                    println!(
                        "  Est. cloud: {} ({:.0}% tok mapped, reference rates)",
                        c.cloud_cost
                            .map(|v| fmt_money(sym, v))
                            .unwrap_or_else(|| "unmapped".into()),
                        c.cloud_mapped_share * 100.0
                    );
                    if !models.is_empty() {
                        println!("\n  Top Models:");
                        for m in models.iter().take(6) {
                            println!(
                                "    {:<28} {:>5} req  {:>8} tok  {:>6} cache  {}",
                                m.key,
                                m.reqs,
                                fmt_tok(m.total_tokens),
                                m.cache_rate
                                    .map(|r| format!("{:.1}%", r * 100.0))
                                    .unwrap_or_else(|| "—".into()),
                                m.cloud_cost
                                    .map(|v| fmt_money(sym, v))
                                    .unwrap_or_else(|| "—".into())
                            );
                        }
                    }
                    0
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    1
                }
            },
            Err(e) => {
                eprintln!("error: {e}");
                2
            }
        },
        Commands::Statusline { common, range } => match load_with_overrides(&common) {
            Ok(cfg) => match UsageStore::open(&cfg, false) {
                Ok(store) => {
                    let filter = QueryFilter {
                        range: Some(range.clone()),
                        ..Default::default()
                    };
                    match store.query_summary(&filter) {
                        Ok(s) => {
                            let c = &s.current;
                            let cache = c
                                .cache_rate
                                .map(|r| format!("{:.0}% cache", r * 100.0))
                                .unwrap_or_else(|| "0% cache".into());
                            let dec = c
                                .decode_p50
                                .map(|v| format!("{v:.0}t/s"))
                                .unwrap_or_else(|| "—".into());
                            let cost = c
                                .cloud_cost
                                .map(|v| {
                                    format!(" · {} est. cloud", fmt_money(&s.currency_symbol, v))
                                })
                                .unwrap_or_default();
                            println!(
                                "GHNT {range}: {} tok · {} req · {cache} · {dec}{cost}",
                                fmt_tok(c.total_tokens),
                                c.reqs
                            );
                            0
                        }
                        Err(e) => {
                            eprintln!("error: {e}");
                            1
                        }
                    }
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    1
                }
            },
            Err(e) => {
                eprintln!("error: {e}");
                2
            }
        },
        Commands::Serve {
            common,
            host,
            port,
            poll,
            no_probe,
            no_discover,
            scan_agents,
            upstream,
            proxy_route,
            proxy_port,
            proxy_host,
            no_bench_trigger,
            read_only,
            allow_lan_bench,
            no_mcp,
            mcp_allow_bench,
            allow_lan_mcp,
            no_otlp,
            allow_lan_otlp,
            auth_token_env,
            auth_token_file,
            basic_auth_env,
            no_proxy_auth,
            public_health,
            demo,
        } => match load_with_overrides(&common) {
            Ok(mut cfg) => {
                if let Some(ref var) = auth_token_env {
                    cfg.auth.bearer_token_env = var.trim().to_string();
                }
                if let Some(ref tf) = auth_token_file {
                    cfg.auth.bearer_token_file = Some(expand_tilde(&tf.to_string_lossy()));
                }
                if let Some(ref var) = basic_auth_env {
                    cfg.auth.basic_auth_env = var.trim().to_string();
                }
                if no_proxy_auth {
                    cfg.auth.protect_proxy = false;
                }
                if public_health {
                    cfg.auth.public_health = true;
                }
                if no_otlp {
                    cfg.otlp.enabled = false;
                }
                if allow_lan_otlp {
                    cfg.otlp.allow_lan = true;
                }
                if demo {
                    let mut dcfg = demo_config(
                        host.unwrap_or(cfg.host),
                        port.unwrap_or(cfg.port),
                        poll.unwrap_or(cfg.poll_interval),
                    );
                    dcfg.mcp = cfg.mcp.clone();
                    dcfg.otlp = cfg.otlp.clone();
                    dcfg.auth = cfg.auth.clone();
                    if no_bench_trigger {
                        dcfg.bench.allow_http_trigger = false;
                    }
                    if read_only {
                        dcfg.bench.read_only = true;
                    }
                    if allow_lan_bench {
                        dcfg.bench.allow_lan_bench = true;
                    }
                    if no_mcp {
                        dcfg.mcp.enabled = false;
                    }
                    if mcp_allow_bench {
                        dcfg.mcp.allow_bench = true;
                    }
                    if allow_lan_mcp {
                        dcfg.mcp.allow_lan = true;
                    }
                    return match serve_dashboard(dcfg, true, true).await {
                        Ok(()) => 0,
                        Err(e) => {
                            eprintln!("error: {e}");
                            1
                        }
                    };
                }
                if let Some(h) = host {
                    cfg.host = h;
                }
                if let Some(p) = port {
                    cfg.port = p;
                }
                if let Some(pi) = poll {
                    cfg.poll_interval = pi.max(0.2);
                }
                if no_discover {
                    cfg.auto_discover = false;
                }
                if scan_agents {
                    cfg.scan_agents = true;
                }
                if let Some(up) = upstream {
                    cfg.proxy.upstream = up.trim().trim_end_matches('/').to_string();
                    cfg.proxy.enabled = true;
                }
                for (i, raw_spec) in proxy_route.iter().enumerate() {
                    match parse_proxy_route_spec(raw_spec, i) {
                        Ok(r) => {
                            cfg.proxy.routes.push(r);
                            cfg.proxy.enabled = true;
                        }
                        Err(e) => {
                            eprintln!("error: {e}");
                            return 2;
                        }
                    }
                }
                if let Some(pp) = proxy_port {
                    cfg.proxy.port = pp;
                }
                if let Some(ph) = proxy_host {
                    cfg.proxy.host = ph;
                }
                if no_bench_trigger {
                    cfg.bench.allow_http_trigger = false;
                }
                if read_only {
                    cfg.bench.read_only = true;
                }
                if allow_lan_bench {
                    cfg.bench.allow_lan_bench = true;
                }
                if no_mcp {
                    cfg.mcp.enabled = false;
                }
                if mcp_allow_bench {
                    cfg.mcp.allow_bench = true;
                }
                if allow_lan_mcp {
                    cfg.mcp.allow_lan = true;
                }
                match serve_dashboard(cfg, !no_probe, false).await {
                    Ok(()) => 0,
                    Err(e) => {
                        eprintln!("error: {e}");
                        1
                    }
                }
            }
            Err(e) => {
                eprintln!("error: {e}");
                2
            }
        },
        Commands::Service { action } => run_service_cli(action),
        Commands::Mcp {
            common,
            allow_bench,
            no_probe,
            no_discover,
            demo,
            print_config,
        } => {
            if let Some(client) = print_config {
                let (host, port) = load_with_overrides(&common)
                    .map(|c| (c.host, c.port))
                    .unwrap_or_else(|_| ("127.0.0.1".to_string(), 8963));
                let http_url = format!("http://{host}:{port}/mcp");
                match render_client_config(&client, allow_bench, demo, &http_url) {
                    Ok(snippet) => {
                        println!("{snippet}");
                        return 0;
                    }
                    Err(e) => {
                        eprintln!("error: {e}");
                        return 2;
                    }
                }
            }

            let mut cfg = if demo {
                demo_config("127.0.0.1".into(), 8963, 1.0)
            } else {
                match load_with_overrides(&common) {
                    Ok(c) => c,
                    Err(e) => {
                        eprintln!("error: {e}");
                        return 2;
                    }
                }
            };
            if no_discover {
                cfg.auto_discover = false;
            }
            let effective_allow_bench =
                (allow_bench || cfg.mcp.allow_bench) && !cfg.bench.read_only;

            let store = match UsageStore::open(&cfg, demo) {
                Ok(s) => std::sync::Arc::new(s),
                Err(e) => {
                    eprintln!("error: {e}");
                    return 1;
                }
            };
            if demo {
                if let Err(e) = seed_demo_store(&store, 320, 72, 42) {
                    eprintln!("error: {e}");
                    return 1;
                }
            }

            let (runtime_coord, hw_prober, runtime_source) = if demo {
                let hw = std::sync::Arc::new(HardwareProber::new(&cfg.hardware));
                let eng = std::sync::Arc::new(std::sync::Mutex::new(DemoRuntimeEngine::new(7)));
                (None, hw, RuntimeSource::Demo(eng))
            } else if no_probe {
                let hw = std::sync::Arc::new(HardwareProber::new(&cfg.hardware));
                (
                    None,
                    hw.clone(),
                    RuntimeSource::Standalone {
                        coordinator: None,
                        hardware: hw,
                        probe_enabled: false,
                    },
                )
            } else {
                let coord = RuntimeCoordinator::from_config(&cfg)
                    .await
                    .ok()
                    .map(std::sync::Arc::new);
                let hw = coord
                    .as_ref()
                    .map(|c| c.hardware_prober())
                    .unwrap_or_else(|| std::sync::Arc::new(HardwareProber::new(&cfg.hardware)));
                (
                    coord.clone(),
                    hw.clone(),
                    RuntimeSource::Standalone {
                        coordinator: coord,
                        hardware: hw,
                        probe_enabled: true,
                    },
                )
            };

            let bench = std::sync::Arc::new(BenchCoordinator::new(
                store.clone(),
                runtime_coord,
                hw_prober,
                BenchPolicy {
                    allowed_targets: cfg.bench.allowed_targets.clone(),
                    max_run_duration_s: cfg.bench.max_run_duration_s,
                    demo,
                },
            ));

            let ctx = McpContext {
                store,
                bench,
                runtime: runtime_source,
                allow_bench: effective_allow_bench,
                read_only: cfg.bench.read_only,
                demo,
                proxy_url: None,
            };

            match run_mcp_stdio(ctx).await {
                Ok(()) => 0,
                Err(e) => {
                    eprintln!("error: {e}");
                    1
                }
            }
        }
    }
}

async fn run_bench_cli(action: BenchCommands) -> i32 {
    match action {
        BenchCommands::Run {
            common,
            suite,
            target,
            model,
            engine,
            engine_version,
            quant,
            kv_quant,
            flash_attn,
            context_len,
            speculative,
            backend,
            driver_version,
            kv_quant_v,
            split_mode,
            tensor_parallel,
            pipeline_parallel,
            n_batch,
            n_ubatch,
            no_think,
            reps,
            max_depth,
            notes,
            api_key_env,
            json,
            markdown: _,
        } => {
            let cfg = match load_with_overrides(&common) {
                Ok(c) => c,
                Err(e) => {
                    eprintln!("error: {e}");
                    return 2;
                }
            };
            let store = match UsageStore::open(&cfg, false) {
                Ok(s) => std::sync::Arc::new(s),
                Err(e) => {
                    eprintln!("error: {e}");
                    return 1;
                }
            };
            let runtime_coord = RuntimeCoordinator::from_config(&cfg)
                .await
                .ok()
                .map(std::sync::Arc::new);
            let latest_rt = match runtime_coord.as_ref() {
                Some(rc) => Some(rc.probe().await),
                None => None,
            };
            let hw = runtime_coord
                .as_ref()
                .map(|c| c.hardware_prober())
                .unwrap_or_else(|| std::sync::Arc::new(HardwareProber::new(&cfg.hardware)));
            let coord = std::sync::Arc::new(BenchCoordinator::new(
                store,
                runtime_coord,
                hw,
                BenchPolicy {
                    allowed_targets: cfg.bench.allowed_targets.clone(),
                    max_run_duration_s: cfg.bench.max_run_duration_s,
                    demo: false,
                },
            ));

            let api_key = api_key_env
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .and_then(|k| std::env::var(k).ok())
                .filter(|v| !v.is_empty());

            let req = BenchRunRequest {
                suite_id: suite,
                target,
                model,
                engine,
                quant,
                kv_quant,
                flash_attn,
                context_len,
                engine_version,
                speculative_mode: speculative,
                backend,
                driver_version,
                kv_quant_v,
                split_mode,
                tensor_parallel,
                pipeline_parallel,
                n_batch,
                n_ubatch,
                reasoning_mode: if no_think {
                    Some("no_think".to_string())
                } else {
                    Some("default".to_string())
                },
                reps_override: reps,
                max_depth_override: max_depth,
                notes,
                tags: None,
                api_key,
            };

            let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
            let cancel_sig = cancel_tx.clone();
            tokio::spawn(async move {
                let _ = tokio::signal::ctrl_c().await;
                eprintln!("\nghnt bench: cancelling run...");
                let _ = cancel_sig.send(true);
            });

            // Stream phase progress to stderr so stdout stays clean for markdown/json piping
            let mut rx = coord.subscribe_progress();
            let prog_task = tokio::spawn(async move {
                let mut last_line = String::new();
                while let Ok(ev) = rx.recv().await {
                    let line = if ev.kind == "point_done" {
                        format!(
                            "  [{}/{}] {} done",
                            ev.status.step_index, ev.status.step_total, ev.status.point_label
                        )
                    } else if ev.kind == "phase" {
                        format!(
                            "  [{}/{}] {} ({})",
                            ev.status.step_index,
                            ev.status.step_total,
                            ev.status.point_label,
                            ev.status.phase
                        )
                    } else {
                        continue;
                    };
                    if line != last_line {
                        eprintln!("{line}");
                        last_line = line;
                    }
                }
            });

            let res = coord.run_sync(req, latest_rt, cancel_rx).await;
            prog_task.abort();
            match res {
                Ok(detail) => {
                    if json {
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&to_portable_json(&detail))
                                .unwrap_or_default()
                        );
                    } else {
                        println!("{}", to_reddit_markdown(&detail));
                    }
                    0
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    1
                }
            }
        }
        BenchCommands::List {
            common,
            suite,
            model,
            engine,
            status,
            limit,
            json,
        } => {
            let cfg = match load_with_overrides(&common) {
                Ok(c) => c,
                Err(e) => {
                    eprintln!("error: {e}");
                    return 2;
                }
            };
            let store = match UsageStore::open(&cfg, false) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("error: {e}");
                    return 1;
                }
            };
            let filter = BenchListFilter {
                suite_id: suite,
                model,
                engine,
                status,
                page: Some(1),
                limit: Some(limit),
                ..Default::default()
            };
            match store.list_bench_runs(&filter) {
                Ok(page) => {
                    if json {
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&page).unwrap_or_default()
                        );
                    } else if page.items.is_empty() {
                        println!("No benchmark runs found. Run `ghnt bench run` to record one.");
                    } else {
                        println!(
                            "{:<14} {:<10} {:<26} {:<10} {:>10} {:>10} {:>9} {:>9}",
                            "ID", "SUITE", "MODEL", "ENGINE", "DECODE", "PREFILL", "TTFT", "VRAM"
                        );
                        for r in &page.items {
                            let short_id: String = r.id.chars().take(12).collect();
                            println!(
                                "{:<14} {:<10} {:<26} {:<10} {:>10} {:>10} {:>9} {:>9}",
                                short_id,
                                r.suite_id,
                                r.model.chars().take(25).collect::<String>(),
                                r.engine.chars().take(9).collect::<String>(),
                                fmt_tps(r.tg_tps, None),
                                fmt_tps(r.pp_tps, None),
                                fmt_ms(r.ttft_ms),
                                fmt_gb(r.peak_vram_bytes),
                            );
                        }
                    }
                    0
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    1
                }
            }
        }
        BenchCommands::Best {
            common,
            suite,
            metric,
            depth,
            all_hardware,
            include_imported,
            engine,
            limit,
            json,
        } => {
            let cfg = match load_with_overrides(&common) {
                Ok(c) => c,
                Err(e) => {
                    eprintln!("error: {e}");
                    return 2;
                }
            };
            let store = match UsageStore::open(&cfg, false) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("error: {e}");
                    return 1;
                }
            };
            let prober = HardwareProber::new(&cfg.hardware);
            let hw_snap = prober.probe();
            let host = prober.host_info();
            let (fp, lbl, _, _, _, _) = crate::bench::current_hardware_identity(
                if hw_snap.has_any() {
                    Some(&hw_snap)
                } else {
                    None
                },
                &host,
            );
            let q = BenchLeaderboardQuery {
                suite_id: Some(suite),
                metric: Some(metric),
                depth,
                hardware: if all_hardware {
                    Some("all".to_string())
                } else {
                    Some(fp.clone())
                },
                engine,
                harness: None,
                include_imported,
                limit: Some(limit),
            };
            match store.query_bench_leaderboard(&q, Some((fp, lbl))) {
                Ok(lb) => {
                    if json {
                        println!("{}", serde_json::to_string_pretty(&lb).unwrap_or_default());
                    } else if lb.items.is_empty() {
                        println!(
                            "No completed runs for suite '{}' on this filter. Pass --all-hardware or run `ghnt bench run`.",
                            lb.suite_id
                        );
                    } else {
                        println!("Best Of ({}, ranked by {})", lb.suite_id, lb.metric);
                        println!(
                            "{:<4} {:<26} {:<10} {:>10} {:>10} {:>9} {:>9}  HARDWARE",
                            "#", "MODEL", "ENGINE", "DECODE", "PREFILL", "TTFT", "VRAM"
                        );
                        for it in &lb.items {
                            let tg = it.point.as_ref().and_then(|p| p.tg_tps).or(it.run.tg_tps);
                            let pp = it.point.as_ref().and_then(|p| p.pp_tps).or(it.run.pp_tps);
                            let ttft = it.point.as_ref().and_then(|p| p.ttft_ms).or(it.run.ttft_ms);
                            let vram = it
                                .point
                                .as_ref()
                                .and_then(|p| p.peak_vram_bytes)
                                .or(it.run.peak_vram_bytes);
                            println!(
                                "{:<4} {:<26} {:<10} {:>10} {:>10} {:>9} {:>9}  {}",
                                it.rank,
                                it.run.model.chars().take(25).collect::<String>(),
                                it.run.engine.chars().take(9).collect::<String>(),
                                fmt_tps(tg, None),
                                fmt_tps(pp, None),
                                fmt_ms(ttft),
                                fmt_gb(vram),
                                it.run.hardware_label,
                            );
                        }
                    }
                    0
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    1
                }
            }
        }
        BenchCommands::Capture {
            common,
            session_key,
            quant,
            kv_quant,
            context_len,
            engine_version,
            notes,
            json,
            markdown: _,
        } => {
            let cfg = match load_with_overrides(&common) {
                Ok(c) => c,
                Err(e) => {
                    eprintln!("error: {e}");
                    return 2;
                }
            };
            let store = match UsageStore::open(&cfg, false) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("error: {e}");
                    return 1;
                }
            };
            let prober = HardwareProber::new(&cfg.hardware);
            let hw_snap = prober.probe();
            let host = prober.host_info();
            let hw_id = crate::bench::current_hardware_identity(
                if hw_snap.has_any() {
                    Some(&hw_snap)
                } else {
                    None
                },
                &host,
            );
            let req = CaptureSessionRequest {
                session_key: Some(session_key),
                quant,
                kv_quant,
                context_len,
                engine_version,
                notes,
                ..Default::default()
            };
            match store.capture_session_as_bench(&req, hw_id) {
                Ok(detail) => {
                    if json {
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&to_portable_json(&detail))
                                .unwrap_or_default()
                        );
                    } else {
                        println!("{}", to_reddit_markdown(&detail));
                    }
                    0
                }
                Err(
                    CaptureSessionError::BadRequest(e)
                    | CaptureSessionError::NotFound(e)
                    | CaptureSessionError::Untimed(e)
                    | CaptureSessionError::Internal(e),
                ) => {
                    eprintln!("error: {e}");
                    1
                }
            }
        }
        BenchCommands::Import { common, path, json } => {
            let cfg = match load_with_overrides(&common) {
                Ok(c) => c,
                Err(e) => {
                    eprintln!("error: {e}");
                    return 2;
                }
            };
            let bytes = if path.trim() == "-" {
                let mut buf = Vec::new();
                if let Err(e) = std::io::Read::read_to_end(&mut std::io::stdin(), &mut buf) {
                    eprintln!("error: failed reading stdin: {e}");
                    return 1;
                }
                buf
            } else {
                match fs::read(&path) {
                    Ok(b) => b,
                    Err(e) => {
                        eprintln!("error: failed reading {path}: {e}");
                        return 1;
                    }
                }
            };
            let parsed = match parse_import_bytes(&bytes) {
                Ok(p) => p,
                Err(e) => {
                    eprintln!("error: {e}");
                    return 1;
                }
            };
            let store = match UsageStore::open(&cfg, false) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("error: {e}");
                    return 1;
                }
            };
            match store.import_bench_runs(parsed.runs) {
                Ok((imported, skipped_duplicates)) => {
                    if json {
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&crate::bench::BenchImportResponse {
                                imported,
                                skipped_duplicates,
                                format: parsed.format,
                            })
                            .unwrap_or_default()
                        );
                    } else {
                        println!(
                            "Imported {} benchmark run(s) from {} ({} duplicate(s) skipped)",
                            imported.len(),
                            parsed.format,
                            skipped_duplicates
                        );
                        for d in &imported {
                            println!(
                                "  {}  {}  {}  decode {}  prefill {}",
                                d.run.id.chars().take(12).collect::<String>(),
                                d.run.model,
                                d.run.suite_id,
                                fmt_tps(d.run.tg_tps, None),
                                fmt_tps(d.run.pp_tps, None),
                            );
                        }
                    }
                    0
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    1
                }
            }
        }
        BenchCommands::Harness {
            common,
            cmd,
            upstream,
            model,
            engine,
            engine_version,
            quant,
            kv_quant,
            context_len,
            notes,
            prompt,
            timeout_s,
            api_key_env,
            dry_run,
            json,
            markdown: _,
            exec,
        } => {
            let cfg = match load_with_overrides(&common) {
                Ok(c) => c,
                Err(e) => {
                    eprintln!("error: {e}");
                    return 2;
                }
            };
            let opts = HarnessBenchOptions {
                harness: cmd,
                exec_argv: exec,
                upstream,
                model,
                engine,
                engine_version,
                quant,
                kv_quant,
                context_len,
                notes,
                prompt,
                timeout_s,
                upstream_api_key_env: api_key_env,
            };
            if dry_run {
                return match build_dry_run_plan(&cfg, &opts).await {
                    Ok(plan) => {
                        if json {
                            println!(
                                "{}",
                                serde_json::to_string_pretty(&plan).unwrap_or_default()
                            );
                        } else {
                            println!("GHNT CLI harness benchmark (dry-run)");
                            println!("  Harness:  {}", plan.harness);
                            println!("  Task:     {}", plan.task);
                            println!("  Upstream: {}", plan.upstream);
                            println!("  Proxy:    {}", plan.proxy_bind);
                            println!("  Workdir:  {}", plan.workdir_template);
                            println!("  Command:  {}", plan.command.join(" "));
                            println!("  Timeout:  {}s", plan.timeout_s);
                        }
                        0
                    }
                    Err(e) => {
                        eprintln!("error: {e}");
                        1
                    }
                };
            }
            let store = match UsageStore::open(&cfg, false) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("error: {e}");
                    return 1;
                }
            };
            match run_harness_benchmark(&cfg, &store, &opts).await {
                Ok(detail) => {
                    if json {
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&to_portable_json(&detail))
                                .unwrap_or_default()
                        );
                    } else {
                        println!("{}", to_reddit_markdown(&detail));
                    }
                    0
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    1
                }
            }
        }
        BenchCommands::Export {
            common,
            id,
            format,
            out,
        } => {
            let cfg = match load_with_overrides(&common) {
                Ok(c) => c,
                Err(e) => {
                    eprintln!("error: {e}");
                    return 2;
                }
            };
            let store = match UsageStore::open(&cfg, false) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("error: {e}");
                    return 1;
                }
            };
            match store.get_bench_run(&id) {
                Ok(Some(detail)) => {
                    let rendered = match format.trim().to_ascii_lowercase().as_str() {
                        "json" | "portable" => {
                            serde_json::to_string_pretty(&to_portable_json(&detail))
                                .unwrap_or_default()
                        }
                        _ => to_reddit_markdown(&detail),
                    };
                    if let Some(p) = out {
                        if let Err(e) = fs::write(&p, &rendered) {
                            eprintln!("error: failed writing {}: {e}", p.display());
                            return 1;
                        }
                        println!("wrote {}", p.display());
                    } else {
                        println!("{rendered}");
                    }
                    0
                }
                Ok(None) => {
                    eprintln!("error: benchmark run '{id}' not found");
                    1
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    1
                }
            }
        }
        BenchCommands::Compare { common, ids, out } => {
            let cfg = match load_with_overrides(&common) {
                Ok(c) => c,
                Err(e) => {
                    eprintln!("error: {e}");
                    return 2;
                }
            };
            let store = match UsageStore::open(&cfg, false) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("error: {e}");
                    return 1;
                }
            };
            if ids.len() < 2 {
                eprintln!("error: compare requires at least 2 run IDs");
                return 1;
            }
            let mut details = Vec::with_capacity(ids.len());
            for id in &ids {
                match store.get_bench_run(id) {
                    Ok(Some(detail)) => details.push(detail),
                    Ok(None) => {
                        eprintln!("error: benchmark run '{id}' not found");
                        return 1;
                    }
                    Err(e) => {
                        eprintln!("error: {e}");
                        return 1;
                    }
                }
            }
            let rendered = to_comparison_markdown(&details);
            if let Some(p) = out {
                if let Err(e) = fs::write(&p, &rendered) {
                    eprintln!("error: failed writing {}: {e}", p.display());
                    return 1;
                }
                println!("wrote {}", p.display());
            } else {
                println!("{rendered}");
            }
            0
        }
        BenchCommands::Delete { common, id } => {
            let cfg = match load_with_overrides(&common) {
                Ok(c) => c,
                Err(e) => {
                    eprintln!("error: {e}");
                    return 2;
                }
            };
            let store = match UsageStore::open(&cfg, false) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("error: {e}");
                    return 1;
                }
            };
            match store.delete_bench_run(&id) {
                Ok(true) => {
                    println!("deleted benchmark run {id}");
                    0
                }
                Ok(false) => {
                    eprintln!("error: benchmark run '{id}' not found");
                    1
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    1
                }
            }
        }
    }
}

fn resolve_service_bin(explicit: Option<PathBuf>) -> PathBuf {
    if let Some(p) = explicit {
        return expand_tilde(&p.to_string_lossy());
    }
    std::env::current_exe()
        .ok()
        .and_then(|p| fs::canonicalize(&p).ok().or(Some(p)))
        .unwrap_or_else(|| PathBuf::from("ghnt"))
}

fn run_service_cli(action: ServiceCommands) -> i32 {
    match action {
        ServiceCommands::Install {
            target,
            bin,
            config,
            host,
            port,
            scan_agents,
            upstream,
            proxy_port,
            env_file,
            out,
            dry_run,
            no_enable,
            force,
        } => {
            let tgt = match target {
                Some(ref raw) => match ServiceTarget::parse(raw) {
                    Ok(t) => t,
                    Err(e) => {
                        eprintln!("error: {e}");
                        return 2;
                    }
                },
                None => ServiceTarget::host_default(),
            };
            let spec = ServiceSpec {
                target: tgt,
                bin_path: resolve_service_bin(bin),
                config_path: config.map(|p| expand_tilde(&p.to_string_lossy())),
                host,
                port,
                scan_agents,
                upstream,
                proxy_port,
                env_file: env_file.map(|p| expand_tilde(&p.to_string_lossy())),
                out_path: out.map(|p| expand_tilde(&p.to_string_lossy())),
            };
            match install_service(&spec, dry_run, !no_enable, force) {
                Ok(msg) => {
                    println!("{msg}");
                    0
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    1
                }
            }
        }
        ServiceCommands::Uninstall {
            target,
            out,
            dry_run,
        } => {
            let tgt = match target {
                Some(ref raw) => match ServiceTarget::parse(raw) {
                    Ok(t) => t,
                    Err(e) => {
                        eprintln!("error: {e}");
                        return 2;
                    }
                },
                None => ServiceTarget::host_default(),
            };
            let out_p = out.map(|p| expand_tilde(&p.to_string_lossy()));
            match uninstall_service(tgt, out_p.as_deref(), dry_run) {
                Ok(msg) => {
                    println!("{msg}");
                    0
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    1
                }
            }
        }
        ServiceCommands::Status { target, out } => {
            let tgt = match target {
                Some(ref raw) => match ServiceTarget::parse(raw) {
                    Ok(t) => t,
                    Err(e) => {
                        eprintln!("error: {e}");
                        return 2;
                    }
                },
                None => ServiceTarget::host_default(),
            };
            let out_p = out.map(|p| expand_tilde(&p.to_string_lossy()));
            match service_status(tgt, out_p.as_deref()) {
                Ok(msg) => {
                    println!("{msg}");
                    0
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    1
                }
            }
        }
        ServiceCommands::Print {
            target,
            bin,
            config,
            host,
            port,
            scan_agents,
            upstream,
            proxy_port,
            env_file,
        } => {
            let tgt = match target {
                Some(ref raw) => match ServiceTarget::parse(raw) {
                    Ok(t) => t,
                    Err(e) => {
                        eprintln!("error: {e}");
                        return 2;
                    }
                },
                None => ServiceTarget::host_default(),
            };
            let spec = ServiceSpec {
                target: tgt,
                bin_path: resolve_service_bin(bin),
                config_path: config.map(|p| expand_tilde(&p.to_string_lossy())),
                host,
                port,
                scan_agents,
                upstream,
                proxy_port,
                env_file: env_file.map(|p| expand_tilde(&p.to_string_lossy())),
                out_path: None,
            };
            match spec.render() {
                Ok(rendered) => {
                    print!("{rendered}");
                    0
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    1
                }
            }
        }
    }
}
