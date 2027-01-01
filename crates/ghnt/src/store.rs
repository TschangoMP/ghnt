//! SQLite WAL v2 storage engine with O(1) writer counters, incremental `rollups_hour`,
//! `hw_samples`, streaming JSONL tailing, and concurrent read-only WAL readers.

use crate::agents::{scan_agent, AgentKind, AgentScanReport};
use crate::bench::{
    normalize_leaderboard_metric, BenchGpuInfo, BenchLeaderboardFacets, BenchLeaderboardItem,
    BenchLeaderboardQuery, BenchLeaderboardResponse, BenchListFilter, BenchPoint, BenchRun,
    BenchRunDetail, BenchRunsPage, CaptureSessionRequest, HardwareFacet, BENCH_SCHEMA_VERSION,
    SUITE_HARNESS_SESSION_ID, SUITE_STANDARD_ID,
};
use crate::config::{CostConfig, CostPayload, GhntConfig, SourceConfig};
use crate::icons::load_custom_icons;
use crate::jsonl::{parse_jsonl_line, LineParse};
use crate::models::{HardwareSnapshot, LiveRuntime, RecentWindowStats, RequestRecord};
use crate::pricing::{
    effective_mappings_for_models_with_overrides, load_price_catalog, lookup_catalog_price,
    resolve_model_price_detailed, search_price_catalog, CatalogPriceEntry, DbPriceOverride,
    ModelPrice, PriceCatalog, PriceMatchSource, BUNDLED_SNAPSHOT_DATE,
};
use chrono::{TimeZone, Utc};
use rusqlite::{params, Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::{Mutex, RwLock};

pub const SCHEMA_VERSION: i64 = 4;

const SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS cursors (
    path       TEXT PRIMARY KEY,
    inode      INTEGER NOT NULL,
    byte_off   INTEGER NOT NULL,
    leftover   BLOB NOT NULL,
    updated_ts INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS requests (
    id               INTEGER PRIMARY KEY AUTOINCREMENT,
    dedup_key        TEXT NOT NULL UNIQUE,
    ts               INTEGER NOT NULL,
    source           TEXT NOT NULL,
    model            TEXT NOT NULL,
    client           TEXT NOT NULL,
    engine           TEXT NOT NULL,
    via              TEXT NOT NULL,
    status           INTEGER NOT NULL,
    input_tokens     INTEGER NOT NULL,
    output_tokens    INTEGER NOT NULL,
    cached_tokens    INTEGER NOT NULL,
    reasoning_tokens INTEGER NOT NULL,
    duration_ms      INTEGER,
    ttft_ms          INTEGER,
    ttfa_ms          INTEGER,
    decode_x10       INTEGER,
    finish           TEXT NOT NULL,
    trace_id         TEXT NOT NULL,
    session_key      TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_requests_ts ON requests(ts);
CREATE INDEX IF NOT EXISTS idx_requests_model_ts ON requests(model, ts);
CREATE INDEX IF NOT EXISTS idx_requests_client_ts ON requests(client, ts);
CREATE INDEX IF NOT EXISTS idx_requests_session_ts ON requests(session_key, ts);

CREATE TABLE IF NOT EXISTS rollups_hour (
    hour_ts          INTEGER NOT NULL,
    model            TEXT NOT NULL,
    client           TEXT NOT NULL,
    engine           TEXT NOT NULL,
    reqs             INTEGER NOT NULL DEFAULT 0,
    ok_reqs          INTEGER NOT NULL DEFAULT 0,
    err_reqs         INTEGER NOT NULL DEFAULT 0,
    input_tokens     INTEGER NOT NULL DEFAULT 0,
    output_tokens    INTEGER NOT NULL DEFAULT 0,
    cached_tokens    INTEGER NOT NULL DEFAULT 0,
    reasoning_tokens INTEGER NOT NULL DEFAULT 0,
    duration_ms_sum  INTEGER NOT NULL DEFAULT 0,
    ttft_ms_sum      INTEGER NOT NULL DEFAULT 0,
    ttft_count       INTEGER NOT NULL DEFAULT 0,
    ttfa_ms_sum      INTEGER NOT NULL DEFAULT 0,
    ttfa_count       INTEGER NOT NULL DEFAULT 0,
    decode_x10_sum   INTEGER NOT NULL DEFAULT 0,
    decode_count     INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (hour_ts, model, client, engine)
);

CREATE TABLE IF NOT EXISTS hw_samples (
    ts              INTEGER NOT NULL,
    gpu_index       INTEGER NOT NULL,
    gpu_util        INTEGER,
    gpu_temp        INTEGER,
    gpu_power_mw    INTEGER,
    vram_used_bytes INTEGER,
    cpu_pct_x10     INTEGER,
    ram_used_bytes  INTEGER,
    PRIMARY KEY (ts, gpu_index)
);

CREATE TABLE IF NOT EXISTS bench_runs (
    id                   TEXT PRIMARY KEY,
    schema_version       TEXT NOT NULL,
    ts                   INTEGER NOT NULL,
    status               TEXT NOT NULL,
    source               TEXT NOT NULL,
    timing_source        TEXT NOT NULL,
    suite_id             TEXT NOT NULL,
    suite_version        INTEGER NOT NULL,
    import_hash          TEXT UNIQUE,
    model                TEXT NOT NULL,
    quant                TEXT NOT NULL DEFAULT '',
    kv_quant             TEXT NOT NULL DEFAULT '',
    flash_attn           INTEGER,
    context_len          INTEGER,
    engine               TEXT NOT NULL DEFAULT '',
    engine_version       TEXT NOT NULL DEFAULT '',
    speculative_mode     TEXT NOT NULL DEFAULT '',
    harness              TEXT NOT NULL DEFAULT 'none',
    session_key          TEXT NOT NULL DEFAULT '',
    hardware_fingerprint TEXT NOT NULL DEFAULT '',
    hardware_label       TEXT NOT NULL DEFAULT '',
    gpus_json            TEXT NOT NULL DEFAULT '[]',
    cpu_model            TEXT NOT NULL DEFAULT '',
    ram_total_bytes      INTEGER NOT NULL DEFAULT 0,
    os_arch              TEXT NOT NULL DEFAULT '',
    pp_tps               REAL,
    pp_stddev            REAL,
    tg_tps               REAL,
    tg_stddev            REAL,
    ttft_ms              INTEGER,
    ttfa_ms              INTEGER,
    cache_hit_pct        REAL,
    warm_ttft_ms         INTEGER,
    peak_vram_bytes      INTEGER,
    peak_ram_bytes       INTEGER,
    peak_temp_c          INTEGER,
    avg_power_w          REAL,
    tok_per_watt         REAL,
    duration_ms          INTEGER,
    notes                TEXT NOT NULL DEFAULT '',
    tags_json            TEXT NOT NULL DEFAULT '[]',
    extras_json          TEXT NOT NULL DEFAULT '{}'
);

CREATE INDEX IF NOT EXISTS idx_bench_runs_ts ON bench_runs(ts DESC);
CREATE INDEX IF NOT EXISTS idx_bench_runs_suite_hw ON bench_runs(suite_id, status, hardware_fingerprint, ts DESC);
CREATE INDEX IF NOT EXISTS idx_bench_runs_model_engine ON bench_runs(model, engine, harness);

CREATE TABLE IF NOT EXISTS bench_points (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    run_id          TEXT NOT NULL REFERENCES bench_runs(id) ON DELETE CASCADE,
    seq             INTEGER NOT NULL,
    label           TEXT NOT NULL,
    target_depth    INTEGER NOT NULL,
    prompt_depth    INTEGER NOT NULL,
    gen_tokens      INTEGER NOT NULL,
    cold_vs_warm    TEXT NOT NULL DEFAULT 'cold',
    reps            INTEGER NOT NULL DEFAULT 1,
    pp_tps          REAL,
    pp_stddev       REAL,
    tg_tps          REAL,
    tg_stddev       REAL,
    ttft_ms         INTEGER,
    ttfa_ms         INTEGER,
    cache_hit_pct   REAL,
    peak_vram_bytes INTEGER,
    avg_power_w     REAL,
    tok_per_watt    REAL,
    duration_ms     INTEGER,
    finish          TEXT NOT NULL DEFAULT 'stop',
    extras_json     TEXT NOT NULL DEFAULT '{}'
);

CREATE INDEX IF NOT EXISTS idx_bench_points_run_seq ON bench_points(run_id, seq);
CREATE INDEX IF NOT EXISTS idx_bench_points_depth ON bench_points(target_depth, cold_vs_warm, run_id);

CREATE TABLE IF NOT EXISTS model_price_overrides (
    model           TEXT PRIMARY KEY,
    alias_key       TEXT NOT NULL DEFAULT '',
    reference       TEXT NOT NULL DEFAULT '',
    input_per_1m    REAL NOT NULL,
    cached_per_1m   REAL NOT NULL,
    cached_fallback INTEGER NOT NULL DEFAULT 0,
    output_per_1m   REAL NOT NULL,
    updated_ts      INTEGER NOT NULL
);
"#;

const INSERT_REQ_SQL: &str = r#"
INSERT OR IGNORE INTO requests (
    dedup_key, ts, source, model, client, engine, via, status,
    input_tokens, output_tokens, cached_tokens, reasoning_tokens,
    duration_ms, ttft_ms, ttfa_ms, decode_x10, finish, trace_id, session_key
) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19)
"#;

const UPSERT_ROLLUP_SQL: &str = r#"
INSERT INTO rollups_hour (
    hour_ts, model, client, engine,
    reqs, ok_reqs, err_reqs,
    input_tokens, output_tokens, cached_tokens, reasoning_tokens,
    duration_ms_sum, ttft_ms_sum, ttft_count, ttfa_ms_sum, ttfa_count,
    decode_x10_sum, decode_count
) VALUES (?1, ?2, ?3, ?4, 1, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)
ON CONFLICT(hour_ts, model, client, engine) DO UPDATE SET
    reqs = reqs + 1,
    ok_reqs = ok_reqs + excluded.ok_reqs,
    err_reqs = err_reqs + excluded.err_reqs,
    input_tokens = input_tokens + excluded.input_tokens,
    output_tokens = output_tokens + excluded.output_tokens,
    cached_tokens = cached_tokens + excluded.cached_tokens,
    reasoning_tokens = reasoning_tokens + excluded.reasoning_tokens,
    duration_ms_sum = duration_ms_sum + excluded.duration_ms_sum,
    ttft_ms_sum = ttft_ms_sum + excluded.ttft_ms_sum,
    ttft_count = ttft_count + excluded.ttft_count,
    ttfa_ms_sum = ttfa_ms_sum + excluded.ttfa_ms_sum,
    ttfa_count = ttfa_count + excluded.ttfa_count,
    decode_x10_sum = decode_x10_sum + excluded.decode_x10_sum,
    decode_count = decode_count + excluded.decode_count
"#;

pub fn range_seconds(range: &str) -> Option<i64> {
    match range {
        "1h" => Some(3600),
        "24h" => Some(86400),
        "7d" => Some(7 * 86400),
        "14d" => Some(14 * 86400),
        "30d" => Some(30 * 86400),
        "90d" => Some(90 * 86400),
        "1y" => Some(365 * 86400),
        _ => None,
    }
}

pub fn now_iso(tz_name: &str) -> String {
    let now = Utc::now();
    if !tz_name.is_empty() && tz_name != "auto" {
        if let Ok(tz) = tz_name.parse::<chrono_tz::Tz>() {
            return now
                .with_timezone(&tz)
                .to_rfc3339_opts(chrono::SecondsFormat::Secs, false);
        }
    }
    now.with_timezone(&chrono::Local)
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, false)
}

pub fn format_date(ts: i64, tz_name: &str) -> String {
    let Some(dt) = Utc.timestamp_opt(ts, 0).single() else {
        return String::new();
    };
    if !tz_name.is_empty() && tz_name != "auto" {
        if let Ok(tz) = tz_name.parse::<chrono_tz::Tz>() {
            return dt.with_timezone(&tz).format("%Y-%m-%d").to_string();
        }
    }
    dt.with_timezone(&chrono::Local)
        .format("%Y-%m-%d")
        .to_string()
}

fn dedup_key(rec: &RequestRecord) -> String {
    let mut hasher = Sha256::new();
    hasher.update(rec.dedup_blob().as_bytes());
    let digest = hasher.finalize();
    hex::encode(&digest[..16]) // 32 hex chars matching v0.1 Python store
}

fn file_inode(meta: &fs::Metadata) -> i64 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        meta.ino() as i64
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        0
    }
}

#[derive(Default)]
struct DictTables {
    models: Vec<String>,
    clients: Vec<String>,
    engines: Vec<String>,
    vias: Vec<String>,
    finishes: Vec<String>,
    idx_models: HashMap<String, usize>,
    idx_clients: HashMap<String, usize>,
    idx_engines: HashMap<String, usize>,
    idx_vias: HashMap<String, usize>,
    idx_finishes: HashMap<String, usize>,
}

impl DictTables {
    fn intern(vec: &mut Vec<String>, idx: &mut HashMap<String, usize>, val: &str) -> usize {
        if let Some(&i) = idx.get(val) {
            return i;
        }
        let i = vec.len();
        vec.push(val.to_string());
        idx.insert(val.to_string(), i);
        i
    }

    fn encode_record(&mut self, r: &RequestRecord) -> serde_json::Value {
        let m = Self::intern(&mut self.models, &mut self.idx_models, &r.model);
        let c = Self::intern(&mut self.clients, &mut self.idx_clients, &r.client);
        let e = Self::intern(&mut self.engines, &mut self.idx_engines, &r.engine);
        let v = Self::intern(&mut self.vias, &mut self.idx_vias, &r.via);
        let f = Self::intern(&mut self.finishes, &mut self.idx_finishes, &r.finish);
        serde_json::json!([
            r.ts,
            m,
            c,
            e,
            v,
            r.status,
            r.input_tokens,
            r.output_tokens,
            r.cached_tokens,
            r.reasoning_tokens,
            r.duration_ms,
            r.ttft_ms,
            r.decode_x10,
            f,
            r.trace_id,
            r.session_key,
            r.ttfa_ms
        ])
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct DeltaData {
    pub version: u64,
    pub generated_at: String,
    pub max_ts: Option<i64>,
    pub skipped_lines: u64,
    pub db_total_records: u64,
    pub models: Vec<String>,
    pub clients: Vec<String>,
    pub engines: Vec<String>,
    pub vias: Vec<String>,
    pub finishes: Vec<String>,
    pub appended: Vec<serde_json::Value>,
}

#[derive(Debug, Clone, Default)]
pub struct SnapshotOpts {
    pub live: bool,
    pub live_runtime: Option<LiveRuntime>,
    pub since: Option<i64>,
    pub until: Option<i64>,
    pub range_name: Option<String>,
    pub demo: bool,
    pub proxy_url: Option<String>,
    pub recent: Option<RecentWindowStats>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SnapshotPayload {
    pub generated_at: String,
    pub tz: String,
    pub live: bool,
    pub demo: bool,
    pub proxy_url: Option<String>,
    pub version: u64,
    pub min_ts: Option<i64>,
    pub max_ts: Option<i64>,
    pub db_path: String,
    pub db_total_records: u64,
    pub loaded_since: Option<i64>,
    pub skipped_lines: u64,
    pub sources: Vec<String>,
    pub interactive_clients: Vec<String>,
    pub cost: CostPayload,
    pub models: Vec<String>,
    pub clients: Vec<String>,
    pub engines: Vec<String>,
    pub vias: Vec<String>,
    pub finishes: Vec<String>,
    pub records: Vec<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub live_runtime: Option<LiveRuntime>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recent: Option<RecentWindowStats>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty", default)]
    pub custom_icons: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub bench_runs: Vec<BenchRunDetail>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct QueryFilter {
    pub range: Option<String>,
    pub since: Option<i64>,
    pub until: Option<i64>,
    pub model: Option<String>,
    pub client: Option<String>,
    pub engine: Option<String>,
    pub status: Option<String>,
    pub cls: Option<String>,
    pub session: Option<String>,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct SummaryPeriod {
    pub reqs: i64,
    pub ok: i64,
    pub errs: i64,
    pub input_tokens: i64,
    pub cached_tokens: i64,
    pub fresh_tokens: i64,
    pub output_tokens: i64,
    pub reasoning_tokens: i64,
    pub total_tokens: i64,
    pub cache_rate: Option<f64>,
    pub reason_rate: Option<f64>,
    pub decode_p50: Option<f64>,
    pub decode_p95: Option<f64>,
    pub ttft_p50: Option<f64>,
    pub ttft_p95: Option<f64>,
    pub ttfa_p50: Option<f64>,
    pub ttfa_p95: Option<f64>,
    pub ttfa_measured_count: usize,
    pub duration_s: f64,
    pub cloud_cost: Option<f64>,
    pub cloud_mapped_share: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct SummaryResponse {
    pub currency: String,
    pub currency_symbol: String,
    pub current: SummaryPeriod,
    pub previous: Option<SummaryPeriod>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TimeseriesBucket {
    pub ts: i64,
    pub reqs: i64,
    pub errs: i64,
    pub input_tokens: i64,
    pub cached_tokens: i64,
    pub output_tokens: i64,
    pub reasoning_tokens: i64,
    pub duration_s: f64,
    pub decode_mean: Option<f64>,
    pub ttft_mean_s: Option<f64>,
    pub ttfa_mean_s: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BreakdownRow {
    pub key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client: Option<String>,
    pub reqs: i64,
    pub errs: i64,
    pub input_tokens: i64,
    pub cached_tokens: i64,
    pub output_tokens: i64,
    pub reasoning_tokens: i64,
    pub total_tokens: i64,
    pub cache_rate: Option<f64>,
    pub decode_mean: Option<f64>,
    pub ttft_mean_s: Option<f64>,
    pub duration_s: f64,
    pub cloud_cost: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_ts: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_ts: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PaginatedRequests {
    pub page: usize,
    pub limit: usize,
    pub total: usize,
    pub items: Vec<RequestRecord>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CompactReport {
    pub retention_days: u32,
    pub pruned_requests: u64,
    pub pruned_hw_samples: u64,
    pub rollups_preserved: u64,
    pub bytes_before: u64,
    pub bytes_after: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct DbStats {
    pub db_path: String,
    pub size_bytes: u64,
    pub wal_bytes: u64,
    pub requests: u64,
    pub rollups_hour: u64,
    pub hw_samples: u64,
    pub cursors: u64,
    pub bench_runs: u64,
    pub bench_points: u64,
    pub min_ts: Option<i64>,
    pub max_ts: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct HwHistoryPoint {
    pub ts: i64,
    pub gpu_index: i64,
    pub gpu_util: Option<i64>,
    pub gpu_temp_c: Option<i64>,
    pub gpu_power_w: Option<f64>,
    pub vram_used_bytes: Option<i64>,
    pub cpu_pct: Option<f64>,
    pub ram_used_bytes: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct PhaseAnatomy {
    pub read_p50_ms: Option<f64>,
    pub read_p95_ms: Option<f64>,
    pub think_p50_ms: Option<f64>,
    pub think_p95_ms: Option<f64>,
    pub answer_p50_ms: Option<f64>,
    pub answer_p95_ms: Option<f64>,
    pub turn_p50_ms: Option<f64>,
    pub turn_p95_ms: Option<f64>,
    pub decode_p50_tps: Option<f64>,
    pub decode_p95_tps: Option<f64>,
    pub prefill_p50_tps: Option<f64>,
    pub prefill_p95_tps: Option<f64>,
    pub reasoning_share: Option<f64>,
    pub ttfa_measured_count: usize,
    pub ttfa_provenance: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ContextBandDiag {
    pub id: String,
    pub label: String,
    pub reqs: usize,
    pub cache_rate: Option<f64>,
    pub avg_fresh_tokens: f64,
    pub ttft_p50_ms: Option<f64>,
    pub ttft_p95_ms: Option<f64>,
    pub ttfa_p50_ms: Option<f64>,
    pub decode_p50_tps: Option<f64>,
    pub prefill_p50_tps: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CacheMissOffender {
    pub ts: i64,
    pub model: String,
    pub client: String,
    pub engine: String,
    pub session_key: String,
    pub trace_id: String,
    pub input_tokens: i64,
    pub cached_tokens: i64,
    pub fresh_tokens: i64,
    pub cache_pct: f64,
    pub ttft_ms: Option<i64>,
    pub wasted_cloud_cost: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CacheDiag {
    pub overall_cache_rate: Option<f64>,
    pub total_input_tokens: i64,
    pub total_cached_tokens: i64,
    pub total_fresh_tokens: i64,
    pub offender_count: usize,
    pub miss_fresh_share: f64,
    pub top_offenders: Vec<CacheMissOffender>,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct IssueCounts {
    pub ok: usize,
    pub http_error: usize,
    pub truncated: usize,
    pub disconnect: usize,
    pub upstream_error: usize,
    pub zero_output: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReliabilitySourceRow {
    pub model: String,
    pub client: String,
    pub engine: String,
    pub reqs: usize,
    pub issues: usize,
    pub issue_rate: f64,
    pub http_error: usize,
    pub truncated: usize,
    pub disconnect: usize,
    pub upstream_error: usize,
    pub zero_output: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReliabilitySample {
    pub ts: i64,
    pub model: String,
    pub client: String,
    pub engine: String,
    pub session_key: String,
    pub trace_id: String,
    pub status: i64,
    pub finish: String,
    pub issue: String,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub duration_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReliabilityDiag {
    pub total: usize,
    pub clean_rate: f64,
    pub total_issues: usize,
    pub silent_issues: usize,
    pub counts: IssueCounts,
    pub by_source: Vec<ReliabilitySourceRow>,
    pub recent_issues: Vec<ReliabilitySample>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DiagnosticFinding {
    pub severity: String,
    pub category: String,
    pub title: String,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct DiagnosticsReport {
    pub reqs: usize,
    pub currency: String,
    pub currency_symbol: String,
    pub latency_phases: PhaseAnatomy,
    pub context_bands: Vec<ContextBandDiag>,
    pub cache: CacheDiag,
    pub reliability: ReliabilityDiag,
    pub findings: Vec<DiagnosticFinding>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SessionTurn {
    pub turn: usize,
    pub ts: i64,
    pub model: String,
    pub engine: String,
    pub input_tokens: i64,
    pub cached_tokens: i64,
    pub fresh_tokens: i64,
    pub cache_pct: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_drop_pct: Option<f64>,
    pub output_tokens: i64,
    pub reasoning_tokens: i64,
    pub ttft_ms: Option<i64>,
    pub ttfa_ms: Option<i64>,
    pub decode_tps: Option<f64>,
    pub duration_ms: Option<i64>,
    pub status: i64,
    pub finish: String,
    pub issue: String,
    pub trace_id: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SessionSummary {
    pub session_key: String,
    pub inferred: bool,
    pub client: String,
    pub model: String,
    pub engine: String,
    pub start_ts: i64,
    pub end_ts: i64,
    pub wall_s: i64,
    pub active_s: f64,
    pub turn_count: usize,
    pub input_tokens: i64,
    pub cached_tokens: i64,
    pub fresh_tokens: i64,
    pub output_tokens: i64,
    pub reasoning_tokens: i64,
    pub total_tokens: i64,
    pub peak_context_tokens: i64,
    pub cache_rate: Option<f64>,
    pub decode_p50_tps: Option<f64>,
    pub ttft_p50_ms: Option<f64>,
    pub cloud_cost: Option<f64>,
    pub errs: usize,
    pub truncated: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct SessionDetail {
    pub summary: SessionSummary,
    pub total_turns: usize,
    pub turns: Vec<SessionTurn>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CandidatePair {
    pub id: String,
    pub model: String,
    pub engine: String,
    pub reqs: usize,
    pub total_tokens: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct StackContextPoint {
    pub id: String,
    pub label: String,
    pub n: usize,
    pub decode_p50_tps: Option<f64>,
    pub ttft_p50_ms: Option<f64>,
    pub cache_rate: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct StackComparisonItem {
    pub id: String,
    pub model: String,
    pub engine: String,
    pub reqs: usize,
    pub total_tokens: i64,
    pub cache_rate: Option<f64>,
    pub reason_rate: Option<f64>,
    pub decode_p50_tps: Option<f64>,
    pub decode_p95_tps: Option<f64>,
    pub prefill_p50_tps: Option<f64>,
    pub ttft_p50_ms: Option<f64>,
    pub ttft_p95_ms: Option<f64>,
    pub ttfa_p50_ms: Option<f64>,
    pub think_p50_ms: Option<f64>,
    pub answer_p50_ms: Option<f64>,
    pub trunc_rate: f64,
    pub err_rate: f64,
    pub issue_rate: f64,
    pub cloud_per_1m: Option<f64>,
    pub ctx_curve: Vec<StackContextPoint>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CompareStacksReport {
    pub currency: String,
    pub currency_symbol: String,
    pub candidates: Vec<CandidatePair>,
    pub selected_ids: Vec<String>,
    pub items: Vec<StackComparisonItem>,
}

pub fn classify_request_issue(rec: &RequestRecord) -> &'static str {
    if rec.status != 200 {
        return "http_error";
    }
    let fin = rec.finish.trim().to_ascii_lowercase();
    if fin == "length" || fin == "max_tokens" {
        return "truncated";
    }
    if fin.contains("disconnect") || fin.contains("abort") || fin.contains("cancel") {
        return "disconnect";
    }
    if fin.contains("error") || fin.contains("fail") || fin.contains("timeout") {
        return "upstream_error";
    }
    if rec.output_tokens == 0 {
        return "zero_output";
    }
    "ok"
}

#[derive(Debug, Clone, Serialize)]
pub struct PricingSyncedSummary {
    pub source: String,
    pub license: String,
    pub synced_at: String,
    pub entries: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct ModelPriceStatus {
    pub model: String,
    pub match_source: PriceMatchSource,
    pub alias_key: String,
    pub price: Option<ModelPrice>,
    pub has_override: bool,
    pub has_config: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct PricingOverview {
    pub currency: String,
    pub currency_symbol: String,
    pub fx_per_usd: f64,
    pub snapshot_date: String,
    pub synced: Option<PricingSyncedSummary>,
    pub cost: CostPayload,
    pub models: Vec<ModelPriceStatus>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CatalogSearchResponse {
    pub source: String,
    pub total: usize,
    pub items: Vec<CatalogPriceEntry>,
}

struct PricingState {
    cost_cfg: CostConfig,
    synced_prices: Option<PriceCatalog>,
    db_overrides: BTreeMap<String, DbPriceOverride>,
}

struct WriterState {
    conn: Connection,
    dicts: DictTables,
    sources_seen: Vec<String>,
}

pub struct UsageStore {
    db_path: Option<PathBuf>,
    sources_cfg: Vec<SourceConfig>,
    pricing: RwLock<PricingState>,
    timezone: String,
    interactive_clients: Vec<String>,
    icons_dir: PathBuf,
    writer: Mutex<WriterState>,
    version: AtomicU64,
    total_records: AtomicU64,
    skipped_lines: AtomicU64,
    min_ts: AtomicI64,
    max_ts: AtomicI64,
}

impl UsageStore {
    pub fn open(cfg: &GhntConfig, force_memory: bool) -> Result<Self, String> {
        let db_path = if force_memory {
            None
        } else {
            cfg.resolved_db_path()
        };

        let conn = if let Some(ref p) = db_path {
            if let Some(parent) = p.parent() {
                fs::create_dir_all(parent).map_err(|e| {
                    format!("failed creating DB directory {}: {e}", parent.display())
                })?;
            }
            let c = Connection::open(p)
                .map_err(|e| format!("failed opening SQLite DB {}: {e}", p.display()))?;
            c.pragma_update(None, "journal_mode", "WAL").ok();
            c.pragma_update(None, "synchronous", "NORMAL").ok();
            c.pragma_update(None, "busy_timeout", 5000).ok();
            c.pragma_update(None, "foreign_keys", "ON").ok();
            c
        } else {
            let c = Connection::open_in_memory()
                .map_err(|e| format!("failed opening memory DB: {e}"))?;
            c.pragma_update(None, "foreign_keys", "ON").ok();
            c
        };

        migrate_schema(&conn)?;

        let (total, min_ts, max_ts) = query_initial_stats(&conn)?;
        let dicts = hydrate_dicts(&conn)?;
        let db_overrides = load_db_price_overrides(&conn)?;

        let mut cost_cfg = cfg.cost.clone();
        let synced_prices = if force_memory {
            None
        } else {
            load_price_catalog(&cost_cfg.resolved_prices_path())
        };
        if let Some(ref cat) = synced_prices {
            if cost_cfg.pricing_snapshot == BUNDLED_SNAPSHOT_DATE
                || cost_cfg.pricing_snapshot.is_empty()
            {
                let date_part = cat.synced_at.get(..10).unwrap_or(&cat.synced_at);
                cost_cfg.pricing_snapshot = format!("{} ({date_part})", cat.source);
            }
        }

        let store = Self {
            db_path,
            sources_cfg: cfg.sources.clone(),
            pricing: RwLock::new(PricingState {
                cost_cfg,
                synced_prices,
                db_overrides,
            }),
            timezone: cfg.timezone.clone(),
            interactive_clients: cfg.interactive_clients.clone(),
            icons_dir: cfg.resolved_icons_dir(),
            writer: Mutex::new(WriterState {
                conn,
                dicts,
                sources_seen: Vec::new(),
            }),
            version: AtomicU64::new(1),
            total_records: AtomicU64::new(total),
            skipped_lines: AtomicU64::new(0),
            min_ts: AtomicI64::new(min_ts.unwrap_or(0)),
            max_ts: AtomicI64::new(max_ts.unwrap_or(0)),
        };
        store.sync()?;
        Ok(store)
    }

    pub fn prices_path(&self) -> PathBuf {
        self.pricing.read().unwrap().cost_cfg.resolved_prices_path()
    }

    pub fn resolve_alias_price(&self, alias_key: &str) -> Option<ModelPrice> {
        let guard = self.pricing.read().unwrap();
        lookup_catalog_price(alias_key, guard.synced_prices.as_ref())
    }

    pub fn search_price_catalog(&self, query: &str, limit: usize) -> CatalogSearchResponse {
        let guard = self.pricing.read().unwrap();
        let source = guard
            .synced_prices
            .as_ref()
            .map(|c| c.source.clone())
            .unwrap_or_else(|| "bundled".to_string());
        let (total, items) = search_price_catalog(guard.synced_prices.as_ref(), query, limit);
        CatalogSearchResponse {
            source,
            total,
            items,
        }
    }

    pub fn pricing_overview(&self, extra_models: &[String]) -> PricingOverview {
        let mut all_models: BTreeSet<String> = {
            let guard = self.writer.lock().unwrap();
            guard.dicts.models.iter().cloned().collect()
        };
        for m in extra_models {
            let t = m.trim();
            if !t.is_empty() {
                all_models.insert(t.to_string());
            }
        }

        let guard = self.pricing.read().unwrap();
        for k in guard.db_overrides.keys() {
            all_models.insert(k.clone());
        }
        for k in guard.cost_cfg.mappings.keys() {
            all_models.insert(k.clone());
        }

        let model_list: Vec<String> = all_models.into_iter().collect();
        let effective = effective_mappings_for_models_with_overrides(
            &model_list,
            &guard.db_overrides,
            &guard.cost_cfg.mappings,
            guard.synced_prices.as_ref(),
        );

        let mut rows: Vec<ModelPriceStatus> = model_list
            .iter()
            .map(|m| {
                let low = m.to_ascii_lowercase();
                let (match_source, alias_key, price) = resolve_model_price_detailed(
                    m,
                    &guard.db_overrides,
                    &guard.cost_cfg.mappings,
                    guard.synced_prices.as_ref(),
                );
                let has_override = guard.db_overrides.contains_key(m)
                    || guard
                        .db_overrides
                        .keys()
                        .any(|k| k.to_ascii_lowercase() == low);
                let has_config = guard.cost_cfg.mappings.contains_key(m)
                    || guard
                        .cost_cfg
                        .mappings
                        .keys()
                        .any(|k| k.to_ascii_lowercase() == low);
                ModelPriceStatus {
                    model: m.clone(),
                    match_source,
                    alias_key,
                    price,
                    has_override,
                    has_config,
                }
            })
            .collect();

        // Surface unmapped models first, then custom overrides, then auto-detected.
        rows.sort_by(|a, b| {
            let rank = |s: PriceMatchSource| match s {
                PriceMatchSource::Unmapped => 0u8,
                PriceMatchSource::Override => 1,
                PriceMatchSource::Config => 2,
                PriceMatchSource::Synced => 3,
                PriceMatchSource::Bundled => 4,
            };
            rank(a.match_source)
                .cmp(&rank(b.match_source))
                .then_with(|| a.model.cmp(&b.model))
        });

        let synced = guard.synced_prices.as_ref().map(|c| PricingSyncedSummary {
            source: c.source.clone(),
            license: c.license.clone(),
            synced_at: c.synced_at.clone(),
            entries: c.models.len(),
        });

        PricingOverview {
            currency: guard.cost_cfg.currency.clone(),
            currency_symbol: guard.cost_cfg.currency_symbol.clone(),
            fx_per_usd: guard.cost_cfg.fx_per_usd,
            snapshot_date: guard.cost_cfg.pricing_snapshot.clone(),
            synced,
            cost: guard.cost_cfg.to_payload(effective),
            models: rows,
        }
    }

    pub fn apply_synced_catalog(&self, catalog: PriceCatalog) {
        let mut guard = self.pricing.write().unwrap();
        let date_part = catalog.synced_at.get(..10).unwrap_or(&catalog.synced_at);
        guard.cost_cfg.pricing_snapshot = format!("{} ({date_part})", catalog.source);
        guard.synced_prices = Some(catalog);
        drop(guard);
        self.version.fetch_add(1, Ordering::AcqRel);
    }

    pub fn upsert_price_override(
        &self,
        model: &str,
        alias_key: &str,
        price: ModelPrice,
    ) -> Result<ModelPrice, String> {
        let clean_model = model.trim();
        if clean_model.is_empty() {
            return Err("model name cannot be empty".to_string());
        }
        let clean_alias = alias_key.trim().to_string();
        let now_ts = Utc::now().timestamp();
        {
            let guard = self.writer.lock().unwrap();
            guard
                .conn
                .execute(
                    "INSERT INTO model_price_overrides (
                        model, alias_key, reference, input_per_1m, cached_per_1m, cached_fallback, output_per_1m, updated_ts
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                     ON CONFLICT(model) DO UPDATE SET
                        alias_key = excluded.alias_key,
                        reference = excluded.reference,
                        input_per_1m = excluded.input_per_1m,
                        cached_per_1m = excluded.cached_per_1m,
                        cached_fallback = excluded.cached_fallback,
                        output_per_1m = excluded.output_per_1m,
                        updated_ts = excluded.updated_ts",
                    params![
                        clean_model,
                        clean_alias,
                        price.reference,
                        price.input_per_1m,
                        price.cached,
                        if price.cached_fallback { 1i64 } else { 0i64 },
                        price.out,
                        now_ts,
                    ],
                )
                .map_err(|e| format!("failed saving price override: {e}"))?;
        }
        {
            let mut p = self.pricing.write().unwrap();
            p.db_overrides.insert(
                clean_model.to_string(),
                DbPriceOverride {
                    alias_key: clean_alias,
                    price: price.clone(),
                    updated_ts: now_ts,
                },
            );
        }
        self.version.fetch_add(1, Ordering::AcqRel);
        Ok(price)
    }

    pub fn delete_price_override(&self, model: &str) -> Result<bool, String> {
        let clean_model = model.trim();
        if clean_model.is_empty() {
            return Err("model name cannot be empty".to_string());
        }
        let changed = {
            let guard = self.writer.lock().unwrap();
            guard
                .conn
                .execute(
                    "DELETE FROM model_price_overrides WHERE model = ?1 OR lower(model) = lower(?1)",
                    params![clean_model],
                )
                .map_err(|e| format!("failed deleting price override: {e}"))?
        };
        {
            let mut p = self.pricing.write().unwrap();
            let low = clean_model.to_ascii_lowercase();
            p.db_overrides.retain(|k, _| k.to_ascii_lowercase() != low);
        }
        if changed > 0 {
            self.version.fetch_add(1, Ordering::AcqRel);
        }
        Ok(changed > 0)
    }

    pub fn db_path_display(&self) -> String {
        self.db_path
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "memory".to_string())
    }

    pub fn version(&self) -> u64 {
        self.version.load(Ordering::Acquire)
    }

    pub fn total_records(&self) -> u64 {
        self.total_records.load(Ordering::Acquire)
    }

    pub fn skipped_lines(&self) -> u64 {
        self.skipped_lines.load(Ordering::Acquire)
    }

    pub fn max_ts(&self) -> Option<i64> {
        let v = self.max_ts.load(Ordering::Acquire);
        if v > 0 {
            Some(v)
        } else {
            None
        }
    }

    pub fn min_ts(&self) -> Option<i64> {
        let v = self.min_ts.load(Ordering::Acquire);
        if v > 0 {
            Some(v)
        } else {
            None
        }
    }

    pub fn timezone(&self) -> &str {
        &self.timezone
    }

    /// Safe database name for HTTP/UI responses (basename only; never exposes full local directory paths).
    pub fn db_name_for_http(&self) -> String {
        self.db_path
            .as_ref()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .map(str::to_string)
            .unwrap_or_else(|| "memory".to_string())
    }

    /// Execute a read-only closure on a concurrent WAL reader connection (for disk DBs)
    /// without acquiring the writer mutex. Falls back to writer mutex for `:memory:`.
    fn with_reader<T, F>(&self, f: F) -> Result<T, String>
    where
        F: FnOnce(&Connection) -> Result<T, String>,
    {
        if let Some(ref p) = self.db_path {
            let conn = Connection::open_with_flags(
                p,
                OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
            )
            .map_err(|e| format!("failed opening RO reader: {e}"))?;
            conn.pragma_update(None, "query_only", "ON").ok();
            conn.pragma_update(None, "busy_timeout", 5000).ok();
            f(&conn)
        } else {
            let guard = self
                .writer
                .lock()
                .map_err(|_| "store lock poisoned".to_string())?;
            f(&guard.conn)
        }
    }

    fn record_ts_bounds(&self, ts: i64) {
        if ts <= 0 {
            return;
        }
        let mut cur_min = self.min_ts.load(Ordering::Relaxed);
        while cur_min == 0 || ts < cur_min {
            match self.min_ts.compare_exchange_weak(
                cur_min,
                ts,
                Ordering::Release,
                Ordering::Relaxed,
            ) {
                Ok(_) => break,
                Err(v) => cur_min = v,
            }
        }
        let mut cur_max = self.max_ts.load(Ordering::Relaxed);
        while ts > cur_max {
            match self.max_ts.compare_exchange_weak(
                cur_max,
                ts,
                Ordering::Release,
                Ordering::Relaxed,
            ) {
                Ok(_) => break,
                Err(v) => cur_max = v,
            }
        }
    }

    /// Insert a single record atomically (requests + rollups_hour + O(1) counters) and return a monotonic delta.
    pub fn insert_record(&self, rec: &RequestRecord) -> Result<Option<DeltaData>, String> {
        let mut guard = self
            .writer
            .lock()
            .map_err(|_| "store lock poisoned".to_string())?;
        let tx = guard
            .conn
            .transaction()
            .map_err(|e| format!("begin tx failed: {e}"))?;
        let inserted = insert_one_in_tx(&tx, rec)?;
        tx.commit().map_err(|e| format!("commit failed: {e}"))?;
        if !inserted {
            return Ok(None);
        }
        let encoded = guard.dicts.encode_record(rec);
        self.total_records.fetch_add(1, Ordering::Release);
        self.record_ts_bounds(rec.ts);
        let ver = self.version.fetch_add(1, Ordering::AcqRel) + 1;
        Ok(Some(DeltaData {
            version: ver,
            generated_at: now_iso(&self.timezone),
            max_ts: self.max_ts(),
            skipped_lines: self.skipped_lines(),
            db_total_records: self.total_records(),
            models: guard.dicts.models.clone(),
            clients: guard.dicts.clients.clone(),
            engines: guard.dicts.engines.clone(),
            vias: guard.dicts.vias.clone(),
            finishes: guard.dicts.finishes.clone(),
            appended: vec![encoded],
        }))
    }

    /// Bulk-insert records in one SQLite transaction (used by demo seeder and batch imports).
    pub fn insert_many(&self, records: &[RequestRecord]) -> Result<usize, String> {
        if records.is_empty() {
            return Ok(0);
        }
        let mut guard = self
            .writer
            .lock()
            .map_err(|_| "store lock poisoned".to_string())?;
        let tx = guard
            .conn
            .transaction()
            .map_err(|e| format!("begin tx failed: {e}"))?;
        let mut count = 0usize;
        let mut inserted_recs: Vec<&RequestRecord> = Vec::new();
        for rec in records {
            if insert_one_in_tx(&tx, rec)? {
                count += 1;
                inserted_recs.push(rec);
            }
        }
        tx.commit().map_err(|e| format!("commit failed: {e}"))?;
        for rec in inserted_recs {
            guard.dicts.encode_record(rec);
            self.record_ts_bounds(rec.ts);
        }
        if count > 0 {
            self.total_records
                .fetch_add(count as u64, Ordering::Release);
            self.version.fetch_add(1, Ordering::AcqRel);
        }
        Ok(count)
    }

    /// Persist a downsampled hardware telemetry snapshot into `hw_samples`.
    pub fn insert_hw_sample(&self, ts: i64, hw: &HardwareSnapshot) -> Result<(), String> {
        if !hw.has_any() {
            return Ok(());
        }
        let guard = self
            .writer
            .lock()
            .map_err(|_| "store lock poisoned".to_string())?;
        let cpu_x10 = hw.cpu.map(|c| (c * 10.0).round() as i64);
        if hw.gpus.is_empty() {
            let pwr_mw = hw.gpu_power.map(|w| (w * 1000.0).round() as i64);
            guard
                .conn
                .execute(
                    "INSERT OR REPLACE INTO hw_samples (ts, gpu_index, gpu_util, gpu_temp, gpu_power_mw, vram_used_bytes, cpu_pct_x10, ram_used_bytes)
                     VALUES (?1, 0, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![ts, hw.gpu_util, hw.gpu_temp, pwr_mw, hw.vram_used, cpu_x10, hw.ram_used],
                )
                .map_err(|e| format!("insert hw_sample failed: {e}"))?;
        } else {
            for g in &hw.gpus {
                let pwr_mw = g.power.map(|w| (w * 1000.0).round() as i64);
                guard
                    .conn
                    .execute(
                        "INSERT OR REPLACE INTO hw_samples (ts, gpu_index, gpu_util, gpu_temp, gpu_power_mw, vram_used_bytes, cpu_pct_x10, ram_used_bytes)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                        params![
                            ts,
                            g.index as i64,
                            g.util,
                            g.temp,
                            pwr_mw,
                            g.vram_used,
                            if g.index == 0 { cpu_x10 } else { None },
                            if g.index == 0 { hw.ram_used } else { None },
                        ],
                    )
                    .map_err(|e| format!("insert hw_sample failed: {e}"))?;
            }
        }
        Ok(())
    }

    /// Scan native coding-agent stores (Claude Code, OpenCode, Codex CLI, Mistral Vibe) strictly read-only.
    pub fn scan_native_agents(&self, targets: &[(AgentKind, PathBuf)]) -> Vec<AgentScanReport> {
        let mut reports = Vec::with_capacity(targets.len());
        for (kind, path) in targets {
            match scan_agent(*kind, path) {
                Ok(records) => {
                    let scanned = records.len();
                    match self.insert_many(&records) {
                        Ok(inserted) => reports.push(AgentScanReport {
                            agent: kind.as_str().to_string(),
                            path: path.clone(),
                            scanned_records: scanned,
                            inserted_records: inserted,
                            error: None,
                        }),
                        Err(e) => reports.push(AgentScanReport {
                            agent: kind.as_str().to_string(),
                            path: path.clone(),
                            scanned_records: scanned,
                            inserted_records: 0,
                            error: Some(e),
                        }),
                    }
                }
                Err(e) => reports.push(AgentScanReport {
                    agent: kind.as_str().to_string(),
                    path: path.clone(),
                    scanned_records: 0,
                    inserted_records: 0,
                    error: Some(e),
                }),
            }
        }
        reports
    }

    /// Prune raw `requests` and `hw_samples` older than `retention_days` (preserving `rollups_hour`),
    /// checkpoint WAL, and VACUUM the database.
    pub fn compact(&self, retention_days: u32) -> Result<CompactReport, String> {
        let bytes_before = self.db_total_file_bytes();
        let mut guard = self
            .writer
            .lock()
            .map_err(|_| "store lock poisoned".to_string())?;
        let mut pruned_reqs = 0u64;
        let mut pruned_hw = 0u64;

        if retention_days > 0 {
            let cutoff = Utc::now().timestamp() - (retention_days as i64) * 86_400;
            let tx = guard
                .conn
                .transaction()
                .map_err(|e| format!("compact begin tx: {e}"))?;
            pruned_reqs = tx
                .execute("DELETE FROM requests WHERE ts < ?1", params![cutoff])
                .map_err(|e| format!("prune requests: {e}"))? as u64;
            pruned_hw = tx
                .execute("DELETE FROM hw_samples WHERE ts < ?1", params![cutoff])
                .map_err(|e| format!("prune hw_samples: {e}"))? as u64;
            tx.commit().map_err(|e| format!("compact commit: {e}"))?;
        }

        let (total, min_ts, max_ts) = query_initial_stats(&guard.conn)?;
        self.total_records.store(total, Ordering::Release);
        self.min_ts.store(min_ts.unwrap_or(0), Ordering::Release);
        self.max_ts.store(max_ts.unwrap_or(0), Ordering::Release);
        if pruned_reqs > 0 {
            self.version.fetch_add(1, Ordering::AcqRel);
        }

        let rollups_preserved: u64 = guard
            .conn
            .query_row("SELECT COUNT(*) FROM rollups_hour", [], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap_or(0)
            .max(0) as u64;

        let _ = guard
            .conn
            .execute_batch("VACUUM; PRAGMA wal_checkpoint(TRUNCATE);");
        drop(guard);

        let bytes_after = self.db_total_file_bytes();
        Ok(CompactReport {
            retention_days,
            pruned_requests: pruned_reqs,
            pruned_hw_samples: pruned_hw,
            rollups_preserved,
            bytes_before,
            bytes_after,
        })
    }

    pub fn db_stats(&self) -> Result<DbStats, String> {
        let (size_bytes, wal_bytes) = self.db_file_sizes();
        self.with_reader(|conn| {
            let count_tbl = |tbl: &str| -> u64 {
                conn.query_row(&format!("SELECT COUNT(*) FROM {tbl}"), [], |r| {
                    r.get::<_, i64>(0)
                })
                .unwrap_or(0)
                .max(0) as u64
            };
            Ok(DbStats {
                db_path: self.db_path_display(),
                size_bytes,
                wal_bytes,
                requests: count_tbl("requests"),
                rollups_hour: count_tbl("rollups_hour"),
                hw_samples: count_tbl("hw_samples"),
                cursors: count_tbl("cursors"),
                bench_runs: count_tbl("bench_runs"),
                bench_points: count_tbl("bench_points"),
                min_ts: self.min_ts(),
                max_ts: self.max_ts(),
            })
        })
    }

    fn db_file_sizes(&self) -> (u64, u64) {
        let Some(ref p) = self.db_path else {
            return (0, 0);
        };
        let main_sz = fs::metadata(p).map(|m| m.len()).unwrap_or(0);
        let wal_path = PathBuf::from(format!("{}-wal", p.display()));
        let wal_sz = fs::metadata(wal_path).map(|m| m.len()).unwrap_or(0);
        (main_sz, wal_sz)
    }

    fn db_total_file_bytes(&self) -> u64 {
        let (a, b) = self.db_file_sizes();
        a + b
    }

    /// Incrementally tail all configured JSONL sources strictly read-only with bounded 64 KiB reads.
    pub fn sync(&self) -> Result<usize, String> {
        Ok(self.poll_changes()?.map(|d| d.appended.len()).unwrap_or(0))
    }

    pub fn poll_changes(&self) -> Result<Option<DeltaData>, String> {
        if self.sources_cfg.is_empty() {
            return Ok(None);
        }
        let mut guard = self
            .writer
            .lock()
            .map_err(|_| "store lock poisoned".to_string())?;
        let mut touched_any = false;
        let mut appended_recs: Vec<RequestRecord> = Vec::new();
        let mut sources_seen: Vec<String> = Vec::new();
        let mut skipped_delta = 0u64;

        for src in &self.sources_cfg {
            if src.kind != "jsonl" {
                continue;
            }
            for fp in log_paths_with_rotation(&src.path) {
                let base = fp
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("log.jsonl");
                let display_src = if src.name.trim().is_empty() {
                    base.to_string()
                } else {
                    format!("{}:{base}", src.name.trim())
                };
                sources_seen.push(display_src);
                let (touched, recs, skipped) = sync_file_streaming(&mut guard.conn, src, &fp)?;
                if touched {
                    touched_any = true;
                }
                skipped_delta += skipped;
                appended_recs.extend(recs);
            }
        }
        guard.sources_seen = sources_seen;
        if skipped_delta > 0 {
            self.skipped_lines
                .fetch_add(skipped_delta, Ordering::Release);
        }

        if !touched_any && appended_recs.is_empty() {
            return Ok(None);
        }

        appended_recs.sort_by_key(|r| r.ts);
        let mut encoded = Vec::with_capacity(appended_recs.len());
        for r in &appended_recs {
            encoded.push(guard.dicts.encode_record(r));
            self.record_ts_bounds(r.ts);
        }
        if !appended_recs.is_empty() {
            self.total_records
                .fetch_add(appended_recs.len() as u64, Ordering::Release);
            self.version.fetch_add(1, Ordering::AcqRel);
        }

        Ok(Some(DeltaData {
            version: self.version(),
            generated_at: now_iso(&self.timezone),
            max_ts: self.max_ts(),
            skipped_lines: self.skipped_lines(),
            db_total_records: self.total_records(),
            models: guard.dicts.models.clone(),
            clients: guard.dicts.clients.clone(),
            engines: guard.dicts.engines.clone(),
            vias: guard.dicts.vias.clone(),
            finishes: guard.dicts.finishes.clone(),
            appended: encoded,
        }))
    }

    /// Build the v0.1/v0.2 compatible interned wire snapshot (used by `/`, `/api/usage`, and `ghnt export`).
    pub fn snapshot(&self, opts: SnapshotOpts) -> Result<SnapshotPayload, String> {
        let SnapshotOpts {
            live,
            live_runtime,
            since,
            until,
            range_name,
            demo,
            proxy_url,
            recent,
        } = opts;
        let eff_since = if since.is_some() {
            since
        } else if let Some(ref rn) = range_name {
            range_seconds(rn).map(|secs| {
                let now = Utc::now().timestamp();
                let ref_ts = now.max(self.max_ts().unwrap_or(0));
                ref_ts - 2 * secs
            })
        } else {
            None
        };

        let (rows, sources_seen) = {
            let sources_copy = self
                .writer
                .lock()
                .map(|g| g.sources_seen.clone())
                .unwrap_or_default();
            let fetched = self.with_reader(|conn| {
                let mut clauses = Vec::new();
                let mut bind: Vec<rusqlite::types::Value> = Vec::new();
                if let Some(s) = eff_since {
                    clauses.push("ts >= ?");
                    bind.push(rusqlite::types::Value::Integer(s));
                }
                if let Some(u) = until {
                    clauses.push("ts <= ?");
                    bind.push(rusqlite::types::Value::Integer(u));
                }
                let where_sql = if clauses.is_empty() {
                    String::new()
                } else {
                    format!(" WHERE {}", clauses.join(" AND "))
                };
                let sql = format!(
                    "SELECT ts, model, client, engine, via, status,
                            input_tokens, output_tokens, cached_tokens, reasoning_tokens,
                            duration_ms, ttft_ms, decode_x10, finish, trace_id, session_key, ttfa_ms
                     FROM requests{where_sql}
                     ORDER BY ts ASC, id ASC"
                );
                let mut stmt = conn
                    .prepare(&sql)
                    .map_err(|e| format!("snapshot prepare: {e}"))?;
                let iter = stmt
                    .query_map(rusqlite::params_from_iter(bind.iter()), |row| {
                        Ok(RequestRecord {
                            ts: row.get(0)?,
                            source: String::new(),
                            model: row.get(1)?,
                            client: row.get(2)?,
                            engine: row.get(3)?,
                            via: row.get(4)?,
                            status: row.get(5)?,
                            input_tokens: row.get(6)?,
                            output_tokens: row.get(7)?,
                            cached_tokens: row.get(8)?,
                            reasoning_tokens: row.get(9)?,
                            duration_ms: row.get(10)?,
                            ttft_ms: row.get(11)?,
                            decode_x10: row.get(12)?,
                            finish: row.get(13)?,
                            trace_id: row.get(14)?,
                            session_key: row.get(15)?,
                            ttfa_ms: row.get(16)?,
                            raw_ts: String::new(),
                        })
                    })
                    .map_err(|e| format!("snapshot query: {e}"))?;
                let mut out = Vec::new();
                for item in iter {
                    out.push(item.map_err(|e| format!("snapshot row: {e}"))?);
                }
                Ok(out)
            })?;
            (fetched, sources_copy)
        };

        let mut guard = self
            .writer
            .lock()
            .map_err(|_| "store lock poisoned".to_string())?;
        let mut records = Vec::with_capacity(rows.len());
        for r in &rows {
            records.push(guard.dicts.encode_record(r));
        }
        let min_ts = rows.first().map(|r| r.ts).or_else(|| self.min_ts());
        let max_ts = rows.last().map(|r| r.ts).or_else(|| self.max_ts());
        let models = guard.dicts.models.clone();
        let clients = guard.dicts.clients.clone();
        let engines = guard.dicts.engines.clone();
        let vias = guard.dicts.vias.clone();
        let finishes = guard.dicts.finishes.clone();
        drop(guard);

        let mut price_models = models.clone();
        if let Some(ref rt) = live_runtime {
            for am in &rt.active_models {
                if !am.model.trim().is_empty() && !price_models.contains(&am.model) {
                    price_models.push(am.model.clone());
                }
            }
        }
        let cost_payload = {
            let p = self.pricing.read().unwrap();
            let effective_prices = effective_mappings_for_models_with_overrides(
                &price_models,
                &p.db_overrides,
                &p.cost_cfg.mappings,
                p.synced_prices.as_ref(),
            );
            p.cost_cfg.to_payload(effective_prices)
        };
        Ok(SnapshotPayload {
            generated_at: if live {
                now_iso(&self.timezone)
            } else {
                Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
            },
            tz: self.timezone.clone(),
            live,
            demo,
            proxy_url,
            version: self.version(),
            min_ts,
            max_ts,
            db_path: if live {
                self.db_name_for_http()
            } else {
                String::new()
            },
            db_total_records: self.total_records(),
            loaded_since: eff_since,
            skipped_lines: self.skipped_lines(),
            sources: if live { sources_seen } else { Vec::new() },
            interactive_clients: self.interactive_clients.clone(),
            cost: cost_payload,
            models,
            clients,
            engines,
            vias,
            finishes,
            records,
            live_runtime,
            recent,
            custom_icons: load_custom_icons(&self.icons_dir),
            bench_runs: if live {
                Vec::new()
            } else {
                self.list_all_bench_details(200)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|d| crate::bench::export::sanitize_bench_detail(&d))
                    .collect()
            },
        })
    }

    /// Fast indexed SQL rolling 60s and 5m counters.
    pub fn recent_window_stats(
        &self,
        now_ts: Option<i64>,
        window_s: i64,
    ) -> Result<RecentWindowStats, String> {
        let now = now_ts.unwrap_or_else(|| Utc::now().timestamp());
        let cut_5m = now - window_s;
        let cut_60s = now - 60;
        self.with_reader(|conn| {
            let row = conn
                .query_row(
                    "SELECT
                        COUNT(*),
                        COALESCE(SUM(input_tokens), 0),
                        COALESCE(SUM(output_tokens), 0),
                        COALESCE(SUM(CASE WHEN ts >= ?1 THEN 1 ELSE 0 END), 0),
                        COALESCE(SUM(CASE WHEN ts >= ?1 THEN input_tokens + output_tokens ELSE 0 END), 0)
                     FROM requests
                     WHERE ts >= ?2",
                    params![cut_60s, cut_5m],
                    |r| {
                        Ok((
                            r.get::<_, i64>(0)?,
                            r.get::<_, i64>(1)?,
                            r.get::<_, i64>(2)?,
                            r.get::<_, i64>(3)?,
                            r.get::<_, i64>(4)?,
                        ))
                    },
                )
                .map_err(|e| format!("recent_window_stats: {e}"))?;
            let tokens_5m = row.1 + row.2;
            let mins = (window_s as f64 / 60.0).max(1e-6);
            Ok(RecentWindowStats {
                window_s,
                reqs_60s: row.3,
                tokens_60s: row.4,
                reqs_5m: row.0,
                prompt_5m: row.1,
                output_5m: row.2,
                tokens_5m,
                tok_per_min_5m: (tokens_5m as f64 / mins * 10.0).round() / 10.0,
            })
        })
    }

    /// Server-side v0.2 `/api/summary` (current + previous period KPIs with exact percentiles).
    pub fn query_summary(&self, filter: &QueryFilter) -> Result<SummaryResponse, String> {
        let (start, end, prev_bounds) = self.resolve_bounds(filter);
        let cur = self.compute_summary_period(filter, start, end)?;
        let prev = match prev_bounds {
            Some((ps, pe)) => Some(self.compute_summary_period(filter, Some(ps), Some(pe))?),
            None => None,
        };
        let (currency, currency_symbol) = {
            let p = self.pricing.read().unwrap();
            (
                p.cost_cfg.currency.clone(),
                p.cost_cfg.currency_symbol.clone(),
            )
        };
        Ok(SummaryResponse {
            currency,
            currency_symbol,
            current: cur,
            previous: prev,
        })
    }

    /// Server-side v0.2 `/api/timeseries` using `rollups_hour` for hour/day and indexed `requests` for 5m.
    pub fn query_timeseries(
        &self,
        filter: &QueryFilter,
        bucket: &str,
    ) -> Result<Vec<TimeseriesBucket>, String> {
        let (start, end, _) = self.resolve_bounds(filter);
        let eff_bucket = match bucket {
            "5m" | "hour" | "day" => bucket,
            _ => match filter.range.as_deref() {
                Some("1h") => "5m",
                Some("24h") => "hour",
                _ => "day",
            },
        };

        let use_rollups = eff_bucket != "5m"
            && filter.status.as_deref().unwrap_or("all") == "all"
            && filter.session.as_deref().unwrap_or("").is_empty();

        self.with_reader(|conn| {
            let mut clauses: Vec<String> = Vec::new();
            let mut bind: Vec<rusqlite::types::Value> = Vec::new();
            let ts_col = if use_rollups { "hour_ts" } else { "ts" };
            if let Some(s) = start {
                clauses.push(format!("{ts_col} >= ?"));
                bind.push(rusqlite::types::Value::Integer(if use_rollups {
                    (s / 3600) * 3600
                } else {
                    s
                }));
            }
            if let Some(u) = end {
                clauses.push(format!("{ts_col} <= ?"));
                bind.push(rusqlite::types::Value::Integer(u));
            }
            self.append_dim_filters(filter, &mut clauses, &mut bind, !use_rollups);
            let where_sql = if clauses.is_empty() {
                String::new()
            } else {
                format!(" WHERE {}", clauses.join(" AND "))
            };

            let bucket_sec = match eff_bucket {
                "5m" => 300i64,
                "hour" => 3600i64,
                _ => 86400i64,
            };

            let sql = if use_rollups {
                format!(
                    "SELECT (hour_ts / {bucket_sec}) * {bucket_sec} AS b_ts,
                            SUM(reqs), SUM(err_reqs),
                            SUM(input_tokens), SUM(cached_tokens), SUM(output_tokens), SUM(reasoning_tokens),
                            SUM(duration_ms_sum),
                            SUM(decode_x10_sum), SUM(decode_count),
                            SUM(ttft_ms_sum), SUM(ttft_count),
                            SUM(ttfa_ms_sum), SUM(ttfa_count)
                     FROM rollups_hour{where_sql}
                     GROUP BY b_ts ORDER BY b_ts ASC"
                )
            } else {
                format!(
                    "SELECT (ts / {bucket_sec}) * {bucket_sec} AS b_ts,
                            COUNT(*), SUM(CASE WHEN status != 200 THEN 1 ELSE 0 END),
                            SUM(input_tokens), SUM(cached_tokens), SUM(output_tokens), SUM(reasoning_tokens),
                            COALESCE(SUM(CASE WHEN duration_ms > 0 THEN duration_ms ELSE 0 END), 0),
                            COALESCE(SUM(CASE WHEN decode_x10 > 0 THEN decode_x10 ELSE 0 END), 0),
                            SUM(CASE WHEN decode_x10 > 0 THEN 1 ELSE 0 END),
                            COALESCE(SUM(CASE WHEN ttft_ms >= 0 THEN ttft_ms ELSE 0 END), 0),
                            SUM(CASE WHEN ttft_ms >= 0 THEN 1 ELSE 0 END),
                            COALESCE(SUM(CASE WHEN ttfa_ms >= 0 THEN ttfa_ms ELSE 0 END), 0),
                            SUM(CASE WHEN ttfa_ms >= 0 THEN 1 ELSE 0 END)
                     FROM requests{where_sql}
                     GROUP BY b_ts ORDER BY b_ts ASC"
                )
            };

            let mut stmt = conn.prepare(&sql).map_err(|e| format!("timeseries prepare: {e}"))?;
            let iter = stmt
                .query_map(rusqlite::params_from_iter(bind.iter()), |r| {
                    let dec_sum: i64 = r.get(8)?;
                    let dec_cnt: i64 = r.get(9)?;
                    let ttft_sum: i64 = r.get(10)?;
                    let ttft_cnt: i64 = r.get(11)?;
                    let ttfa_sum: i64 = r.get(12)?;
                    let ttfa_cnt: i64 = r.get(13)?;
                    Ok(TimeseriesBucket {
                        ts: r.get(0)?,
                        reqs: r.get(1)?,
                        errs: r.get(2)?,
                        input_tokens: r.get(3)?,
                        cached_tokens: r.get(4)?,
                        output_tokens: r.get(5)?,
                        reasoning_tokens: r.get(6)?,
                        duration_s: r.get::<_, i64>(7)? as f64 / 1000.0,
                        decode_mean: if dec_cnt > 0 {
                            Some((dec_sum as f64 / dec_cnt as f64) / 10.0)
                        } else {
                            None
                        },
                        ttft_mean_s: if ttft_cnt > 0 {
                            Some((ttft_sum as f64 / ttft_cnt as f64) / 1000.0)
                        } else {
                            None
                        },
                        ttfa_mean_s: if ttfa_cnt > 0 {
                            Some((ttfa_sum as f64 / ttfa_cnt as f64) / 1000.0)
                        } else {
                            None
                        },
                    })
                })
                .map_err(|e| format!("timeseries query: {e}"))?;
            let mut out = Vec::new();
            for item in iter {
                out.push(item.map_err(|e| format!("timeseries row: {e}"))?);
            }
            Ok(out)
        })
    }

    /// Server-side v0.2 `/api/breakdown?group_by=model|client|engine|pair|session`.
    pub fn query_breakdown(
        &self,
        filter: &QueryFilter,
        group_by: &str,
    ) -> Result<Vec<BreakdownRow>, String> {
        let (start, end, _) = self.resolve_bounds(filter);
        self.with_reader(|conn| {
            let mut clauses: Vec<String> = Vec::new();
            let mut bind: Vec<rusqlite::types::Value> = Vec::new();
            if let Some(s) = start {
                clauses.push("ts >= ?".to_string());
                bind.push(rusqlite::types::Value::Integer(s));
            }
            if let Some(u) = end {
                clauses.push("ts <= ?".to_string());
                bind.push(rusqlite::types::Value::Integer(u));
            }
            if group_by == "session" {
                clauses.push("session_key != ''".to_string());
            }
            self.append_dim_filters(filter, &mut clauses, &mut bind, true);
            let where_sql = if clauses.is_empty() {
                String::new()
            } else {
                format!(" WHERE {}", clauses.join(" AND "))
            };

            let (sel_cols, group_cols) = match group_by {
                "client" => ("client, NULL, client", "client"),
                "engine" => ("engine, NULL, NULL", "engine"),
                "pair" => ("model || ' × ' || client, model, client", "model, client"),
                "session" => ("session_key, MAX(model), MAX(client)", "session_key"),
                _ => ("model, model, NULL", "model"),
            };

            let sql = format!(
                "SELECT {sel_cols},
                        COUNT(*),
                        SUM(CASE WHEN status != 200 THEN 1 ELSE 0 END),
                        SUM(input_tokens),
                        SUM(cached_tokens),
                        SUM(output_tokens),
                        SUM(reasoning_tokens),
                        COALESCE(SUM(CASE WHEN duration_ms > 0 THEN duration_ms ELSE 0 END), 0),
                        COALESCE(SUM(CASE WHEN decode_x10 > 0 THEN decode_x10 ELSE 0 END), 0),
                        SUM(CASE WHEN decode_x10 > 0 THEN 1 ELSE 0 END),
                        COALESCE(SUM(CASE WHEN ttft_ms >= 0 THEN ttft_ms ELSE 0 END), 0),
                        SUM(CASE WHEN ttft_ms >= 0 THEN 1 ELSE 0 END),
                        MIN(ts),
                        MAX(ts)
                 FROM requests{where_sql}
                 GROUP BY {group_cols}
                 ORDER BY (SUM(input_tokens) + SUM(output_tokens)) DESC
                 LIMIT 200"
            );

            let mut stmt = conn
                .prepare(&sql)
                .map_err(|e| format!("breakdown prepare: {e}"))?;
            let iter = stmt
                .query_map(rusqlite::params_from_iter(bind.iter()), |r| {
                    let key: String = r.get(0)?;
                    let model: Option<String> = r.get(1)?;
                    let client: Option<String> = r.get(2)?;
                    let reqs: i64 = r.get(3)?;
                    let errs: i64 = r.get(4)?;
                    let inp: i64 = r.get(5)?;
                    let cached: i64 = r.get(6)?;
                    let out: i64 = r.get(7)?;
                    let reas: i64 = r.get(8)?;
                    let dur_s = r.get::<_, i64>(9)? as f64 / 1000.0;
                    let dec_sum: i64 = r.get(10)?;
                    let dec_cnt: i64 = r.get(11)?;
                    let ttft_sum: i64 = r.get(12)?;
                    let ttft_cnt: i64 = r.get(13)?;
                    let first_ts: Option<i64> = r.get(14)?;
                    let last_ts: Option<i64> = r.get(15)?;
                    let cloud_cost = model
                        .as_deref()
                        .and_then(|m| self.est_cloud_cost(m, inp, cached, out));
                    Ok(BreakdownRow {
                        key,
                        model,
                        client,
                        reqs,
                        errs,
                        input_tokens: inp,
                        cached_tokens: cached,
                        output_tokens: out,
                        reasoning_tokens: reas,
                        total_tokens: inp + out,
                        cache_rate: if inp > 0 {
                            Some(cached as f64 / inp as f64)
                        } else {
                            None
                        },
                        decode_mean: if dec_cnt > 0 {
                            Some((dec_sum as f64 / dec_cnt as f64) / 10.0)
                        } else {
                            None
                        },
                        ttft_mean_s: if ttft_cnt > 0 {
                            Some((ttft_sum as f64 / ttft_cnt as f64) / 1000.0)
                        } else {
                            None
                        },
                        duration_s: dur_s,
                        cloud_cost,
                        first_ts: if group_by == "session" {
                            first_ts
                        } else {
                            None
                        },
                        last_ts: if group_by == "session" { last_ts } else { None },
                    })
                })
                .map_err(|e| format!("breakdown query: {e}"))?;
            let mut out = Vec::new();
            for item in iter {
                out.push(item.map_err(|e| format!("breakdown row: {e}"))?);
            }
            Ok(out)
        })
    }

    /// Server-side v0.2 paginated `/api/requests`.
    pub fn query_requests_paginated(
        &self,
        filter: &QueryFilter,
        page: usize,
        limit: usize,
        sort: &str,
        dir: &str,
        search: Option<&str>,
    ) -> Result<PaginatedRequests, String> {
        let (start, end, _) = self.resolve_bounds(filter);
        let eff_page = page.max(1);
        let eff_limit = limit.clamp(1, 500);
        let offset = (eff_page - 1) * eff_limit;

        let order_col = match sort {
            "model" => "model",
            "client" => "client",
            "status" => "status",
            "inp" | "input_tokens" => "input_tokens",
            "cached" | "cached_tokens" => "cached_tokens",
            "out" | "output_tokens" => "output_tokens",
            "reasoning" | "reasoning_tokens" => "reasoning_tokens",
            "decode" => "decode_x10",
            "ttft" => "ttft_ms",
            "ttfa" => "ttfa_ms",
            "dur" | "duration" => "duration_ms",
            _ => "ts",
        };
        let order_dir = if dir.eq_ignore_ascii_case("asc") {
            "ASC"
        } else {
            "DESC"
        };

        self.with_reader(|conn| {
            let mut clauses: Vec<String> = Vec::new();
            let mut bind: Vec<rusqlite::types::Value> = Vec::new();
            if let Some(s) = start {
                clauses.push("ts >= ?".to_string());
                bind.push(rusqlite::types::Value::Integer(s));
            }
            if let Some(u) = end {
                clauses.push("ts <= ?".to_string());
                bind.push(rusqlite::types::Value::Integer(u));
            }
            self.append_dim_filters(filter, &mut clauses, &mut bind, true);
            if let Some(q) = search.map(str::trim).filter(|s| !s.is_empty()) {
                let pat = format!("%{}%", q.to_ascii_lowercase());
                clauses.push(
                    "(LOWER(model) LIKE ? OR LOWER(client) LIKE ? OR LOWER(trace_id) LIKE ? OR LOWER(session_key) LIKE ? OR LOWER(finish) LIKE ?)".to_string(),
                );
                for _ in 0..5 {
                    bind.push(rusqlite::types::Value::Text(pat.clone()));
                }
            }
            let where_sql = if clauses.is_empty() {
                String::new()
            } else {
                format!(" WHERE {}", clauses.join(" AND "))
            };

            let total: usize = conn
                .query_row(
                    &format!("SELECT COUNT(*) FROM requests{where_sql}"),
                    rusqlite::params_from_iter(bind.iter()),
                    |r| r.get::<_, i64>(0),
                )
                .map_err(|e| format!("requests count: {e}"))? as usize;

            let sql = format!(
                "SELECT ts, source, model, client, engine, via, status,
                        input_tokens, output_tokens, cached_tokens, reasoning_tokens,
                        duration_ms, ttft_ms, ttfa_ms, decode_x10, finish, trace_id, session_key
                 FROM requests{where_sql}
                 ORDER BY {order_col} {order_dir}, id {order_dir}
                 LIMIT ? OFFSET ?"
            );
            let mut full_bind = bind;
            full_bind.push(rusqlite::types::Value::Integer(eff_limit as i64));
            full_bind.push(rusqlite::types::Value::Integer(offset as i64));

            let mut stmt = conn.prepare(&sql).map_err(|e| format!("requests prepare: {e}"))?;
            let iter = stmt
                .query_map(rusqlite::params_from_iter(full_bind.iter()), |r| {
                    Ok(RequestRecord {
                        ts: r.get(0)?,
                        source: r.get(1)?,
                        model: r.get(2)?,
                        client: r.get(3)?,
                        engine: r.get(4)?,
                        via: r.get(5)?,
                        status: r.get(6)?,
                        input_tokens: r.get(7)?,
                        output_tokens: r.get(8)?,
                        cached_tokens: r.get(9)?,
                        reasoning_tokens: r.get(10)?,
                        duration_ms: r.get(11)?,
                        ttft_ms: r.get(12)?,
                        ttfa_ms: r.get(13)?,
                        decode_x10: r.get(14)?,
                        finish: r.get(15)?,
                        trace_id: r.get(16)?,
                        session_key: r.get(17)?,
                        raw_ts: String::new(),
                    })
                })
                .map_err(|e| format!("requests query: {e}"))?;
            let mut items = Vec::with_capacity(eff_limit);
            for item in iter {
                items.push(item.map_err(|e| format!("request row: {e}"))?);
            }
            Ok(PaginatedRequests {
                page: eff_page,
                limit: eff_limit,
                total,
                items,
            })
        })
    }

    fn resolve_bounds(
        &self,
        filter: &QueryFilter,
    ) -> (Option<i64>, Option<i64>, Option<(i64, i64)>) {
        if filter.since.is_some() || filter.until.is_some() {
            let prev = match (filter.since, filter.until) {
                (Some(s), Some(u)) if u > s => {
                    let span = u - s;
                    Some((s - span, s))
                }
                _ => None,
            };
            return (filter.since, filter.until, prev);
        }
        let range = filter.range.as_deref().unwrap_or("24h");
        if let Some(secs) = range_seconds(range) {
            let ref_ts = Utc::now().timestamp().max(self.max_ts().unwrap_or(0));
            let start = ref_ts - secs;
            return (Some(start), Some(ref_ts), Some((start - secs, start)));
        }
        (None, None, None)
    }

    fn append_dim_filters(
        &self,
        filter: &QueryFilter,
        clauses: &mut Vec<String>,
        bind: &mut Vec<rusqlite::types::Value>,
        has_status_and_session: bool,
    ) {
        if let Some(ref m) = filter.model {
            if !m.is_empty() {
                clauses.push("model = ?".to_string());
                bind.push(rusqlite::types::Value::Text(m.clone()));
            }
        }
        if let Some(ref c) = filter.client {
            if !c.is_empty() {
                clauses.push("client = ?".to_string());
                bind.push(rusqlite::types::Value::Text(c.clone()));
            }
        }
        if let Some(ref e) = filter.engine {
            if !e.is_empty() {
                clauses.push("engine = ?".to_string());
                bind.push(rusqlite::types::Value::Text(e.clone()));
            }
        }
        if let Some(ref cls) = filter.cls {
            if (cls == "interactive" || cls == "non-interactive")
                && !self.interactive_clients.is_empty()
            {
                let ph = vec!["?"; self.interactive_clients.len()].join(",");
                let op = if cls == "interactive" { "IN" } else { "NOT IN" };
                clauses.push(format!("client {op} ({ph})"));
                for ic in &self.interactive_clients {
                    bind.push(rusqlite::types::Value::Text(ic.clone()));
                }
            }
        }
        if has_status_and_session {
            if let Some(ref st) = filter.status {
                if st == "ok" {
                    clauses.push("status = 200".to_string());
                } else if st == "err" {
                    clauses.push("status != 200".to_string());
                }
            }
            if let Some(ref sess) = filter.session {
                if !sess.is_empty() {
                    clauses.push("session_key = ?".to_string());
                    bind.push(rusqlite::types::Value::Text(sess.clone()));
                }
            }
        }
    }

    fn est_cloud_cost(&self, model: &str, inp: i64, cached: i64, out: i64) -> Option<f64> {
        let guard = self.pricing.read().unwrap();
        let p = resolve_model_price_detailed(
            model,
            &guard.db_overrides,
            &guard.cost_cfg.mappings,
            guard.synced_prices.as_ref(),
        )
        .2?;
        let fresh = (inp - cached).max(0) as f64;
        let usd =
            (fresh * p.input_per_1m + cached.max(0) as f64 * p.cached + out.max(0) as f64 * p.out)
                / 1_000_000.0;
        Some(usd * guard.cost_cfg.fx_per_usd)
    }

    fn compute_summary_period(
        &self,
        filter: &QueryFilter,
        start: Option<i64>,
        end: Option<i64>,
    ) -> Result<SummaryPeriod, String> {
        self.with_reader(|conn| {
            let mut clauses: Vec<String> = Vec::new();
            let mut bind: Vec<rusqlite::types::Value> = Vec::new();
            if let Some(s) = start {
                clauses.push("ts >= ?".to_string());
                bind.push(rusqlite::types::Value::Integer(s));
            }
            if let Some(u) = end {
                clauses.push("ts <= ?".to_string());
                bind.push(rusqlite::types::Value::Integer(u));
            }
            self.append_dim_filters(filter, &mut clauses, &mut bind, true);
            let where_sql = if clauses.is_empty() {
                String::new()
            } else {
                format!(" WHERE {}", clauses.join(" AND "))
            };

            let sql = format!(
                "SELECT model, status, input_tokens, cached_tokens, output_tokens, reasoning_tokens,
                        duration_ms, ttft_ms, ttfa_ms, decode_x10
                 FROM requests{where_sql}"
            );
            let mut stmt = conn
                .prepare(&sql)
                .map_err(|e| format!("summary prepare: {e}"))?;
            let iter = stmt
                .query_map(rusqlite::params_from_iter(bind.iter()), |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, i64>(3)?,
                        r.get::<_, i64>(4)?,
                        r.get::<_, i64>(5)?,
                        r.get::<_, Option<i64>>(6)?,
                        r.get::<_, Option<i64>>(7)?,
                        r.get::<_, Option<i64>>(8)?,
                        r.get::<_, Option<i64>>(9)?,
                    ))
                })
                .map_err(|e| format!("summary query: {e}"))?;

            let mut out = SummaryPeriod::default();
            let mut decs: Vec<f64> = Vec::new();
            let mut ttfts: Vec<f64> = Vec::new();
            let mut ttfas: Vec<f64> = Vec::new();
            let mut cloud_sum = 0.0f64;
            let mut cloud_mapped_tok = 0i64;
            let mut dur_ms_sum = 0i64;

            for item in iter {
                let (model, status, inp, cached, output, reas, dur_ms, ttft_ms, ttfa_ms, dec_x10) =
                    item.map_err(|e| format!("summary row: {e}"))?;
                out.reqs += 1;
                if status == 200 {
                    out.ok += 1;
                } else {
                    out.errs += 1;
                }
                out.input_tokens += inp;
                out.cached_tokens += cached;
                out.output_tokens += output;
                out.reasoning_tokens += reas;
                if let Some(d) = dur_ms.filter(|&d| d > 0) {
                    dur_ms_sum += d;
                }
                if let Some(dx) = dec_x10.filter(|&dx| dx > 0 && output > 1) {
                    decs.push(dx as f64 / 10.0);
                }
                if let Some(t) = ttft_ms.filter(|&t| t >= 0) {
                    ttfts.push(t as f64 / 1000.0);
                }
                if let Some(ta) = ttfa_ms.filter(|&ta| ta >= 0) {
                    ttfas.push(ta as f64 / 1000.0);
                    out.ttfa_measured_count += 1;
                } else if let Some(t) = ttft_ms.filter(|&t| t >= 0) {
                    let ttft_s = t as f64 / 1000.0;
                    if reas == 0 {
                        ttfas.push(ttft_s);
                    } else if let Some(dx) = dec_x10.filter(|&dx| dx > 0) {
                        ttfas.push(ttft_s + (reas as f64) / (dx as f64 / 10.0));
                    }
                }
                if let Some(cc) = self.est_cloud_cost(&model, inp, cached, output) {
                    cloud_sum += cc;
                    cloud_mapped_tok += inp + output;
                }
            }

            out.fresh_tokens = (out.input_tokens - out.cached_tokens).max(0);
            out.total_tokens = out.input_tokens + out.output_tokens;
            out.cache_rate = if out.input_tokens > 0 {
                Some(out.cached_tokens as f64 / out.input_tokens as f64)
            } else {
                None
            };
            out.reason_rate = if out.output_tokens > 0 {
                Some(out.reasoning_tokens as f64 / out.output_tokens as f64)
            } else {
                None
            };
            out.decode_p50 = quantile(&mut decs, 0.5);
            out.decode_p95 = quantile(&mut decs, 0.95);
            out.ttft_p50 = quantile(&mut ttfts, 0.5);
            out.ttft_p95 = quantile(&mut ttfts, 0.95);
            out.ttfa_p50 = quantile(&mut ttfas, 0.5);
            out.ttfa_p95 = quantile(&mut ttfas, 0.95);
            out.duration_s = dur_ms_sum as f64 / 1000.0;
            out.cloud_cost = if cloud_mapped_tok > 0 {
                Some(cloud_sum)
            } else {
                None
            };
            out.cloud_mapped_share = if out.total_tokens > 0 {
                cloud_mapped_tok as f64 / out.total_tokens as f64
            } else {
                0.0
            };
            Ok(out)
        })
    }

    pub fn insert_bench_run(&self, detail: &BenchRunDetail) -> Result<(), String> {
        let r = &detail.run;
        let gpus_json = serde_json::to_string(&r.gpus).unwrap_or_else(|_| "[]".to_string());
        let tags_json = serde_json::to_string(&r.tags).unwrap_or_else(|_| "[]".to_string());
        let extras_json = serde_json::to_string(&r.extras).unwrap_or_else(|_| "{}".to_string());
        let flash_int: Option<i64> = r.flash_attn.map(|b| if b { 1 } else { 0 });

        let mut guard = self
            .writer
            .lock()
            .map_err(|_| "store lock poisoned".to_string())?;
        let tx = guard
            .conn
            .transaction()
            .map_err(|e| format!("bench tx begin: {e}"))?;

        tx.execute(
            "INSERT INTO bench_runs (
                id, schema_version, ts, status, source, timing_source,
                suite_id, suite_version, import_hash,
                model, quant, kv_quant, flash_attn, context_len,
                engine, engine_version, speculative_mode, harness, session_key,
                hardware_fingerprint, hardware_label, gpus_json, cpu_model, ram_total_bytes, os_arch,
                pp_tps, pp_stddev, tg_tps, tg_stddev, ttft_ms, ttfa_ms,
                cache_hit_pct, warm_ttft_ms, peak_vram_bytes, peak_ram_bytes, peak_temp_c,
                avg_power_w, tok_per_watt, duration_ms, notes, tags_json, extras_json
             ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6,
                ?7, ?8, ?9,
                ?10, ?11, ?12, ?13, ?14,
                ?15, ?16, ?17, ?18, ?19,
                ?20, ?21, ?22, ?23, ?24, ?25,
                ?26, ?27, ?28, ?29, ?30, ?31,
                ?32, ?33, ?34, ?35, ?36,
                ?37, ?38, ?39, ?40, ?41, ?42
             )",
            params![
                r.id,
                r.schema_version,
                r.ts,
                r.status,
                r.source,
                r.timing_source,
                r.suite_id,
                r.suite_version,
                r.import_hash,
                r.model,
                r.quant,
                r.kv_quant,
                flash_int,
                r.context_len,
                r.engine,
                r.engine_version,
                r.speculative_mode,
                r.harness,
                r.session_key,
                r.hardware_fingerprint,
                r.hardware_label,
                gpus_json,
                r.cpu_model,
                r.ram_total_bytes,
                r.os_arch,
                r.pp_tps,
                r.pp_stddev,
                r.tg_tps,
                r.tg_stddev,
                r.ttft_ms,
                r.ttfa_ms,
                r.cache_hit_pct,
                r.warm_ttft_ms,
                r.peak_vram_bytes,
                r.peak_ram_bytes,
                r.peak_temp_c,
                r.avg_power_w,
                r.tok_per_watt,
                r.duration_ms,
                r.notes,
                tags_json,
                extras_json,
            ],
        )
        .map_err(|e| format!("insert bench_runs: {e}"))?;

        for p in &detail.points {
            let p_extras = serde_json::to_string(&p.extras).unwrap_or_else(|_| "{}".to_string());
            tx.execute(
                "INSERT INTO bench_points (
                    run_id, seq, label, target_depth, prompt_depth, gen_tokens, cold_vs_warm, reps,
                    pp_tps, pp_stddev, tg_tps, tg_stddev, ttft_ms, ttfa_ms, cache_hit_pct,
                    peak_vram_bytes, avg_power_w, tok_per_watt, duration_ms, finish, extras_json
                 ) VALUES (
                    ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8,
                    ?9, ?10, ?11, ?12, ?13, ?14, ?15,
                    ?16, ?17, ?18, ?19, ?20, ?21
                 )",
                params![
                    r.id,
                    p.seq,
                    p.label,
                    p.target_depth,
                    p.prompt_depth,
                    p.gen_tokens,
                    p.cold_vs_warm,
                    p.reps,
                    p.pp_tps,
                    p.pp_stddev,
                    p.tg_tps,
                    p.tg_stddev,
                    p.ttft_ms,
                    p.ttfa_ms,
                    p.cache_hit_pct,
                    p.peak_vram_bytes,
                    p.avg_power_w,
                    p.tok_per_watt,
                    p.duration_ms,
                    p.finish,
                    p_extras,
                ],
            )
            .map_err(|e| format!("insert bench_points: {e}"))?;
        }

        tx.commit().map_err(|e| format!("bench tx commit: {e}"))?;
        self.version.fetch_add(1, Ordering::AcqRel);
        Ok(())
    }

    /// Import sanitized benchmark runs with `import_hash` deduplication.
    /// Returns `(inserted_runs, skipped_duplicates)`.
    pub fn import_bench_runs(
        &self,
        runs: Vec<BenchRunDetail>,
    ) -> Result<(Vec<BenchRunDetail>, usize), String> {
        let mut guard = self
            .writer
            .lock()
            .map_err(|_| "store lock poisoned".to_string())?;
        let tx = guard
            .conn
            .transaction()
            .map_err(|e| format!("bench import tx begin: {e}"))?;

        let mut inserted = Vec::new();
        let mut skipped = 0usize;

        for detail in runs {
            let r = &detail.run;
            if let Some(ref hash) = r.import_hash {
                let exists: i64 = tx
                    .query_row(
                        "SELECT COUNT(*) FROM bench_runs WHERE import_hash = ?1",
                        params![hash],
                        |row| row.get(0),
                    )
                    .unwrap_or(0);
                if exists > 0 {
                    skipped += 1;
                    continue;
                }
            }

            let gpus_json = serde_json::to_string(&r.gpus).unwrap_or_else(|_| "[]".to_string());
            let tags_json = serde_json::to_string(&r.tags).unwrap_or_else(|_| "[]".to_string());
            let extras_json = serde_json::to_string(&r.extras).unwrap_or_else(|_| "{}".to_string());
            let flash_int: Option<i64> = r.flash_attn.map(|b| if b { 1 } else { 0 });

            tx.execute(
                "INSERT INTO bench_runs (
                    id, schema_version, ts, status, source, timing_source,
                    suite_id, suite_version, import_hash,
                    model, quant, kv_quant, flash_attn, context_len,
                    engine, engine_version, speculative_mode, harness, session_key,
                    hardware_fingerprint, hardware_label, gpus_json, cpu_model, ram_total_bytes, os_arch,
                    pp_tps, pp_stddev, tg_tps, tg_stddev, ttft_ms, ttfa_ms,
                    cache_hit_pct, warm_ttft_ms, peak_vram_bytes, peak_ram_bytes, peak_temp_c,
                    avg_power_w, tok_per_watt, duration_ms, notes, tags_json, extras_json
                 ) VALUES (
                    ?1, ?2, ?3, ?4, ?5, ?6,
                    ?7, ?8, ?9,
                    ?10, ?11, ?12, ?13, ?14,
                    ?15, ?16, ?17, ?18, ?19,
                    ?20, ?21, ?22, ?23, ?24, ?25,
                    ?26, ?27, ?28, ?29, ?30, ?31,
                    ?32, ?33, ?34, ?35, ?36,
                    ?37, ?38, ?39, ?40, ?41, ?42
                 )",
                params![
                    r.id,
                    r.schema_version,
                    r.ts,
                    r.status,
                    r.source,
                    r.timing_source,
                    r.suite_id,
                    r.suite_version,
                    r.import_hash,
                    r.model,
                    r.quant,
                    r.kv_quant,
                    flash_int,
                    r.context_len,
                    r.engine,
                    r.engine_version,
                    r.speculative_mode,
                    r.harness,
                    r.session_key,
                    r.hardware_fingerprint,
                    r.hardware_label,
                    gpus_json,
                    r.cpu_model,
                    r.ram_total_bytes,
                    r.os_arch,
                    r.pp_tps,
                    r.pp_stddev,
                    r.tg_tps,
                    r.tg_stddev,
                    r.ttft_ms,
                    r.ttfa_ms,
                    r.cache_hit_pct,
                    r.warm_ttft_ms,
                    r.peak_vram_bytes,
                    r.peak_ram_bytes,
                    r.peak_temp_c,
                    r.avg_power_w,
                    r.tok_per_watt,
                    r.duration_ms,
                    r.notes,
                    tags_json,
                    extras_json,
                ],
            )
            .map_err(|e| format!("import insert bench_runs: {e}"))?;

            for p in &detail.points {
                let p_extras =
                    serde_json::to_string(&p.extras).unwrap_or_else(|_| "{}".to_string());
                tx.execute(
                    "INSERT INTO bench_points (
                        run_id, seq, label, target_depth, prompt_depth, gen_tokens, cold_vs_warm, reps,
                        pp_tps, pp_stddev, tg_tps, tg_stddev, ttft_ms, ttfa_ms, cache_hit_pct,
                        peak_vram_bytes, avg_power_w, tok_per_watt, duration_ms, finish, extras_json
                     ) VALUES (
                        ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8,
                        ?9, ?10, ?11, ?12, ?13, ?14, ?15,
                        ?16, ?17, ?18, ?19, ?20, ?21
                     )",
                    params![
                        r.id,
                        p.seq,
                        p.label,
                        p.target_depth,
                        p.prompt_depth,
                        p.gen_tokens,
                        p.cold_vs_warm,
                        p.reps,
                        p.pp_tps,
                        p.pp_stddev,
                        p.tg_tps,
                        p.tg_stddev,
                        p.ttft_ms,
                        p.ttfa_ms,
                        p.cache_hit_pct,
                        p.peak_vram_bytes,
                        p.avg_power_w,
                        p.tok_per_watt,
                        p.duration_ms,
                        p.finish,
                        p_extras,
                    ],
                )
                .map_err(|e| format!("import insert bench_points: {e}"))?;
            }

            inserted.push(detail);
        }

        tx.commit()
            .map_err(|e| format!("bench import tx commit: {e}"))?;
        if !inserted.is_empty() {
            self.version.fetch_add(1, Ordering::AcqRel);
        }
        Ok((inserted, skipped))
    }

    pub fn get_bench_run(&self, id: &str) -> Result<Option<BenchRunDetail>, String> {
        self.with_reader(|conn| {
            let sql = format!("SELECT {BENCH_RUN_SELECT} FROM bench_runs r WHERE r.id = ?1");
            let mut stmt = conn
                .prepare(&sql)
                .map_err(|e| format!("get bench run prepare: {e}"))?;
            let mut rows = stmt
                .query_map(params![id], |row| row_to_bench_run(row, 0))
                .map_err(|e| format!("get bench run query: {e}"))?;
            let Some(run_res) = rows.next() else {
                return Ok(None);
            };
            let run = run_res.map_err(|e| format!("get bench run row: {e}"))?;
            let points = load_bench_points_for_run(conn, &run.id)?;
            Ok(Some(BenchRunDetail { run, points }))
        })
    }

    pub fn list_all_bench_details(&self, limit: usize) -> Result<Vec<BenchRunDetail>, String> {
        let cap = limit.clamp(1, 1000) as i64;
        self.with_reader(|conn| {
            let sql =
                format!("SELECT {BENCH_RUN_SELECT} FROM bench_runs r ORDER BY r.ts DESC LIMIT ?1");
            let mut stmt = conn
                .prepare(&sql)
                .map_err(|e| format!("list all bench prepare: {e}"))?;
            let iter = stmt
                .query_map(params![cap], |row| row_to_bench_run(row, 0))
                .map_err(|e| format!("list all bench query: {e}"))?;
            let mut out = Vec::new();
            for item in iter {
                let run = item.map_err(|e| format!("list all bench row: {e}"))?;
                let points = load_bench_points_for_run(conn, &run.id)?;
                out.push(BenchRunDetail { run, points });
            }
            Ok(out)
        })
    }

    pub fn list_bench_runs(&self, filter: &BenchListFilter) -> Result<BenchRunsPage, String> {
        let page = filter.page.unwrap_or(1).max(1);
        let limit = filter.limit.unwrap_or(50).clamp(1, 250);
        let offset = (page - 1) * limit;

        self.with_reader(|conn| {
            let mut clauses: Vec<String> = Vec::new();
            let mut bind: Vec<rusqlite::types::Value> = Vec::new();

            if let Some(ref s) = filter.suite_id {
                let s = s.trim();
                if !s.is_empty() && s != "all" {
                    clauses.push("r.suite_id = ?".to_string());
                    bind.push(rusqlite::types::Value::Text(s.to_string()));
                }
            }
            if let Some(ref m) = filter.model {
                let m = m.trim();
                if !m.is_empty() && m != "all" {
                    clauses.push("r.model = ?".to_string());
                    bind.push(rusqlite::types::Value::Text(m.to_string()));
                }
            }
            if let Some(ref e) = filter.engine {
                let e = e.trim();
                if !e.is_empty() && e != "all" {
                    clauses.push("r.engine = ?".to_string());
                    bind.push(rusqlite::types::Value::Text(e.to_string()));
                }
            }
            if let Some(ref h) = filter.harness {
                let h = h.trim();
                if !h.is_empty() && h != "all" {
                    clauses.push("r.harness = ?".to_string());
                    bind.push(rusqlite::types::Value::Text(h.to_string()));
                }
            }
            if let Some(ref hw) = filter.hardware {
                let hw = hw.trim();
                if !hw.is_empty() && hw != "all" {
                    clauses.push("r.hardware_fingerprint = ?".to_string());
                    bind.push(rusqlite::types::Value::Text(hw.to_string()));
                }
            }
            if let Some(ref st) = filter.status {
                let st = st.trim();
                if !st.is_empty() && st != "all" {
                    clauses.push("r.status = ?".to_string());
                    bind.push(rusqlite::types::Value::Text(st.to_string()));
                }
            }
            if let Some(ref src) = filter.source {
                let src = src.trim();
                if src == "local" {
                    clauses.push("r.source != 'imported_json'".to_string());
                } else if !src.is_empty() && src != "all" {
                    clauses.push("r.source = ?".to_string());
                    bind.push(rusqlite::types::Value::Text(src.to_string()));
                }
            }
            if let Some(ref q) = filter.q {
                let q = q.trim();
                if !q.is_empty() {
                    let like = format!("%{}%", q.to_ascii_lowercase());
                    clauses.push(
                        "(LOWER(r.model) LIKE ? OR LOWER(r.engine) LIKE ? OR LOWER(r.quant) LIKE ? OR LOWER(r.hardware_label) LIKE ? OR LOWER(r.notes) LIKE ? OR LOWER(r.harness) LIKE ?)"
                            .to_string(),
                    );
                    for _ in 0..6 {
                        bind.push(rusqlite::types::Value::Text(like.clone()));
                    }
                }
            }

            let where_sql = if clauses.is_empty() {
                String::new()
            } else {
                format!(" WHERE {}", clauses.join(" AND "))
            };

            let count_sql = format!("SELECT COUNT(*) FROM bench_runs r{where_sql}");
            let total: usize = conn
                .query_row(&count_sql, rusqlite::params_from_iter(bind.iter()), |r| {
                    r.get::<_, i64>(0)
                })
                .map_err(|e| format!("count bench runs: {e}"))?
                .max(0) as usize;

            let mut page_bind = bind;
            page_bind.push(rusqlite::types::Value::Integer(limit as i64));
            page_bind.push(rusqlite::types::Value::Integer(offset as i64));

            let sql = format!(
                "SELECT {BENCH_RUN_SELECT} FROM bench_runs r{where_sql} ORDER BY r.ts DESC LIMIT ? OFFSET ?"
            );
            let mut stmt = conn
                .prepare(&sql)
                .map_err(|e| format!("list bench runs prepare: {e}"))?;
            let iter = stmt
                .query_map(rusqlite::params_from_iter(page_bind.iter()), |row| {
                    row_to_bench_run(row, 0)
                })
                .map_err(|e| format!("list bench runs query: {e}"))?;
            let mut items = Vec::new();
            for item in iter {
                items.push(item.map_err(|e| format!("list bench runs row: {e}"))?);
            }
            Ok(BenchRunsPage {
                page,
                limit,
                total,
                items,
            })
        })
    }

    pub fn query_bench_leaderboard(
        &self,
        q: &BenchLeaderboardQuery,
        current_hw: Option<(String, String)>,
    ) -> Result<BenchLeaderboardResponse, String> {
        let suite_id = q
            .suite_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(SUITE_STANDARD_ID)
            .to_string();
        let (metric, asc) = normalize_leaderboard_metric(q.metric.as_deref());
        let dir = if asc { "ASC" } else { "DESC" };
        let limit = q.limit.unwrap_or(100).clamp(1, 250) as i64;

        self.with_reader(|conn| {
            let mut clauses: Vec<String> = vec!["r.status = 'completed'".to_string()];
            let mut bind: Vec<rusqlite::types::Value> = Vec::new();

            if suite_id != "all" {
                clauses.push("r.suite_id = ?".to_string());
                bind.push(rusqlite::types::Value::Text(suite_id.clone()));
            }
            if !q.include_imported {
                clauses.push("r.source != 'imported_json'".to_string());
            }
            if let Some(ref hw) = q.hardware {
                let hw = hw.trim();
                if !hw.is_empty() && hw != "all" {
                    clauses.push("r.hardware_fingerprint = ?".to_string());
                    bind.push(rusqlite::types::Value::Text(hw.to_string()));
                }
            }
            if let Some(ref e) = q.engine {
                let e = e.trim();
                if !e.is_empty() && e != "all" {
                    clauses.push("r.engine = ?".to_string());
                    bind.push(rusqlite::types::Value::Text(e.to_string()));
                }
            }
            if let Some(ref h) = q.harness {
                let h = h.trim();
                if !h.is_empty() && h != "all" {
                    clauses.push("r.harness = ?".to_string());
                    bind.push(rusqlite::types::Value::Text(h.to_string()));
                }
            }

            let items = if let Some(depth) = q.depth {
                let col = match metric {
                    "pp_tps" => "p.pp_tps",
                    "ttft_ms" => "p.ttft_ms",
                    "ttfa_ms" => "p.ttfa_ms",
                    "tok_per_watt" => "p.tok_per_watt",
                    "cache_hit_pct" => "p.cache_hit_pct",
                    "peak_vram_bytes" => "p.peak_vram_bytes",
                    _ => "p.tg_tps",
                };
                clauses.push("p.target_depth = ?".to_string());
                bind.push(rusqlite::types::Value::Integer(depth));
                clauses.push("p.cold_vs_warm = 'cold'".to_string());
                let where_sql = format!(" WHERE {}", clauses.join(" AND "));
                bind.push(rusqlite::types::Value::Integer(limit));

                let sql = format!(
                    "WITH ranked AS (
                        SELECT
                            {BENCH_RUN_SELECT},
                            {BENCH_POINT_SELECT_P_ALIASED},
                            CAST({col} AS REAL) AS metric_val,
                            ROW_NUMBER() OVER (
                                PARTITION BY r.model, r.quant, r.kv_quant, r.engine, r.harness, r.hardware_fingerprint
                                ORDER BY ({col} IS NULL) ASC, {col} {dir}, r.ts DESC
                            ) AS rn,
                            COUNT(*) OVER (
                                PARTITION BY r.model, r.quant, r.kv_quant, r.engine, r.harness, r.hardware_fingerprint
                            ) AS grp_cnt
                        FROM bench_runs r
                        INNER JOIN bench_points p ON p.run_id = r.id
                        {where_sql}
                     )
                     SELECT * FROM ranked
                     WHERE rn = 1
                     ORDER BY (metric_val IS NULL) ASC, metric_val {dir}, ts DESC
                     LIMIT ?"
                );
                let mut stmt = conn
                    .prepare(&sql)
                    .map_err(|e| format!("leaderboard depth prepare: {e}"))?;
                let iter = stmt
                    .query_map(rusqlite::params_from_iter(bind.iter()), |row| {
                        let run = row_to_bench_run(row, 0)?;
                        let point = row_to_bench_point(row, 42)?;
                        let metric_value: Option<f64> = row.get(62)?;
                        let grp_cnt: i64 = row.get(64)?;
                        Ok((run, Some(point), metric_value, grp_cnt))
                    })
                    .map_err(|e| format!("leaderboard depth query: {e}"))?;
                let mut out = Vec::new();
                for (idx, item) in iter.enumerate() {
                    let (run, point, metric_value, run_count_in_group) =
                        item.map_err(|e| format!("leaderboard depth row: {e}"))?;
                    out.push(BenchLeaderboardItem {
                        rank: idx + 1,
                        run,
                        point,
                        metric_value,
                        run_count_in_group,
                    });
                }
                out
            } else {
                let col = match metric {
                    "pp_tps" => "r.pp_tps",
                    "ttft_ms" => "r.ttft_ms",
                    "ttfa_ms" => "r.ttfa_ms",
                    "tok_per_watt" => "r.tok_per_watt",
                    "cache_hit_pct" => "r.cache_hit_pct",
                    "peak_vram_bytes" => "r.peak_vram_bytes",
                    _ => "r.tg_tps",
                };
                let where_sql = format!(" WHERE {}", clauses.join(" AND "));
                bind.push(rusqlite::types::Value::Integer(limit));

                let sql = format!(
                    "WITH ranked AS (
                        SELECT
                            {BENCH_RUN_SELECT},
                            CAST({col} AS REAL) AS metric_val,
                            ROW_NUMBER() OVER (
                                PARTITION BY r.model, r.quant, r.kv_quant, r.engine, r.harness, r.hardware_fingerprint
                                ORDER BY ({col} IS NULL) ASC, {col} {dir}, r.ts DESC
                            ) AS rn,
                            COUNT(*) OVER (
                                PARTITION BY r.model, r.quant, r.kv_quant, r.engine, r.harness, r.hardware_fingerprint
                            ) AS grp_cnt
                        FROM bench_runs r
                        {where_sql}
                     )
                     SELECT * FROM ranked
                     WHERE rn = 1
                     ORDER BY (metric_val IS NULL) ASC, metric_val {dir}, ts DESC
                     LIMIT ?"
                );
                let mut stmt = conn
                    .prepare(&sql)
                    .map_err(|e| format!("leaderboard prepare: {e}"))?;
                let iter = stmt
                    .query_map(rusqlite::params_from_iter(bind.iter()), |row| {
                        let run = row_to_bench_run(row, 0)?;
                        let metric_value: Option<f64> = row.get(42)?;
                        let grp_cnt: i64 = row.get(44)?;
                        Ok((run, metric_value, grp_cnt))
                    })
                    .map_err(|e| format!("leaderboard query: {e}"))?;
                let mut out = Vec::new();
                for (idx, item) in iter.enumerate() {
                    let (run, metric_value, run_count_in_group) =
                        item.map_err(|e| format!("leaderboard row: {e}"))?;
                    out.push(BenchLeaderboardItem {
                        rank: idx + 1,
                        run,
                        point: None,
                        metric_value,
                        run_count_in_group,
                    });
                }
                out
            };

            let facets = query_bench_facets(conn, &suite_id, q.include_imported)?;
            let (cur_fp, cur_lbl) = match current_hw {
                Some((fp, lbl)) => (Some(fp), Some(lbl)),
                None => (None, None),
            };
            Ok(BenchLeaderboardResponse {
                suite_id,
                metric: metric.to_string(),
                depth: q.depth,
                current_hardware_fingerprint: cur_fp,
                current_hardware_label: cur_lbl,
                items,
                facets,
            })
        })
    }

    pub fn delete_bench_run(&self, id: &str) -> Result<bool, String> {
        let guard = self
            .writer
            .lock()
            .map_err(|_| "store lock poisoned".to_string())?;
        let changed = guard
            .conn
            .execute("DELETE FROM bench_runs WHERE id = ?1", params![id])
            .map_err(|e| format!("delete bench run: {e}"))?;
        if changed > 0 {
            self.version.fetch_add(1, Ordering::AcqRel);
        }
        Ok(changed > 0)
    }

    pub fn get_bench_runs_by_ids(&self, ids: &[String]) -> Result<Vec<BenchRunDetail>, String> {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for id in ids.iter().take(4) {
            let trimmed = id.trim();
            if trimmed.is_empty() || !seen.insert(trimmed.to_string()) {
                continue;
            }
            if let Some(detail) = self.get_bench_run(trimmed)? {
                out.push(detail);
            }
        }
        Ok(out)
    }

    /// Promote a real observed coding-harness session from `requests` + `hw_samples` into
    /// a `harness-session` benchmark run. Rejects untimed sessions (`timed_turns == 0`).
    pub fn capture_session_as_bench(
        &self,
        req: &CaptureSessionRequest,
        hw: (String, String, Vec<BenchGpuInfo>, String, i64, String),
    ) -> Result<BenchRunDetail, CaptureSessionError> {
        let session_key = req
            .session_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        let (rows, hw_agg) = self
            .with_reader(|conn| {
                let rows: Vec<RequestRecord> = if let Some(ref sk) = session_key {
                    let mut stmt = conn
                        .prepare(
                            "SELECT ts, source, model, client, engine, via, status,
                                    input_tokens, output_tokens, cached_tokens, reasoning_tokens,
                                    duration_ms, ttft_ms, ttfa_ms, decode_x10, finish, trace_id, session_key
                             FROM requests
                             WHERE session_key = ?1
                             ORDER BY ts ASC",
                        )
                        .map_err(|e| format!("capture session prepare: {e}"))?;
                    let iter = stmt
                        .query_map(params![sk], row_to_request_record)
                        .map_err(|e| format!("capture session query: {e}"))?;
                    let mut out = Vec::new();
                    for item in iter {
                        out.push(item.map_err(|e| format!("capture session row: {e}"))?);
                    }
                    out
                } else {
                    let model = req
                        .model
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| {
                            "BAD_REQUEST:provide session_key or (model + client + since + until)"
                                .to_string()
                        })?;
                    let client = req
                        .client
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| {
                            "BAD_REQUEST:provide session_key or (model + client + since + until)"
                                .to_string()
                        })?;
                    let since = req.since.ok_or_else(|| {
                        "BAD_REQUEST:inferred session capture requires since and until timestamps"
                            .to_string()
                    })?;
                    let until = req.until.ok_or_else(|| {
                        "BAD_REQUEST:inferred session capture requires since and until timestamps"
                            .to_string()
                    })?;
                    let mut stmt = conn
                        .prepare(
                            "SELECT ts, source, model, client, engine, via, status,
                                    input_tokens, output_tokens, cached_tokens, reasoning_tokens,
                                    duration_ms, ttft_ms, ttfa_ms, decode_x10, finish, trace_id, session_key
                             FROM requests
                             WHERE model = ?1 AND client = ?2 AND ts >= ?3 AND ts <= ?4
                             ORDER BY ts ASC",
                        )
                        .map_err(|e| format!("capture inferred prepare: {e}"))?;
                    let iter = stmt
                        .query_map(params![model, client, since, until], row_to_request_record)
                        .map_err(|e| format!("capture inferred query: {e}"))?;
                    let mut out = Vec::new();
                    for item in iter {
                        out.push(item.map_err(|e| format!("capture inferred row: {e}"))?);
                    }
                    out
                };

                let min_ts = rows.first().map(|r| r.ts).unwrap_or(0);
                let max_ts = rows.last().map(|r| r.ts).unwrap_or(0);
                let hw_agg = if !rows.is_empty() {
                    query_hw_window_stats(conn, min_ts - 5, max_ts + 5)?
                } else {
                    HwWindowAgg::default()
                };
                Ok((rows, hw_agg))
            })
            .map_err(|e| {
                if let Some(msg) = e.strip_prefix("BAD_REQUEST:") {
                    CaptureSessionError::BadRequest(msg.to_string())
                } else {
                    CaptureSessionError::Internal(e)
                }
            })?;

        if rows.is_empty() {
            return Err(CaptureSessionError::NotFound(
                "no requests found for that session".to_string(),
            ));
        }

        let timed_rows: Vec<&RequestRecord> = rows
            .iter()
            .filter(|r| r.decode_x10.is_some() || r.ttft_ms.is_some())
            .collect();
        if timed_rows.is_empty() {
            return Err(CaptureSessionError::Untimed(format!(
                "Session has {} turn(s) but zero measured decode/TTFT timings (native agent logs omit per-turn timings). Route your harness through `ghnt serve --proxy` or a timed engine log to capture decode speed and TTFT.",
                rows.len()
            )));
        }

        let dominant_str = |extract: fn(&RequestRecord) -> &str| -> String {
            let mut counts: HashMap<&str, i64> = HashMap::new();
            for r in &rows {
                let v = extract(r).trim();
                if !v.is_empty() {
                    *counts.entry(v).or_insert(0) += (r.input_tokens + r.output_tokens).max(1);
                }
            }
            counts
                .into_iter()
                .max_by_key(|(_, w)| *w)
                .map(|(k, _)| k.to_string())
                .unwrap_or_default()
        };

        let model = dominant_str(|r| &r.model);
        let harness = {
            let h = dominant_str(|r| &r.client);
            if h.is_empty() {
                "proxy".to_string()
            } else {
                h
            }
        };
        let engine = {
            let e = dominant_str(|r| &r.engine);
            if e.is_empty() {
                "proxy".to_string()
            } else {
                e
            }
        };

        let total_input: i64 = rows.iter().map(|r| r.input_tokens.max(0)).sum();
        let total_cached: i64 = rows.iter().map(|r| r.cached_tokens.max(0)).sum();
        let total_output: i64 = rows.iter().map(|r| r.output_tokens.max(0)).sum();
        let err_turns: usize = rows.iter().filter(|r| r.status != 200).count();
        let overall_cache_pct = if total_input > 0 {
            Some(((total_cached as f64 / total_input as f64) * 1000.0).round() / 10.0)
        } else {
            None
        };

        // Depth buckets for standardized session curve
        const BUCKETS: &[(&str, i64, i64, i64)] = &[
            ("pp<=2K", 0, 2048, 1024),
            ("pp2K-8K", 2049, 8192, 4096),
            ("pp8K-16K", 8193, 16384, 12288),
            ("pp16K-32K", 16385, 32768, 24576),
            ("pp32K-64K", 32769, 65536, 49152),
            ("pp64K+", 65537, i64::MAX, 98304),
        ];

        let mut points = Vec::new();
        for &(label, lo, hi, target_depth) in BUCKETS {
            let bucket_rows: Vec<&RequestRecord> = timed_rows
                .iter()
                .copied()
                .filter(|r| r.input_tokens >= lo && r.input_tokens <= hi)
                .collect();
            if bucket_rows.is_empty() {
                continue;
            }
            let mut decs: Vec<f64> = bucket_rows
                .iter()
                .filter_map(|r| r.decode_x10.filter(|&d| d > 0).map(|d| d as f64 / 10.0))
                .collect();
            let mut pps: Vec<f64> = bucket_rows
                .iter()
                .filter_map(|r| {
                    let ttft = r.ttft_ms.filter(|&t| t > 0)?;
                    let fresh = (r.input_tokens - r.cached_tokens).max(0);
                    if fresh > 0 {
                        Some(fresh as f64 / (ttft as f64 / 1000.0))
                    } else {
                        None
                    }
                })
                .collect();
            let mut ttfts: Vec<f64> = bucket_rows
                .iter()
                .filter_map(|r| r.ttft_ms.filter(|&t| t >= 0).map(|t| t as f64))
                .collect();
            let mut ttfas: Vec<f64> = bucket_rows
                .iter()
                .filter_map(|r| r.ttfa_ms.filter(|&t| t >= 0).map(|t| t as f64))
                .collect();
            let mut depths: Vec<f64> = bucket_rows.iter().map(|r| r.input_tokens as f64).collect();
            let mut gens: Vec<f64> = bucket_rows.iter().map(|r| r.output_tokens as f64).collect();

            let b_in: i64 = bucket_rows.iter().map(|r| r.input_tokens.max(0)).sum();
            let b_ca: i64 = bucket_rows.iter().map(|r| r.cached_tokens.max(0)).sum();
            let b_cache = if b_in > 0 {
                Some(((b_ca as f64 / b_in as f64) * 1000.0).round() / 10.0)
            } else {
                None
            };
            let tg_med = quantile(&mut decs, 0.5).map(|v| (v * 10.0).round() / 10.0);
            let pp_med = quantile(&mut pps, 0.5).map(|v| v.round());
            let tok_w = match (tg_med, hw_agg.avg_power_w) {
                (Some(t), Some(w)) if w > 1.0 => Some(((t / w) * 100.0).round() / 100.0),
                _ => None,
            };

            points.push(BenchPoint {
                seq: points.len() as i64,
                label: label.to_string(),
                target_depth,
                prompt_depth: quantile(&mut depths, 0.5)
                    .unwrap_or(target_depth as f64)
                    .round() as i64,
                gen_tokens: quantile(&mut gens, 0.5).unwrap_or(0.0).round() as i64,
                cold_vs_warm: if b_cache.is_some_and(|c| c >= 25.0) {
                    "warm".to_string()
                } else {
                    "cold".to_string()
                },
                reps: bucket_rows.len() as i64,
                pp_tps: pp_med,
                pp_stddev: sample_stddev(&pps).map(|v| v.round()),
                tg_tps: tg_med,
                tg_stddev: sample_stddev(&decs).map(|v| (v * 10.0).round() / 10.0),
                ttft_ms: quantile(&mut ttfts, 0.5).map(|v| v.round() as i64),
                ttfa_ms: quantile(&mut ttfas, 0.5).map(|v| v.round() as i64),
                cache_hit_pct: b_cache,
                peak_vram_bytes: hw_agg.peak_vram_bytes,
                avg_power_w: hw_agg.avg_power_w,
                tok_per_watt: tok_w,
                duration_ms: Some(
                    bucket_rows
                        .iter()
                        .filter_map(|r| r.duration_ms.filter(|&d| d > 0))
                        .sum(),
                ),
                finish: "stop".to_string(),
                extras: serde_json::json!({}),
            });
        }

        let mut all_decs: Vec<f64> = timed_rows
            .iter()
            .filter_map(|r| r.decode_x10.filter(|&d| d > 0).map(|d| d as f64 / 10.0))
            .collect();
        let mut all_pps: Vec<f64> = timed_rows
            .iter()
            .filter_map(|r| {
                let ttft = r.ttft_ms.filter(|&t| t > 0)?;
                let fresh = (r.input_tokens - r.cached_tokens).max(0);
                if fresh > 0 {
                    Some(fresh as f64 / (ttft as f64 / 1000.0))
                } else {
                    None
                }
            })
            .collect();
        let mut all_ttfts: Vec<f64> = timed_rows
            .iter()
            .filter_map(|r| r.ttft_ms.filter(|&t| t >= 0).map(|t| t as f64))
            .collect();
        let mut all_ttfas: Vec<f64> = timed_rows
            .iter()
            .filter_map(|r| r.ttfa_ms.filter(|&t| t >= 0).map(|t| t as f64))
            .collect();

        let tg_tps = quantile(&mut all_decs, 0.5).map(|v| (v * 10.0).round() / 10.0);
        let pp_tps = quantile(&mut all_pps, 0.5).map(|v| v.round());
        let tok_per_watt = match (tg_tps, hw_agg.avg_power_w) {
            (Some(t), Some(w)) if w > 1.0 => Some(((t / w) * 100.0).round() / 100.0),
            _ => None,
        };
        let min_ts = rows
            .first()
            .map(|r| r.ts)
            .unwrap_or_else(|| Utc::now().timestamp());
        let max_ts = rows.last().map(|r| r.ts).unwrap_or(min_ts);
        let wall_ms = ((max_ts - min_ts).max(0) * 1000).max(
            rows.iter()
                .filter_map(|r| r.duration_ms.filter(|&d| d > 0))
                .sum(),
        );
        let (hw_fp, hw_label, gpus, cpu_model, ram_total_bytes, os_arch) = hw;
        let run_id = uuid::Uuid::new_v4().to_string();
        let captured_sk =
            session_key.unwrap_or_else(|| format!("inferred:{harness}:{model}:{min_ts}"));

        let detail = BenchRunDetail {
            run: BenchRun {
                id: run_id,
                schema_version: BENCH_SCHEMA_VERSION.to_string(),
                ts: max_ts,
                status: "completed".to_string(),
                source: "harness_session_capture".to_string(),
                timing_source: "proxy_log".to_string(),
                suite_id: SUITE_HARNESS_SESSION_ID.to_string(),
                suite_version: 1,
                import_hash: None,
                model,
                quant: req.quant.clone().unwrap_or_default().trim().to_string(),
                kv_quant: req.kv_quant.clone().unwrap_or_default().trim().to_string(),
                flash_attn: None,
                context_len: req.context_len.filter(|&v| v > 0),
                engine,
                engine_version: req
                    .engine_version
                    .clone()
                    .unwrap_or_default()
                    .trim()
                    .to_string(),
                speculative_mode: String::new(),
                harness,
                session_key: captured_sk,
                hardware_fingerprint: hw_fp,
                hardware_label: hw_label,
                gpus,
                cpu_model,
                ram_total_bytes,
                os_arch,
                pp_tps,
                pp_stddev: sample_stddev(&all_pps).map(|v| v.round()),
                tg_tps,
                tg_stddev: sample_stddev(&all_decs).map(|v| (v * 10.0).round() / 10.0),
                ttft_ms: quantile(&mut all_ttfts, 0.5).map(|v| v.round() as i64),
                ttfa_ms: quantile(&mut all_ttfas, 0.5).map(|v| v.round() as i64),
                cache_hit_pct: overall_cache_pct,
                warm_ttft_ms: None,
                peak_vram_bytes: hw_agg.peak_vram_bytes,
                peak_ram_bytes: hw_agg.peak_ram_bytes,
                peak_temp_c: hw_agg.peak_temp_c,
                avg_power_w: hw_agg.avg_power_w,
                tok_per_watt,
                duration_ms: Some(wall_ms),
                notes: req.notes.clone().unwrap_or_default().trim().to_string(),
                tags: vec![],
                extras: serde_json::json!({
                    "total_turns": rows.len(),
                    "timed_turns": timed_rows.len(),
                    "error_turns": err_turns,
                    "total_input_tokens": total_input,
                    "total_output_tokens": total_output,
                    "total_cached_tokens": total_cached,
                    "hw_samples_matched": hw_agg.sample_count,
                }),
            },
            points,
        };

        self.insert_bench_run(&detail)
            .map_err(CaptureSessionError::Internal)?;
        Ok(detail)
    }

    /// Fetch recent hardware telemetry samples from `hw_samples` over the last `minutes` (downsampled to `max_points`).
    pub fn query_hw_history(
        &self,
        minutes: u32,
        max_points: usize,
    ) -> Result<Vec<HwHistoryPoint>, String> {
        let mins = minutes.clamp(1, 24 * 60) as i64;
        let cap = max_points.clamp(1, 360);
        let cutoff = Utc::now().timestamp() - mins * 60;
        self.with_reader(|conn| {
            let mut stmt = conn
                .prepare(
                    "SELECT ts, gpu_index, gpu_util, gpu_temp, gpu_power_mw, vram_used_bytes, cpu_pct_x10, ram_used_bytes
                     FROM hw_samples
                     WHERE ts >= ?1
                     ORDER BY ts ASC, gpu_index ASC",
                )
                .map_err(|e| format!("hw history prepare: {e}"))?;
            let iter = stmt
                .query_map(params![cutoff], |r| {
                    let pwr_mw: Option<i64> = r.get(4)?;
                    let cpu_x10: Option<i64> = r.get(6)?;
                    Ok(HwHistoryPoint {
                        ts: r.get(0)?,
                        gpu_index: r.get(1)?,
                        gpu_util: r.get(2)?,
                        gpu_temp_c: r.get(3)?,
                        gpu_power_w: pwr_mw.map(|mw| (mw as f64 / 100.0).round() / 10.0),
                        vram_used_bytes: r.get(5)?,
                        cpu_pct: cpu_x10.map(|c| c as f64 / 10.0),
                        ram_used_bytes: r.get(7)?,
                    })
                })
                .map_err(|e| format!("hw history query: {e}"))?;
            let mut all = Vec::new();
            for item in iter {
                all.push(item.map_err(|e| format!("hw history row: {e}"))?);
            }
            if all.len() <= cap {
                return Ok(all);
            }
            let step = (all.len() as f64) / (cap as f64);
            let mut sampled = Vec::with_capacity(cap);
            for i in 0..cap {
                let idx = ((i as f64) * step).floor() as usize;
                sampled.push(all[idx.min(all.len() - 1)].clone());
            }
            Ok(sampled)
        })
    }

    fn query_filtered_requests(
        &self,
        filter: &QueryFilter,
        max_rows: usize,
    ) -> Result<Vec<RequestRecord>, String> {
        let (start, end, _) = self.resolve_bounds(filter);
        let cap = max_rows.clamp(1, 250_000) as i64;
        self.with_reader(|conn| {
            let mut clauses: Vec<String> = Vec::new();
            let mut bind: Vec<rusqlite::types::Value> = Vec::new();
            if let Some(s) = start {
                clauses.push("ts >= ?".to_string());
                bind.push(rusqlite::types::Value::Integer(s));
            }
            if let Some(u) = end {
                clauses.push("ts <= ?".to_string());
                bind.push(rusqlite::types::Value::Integer(u));
            }
            self.append_dim_filters(filter, &mut clauses, &mut bind, true);
            let where_sql = if clauses.is_empty() {
                String::new()
            } else {
                format!(" WHERE {}", clauses.join(" AND "))
            };
            let sql = format!(
                "SELECT ts, source, model, client, engine, via, status,
                        input_tokens, output_tokens, cached_tokens, reasoning_tokens,
                        duration_ms, ttft_ms, ttfa_ms, decode_x10, finish, trace_id, session_key
                 FROM (
                     SELECT id, ts, source, model, client, engine, via, status,
                            input_tokens, output_tokens, cached_tokens, reasoning_tokens,
                            duration_ms, ttft_ms, ttfa_ms, decode_x10, finish, trace_id, session_key
                     FROM requests{where_sql}
                     ORDER BY ts DESC, id DESC
                     LIMIT ?
                 ) sub
                 ORDER BY ts ASC, id ASC"
            );
            bind.push(rusqlite::types::Value::Integer(cap));
            let mut stmt = conn
                .prepare(&sql)
                .map_err(|e| format!("filtered requests prepare: {e}"))?;
            let iter = stmt
                .query_map(
                    rusqlite::params_from_iter(bind.iter()),
                    row_to_request_record,
                )
                .map_err(|e| format!("filtered requests query: {e}"))?;
            let mut out = Vec::new();
            for item in iter {
                out.push(item.map_err(|e| format!("filtered requests row: {e}"))?);
            }
            Ok(out)
        })
    }

    fn est_wasted_cache_cost(&self, model: &str, fresh: i64) -> Option<f64> {
        let guard = self.pricing.read().unwrap();
        let p = resolve_model_price_detailed(
            model,
            &guard.db_overrides,
            &guard.cost_cfg.mappings,
            guard.synced_prices.as_ref(),
        )
        .2?;
        let diff = (p.input_per_1m - p.cached).max(0.0);
        let usd = (fresh.max(0) as f64 * diff) / 1_000_000.0;
        Some(usd * guard.cost_cfg.fx_per_usd)
    }

    /// Root-cause performance diagnostics: Read/Think/Answer latency anatomy, context-depth scaling
    /// bands, prefix-cache-miss offenders, reliability/silent-failure breakdown, and automated findings.
    pub fn query_diagnostics(
        &self,
        filter: &QueryFilter,
        top_offenders: usize,
    ) -> Result<DiagnosticsReport, String> {
        const CONTEXT_BANDS: &[(&str, &str, i64, i64)] = &[
            ("0-8k", "0-8K", 0, 8192),
            ("8-32k", "8-32K", 8192, 32768),
            ("32-64k", "32-64K", 32768, 65536),
            ("64-128k", "64-128K", 65536, 131072),
            ("128k+", "128K+", 131072, i64::MAX),
        ];

        let rows = self.query_filtered_requests(filter, 100_000)?;
        let offender_cap = top_offenders.clamp(1, 50);

        let mut total_inp = 0i64;
        let mut total_cached = 0i64;
        let mut total_fresh = 0i64;
        let mut total_out = 0i64;
        let mut total_reasoning = 0i64;

        let mut read_ms_v: Vec<f64> = Vec::new();
        let mut think_ms_v: Vec<f64> = Vec::new();
        let mut answer_ms_v: Vec<f64> = Vec::new();
        let mut turn_ms_v: Vec<f64> = Vec::new();
        let mut decs: Vec<f64> = Vec::new();
        let mut pres: Vec<f64> = Vec::new();
        let mut ttfa_total_n = 0usize;
        let mut ttfa_measured_n = 0usize;

        struct BandAcc {
            id: &'static str,
            label: &'static str,
            min: i64,
            max: i64,
            reqs: usize,
            inp: i64,
            cached: i64,
            fresh: i64,
            ttfts: Vec<f64>,
            ttfas: Vec<f64>,
            decs: Vec<f64>,
            pres: Vec<f64>,
        }
        let mut bands: Vec<BandAcc> = CONTEXT_BANDS
            .iter()
            .map(|&(id, label, min, max)| BandAcc {
                id,
                label,
                min,
                max,
                reqs: 0,
                inp: 0,
                cached: 0,
                fresh: 0,
                ttfts: Vec::new(),
                ttfas: Vec::new(),
                decs: Vec::new(),
                pres: Vec::new(),
            })
            .collect();

        let mut offenders: Vec<CacheMissOffender> = Vec::new();
        let mut miss_fresh_sum = 0i64;

        let mut counts = IssueCounts::default();
        struct SourceAcc {
            model: String,
            client: String,
            engine: String,
            reqs: usize,
            http_error: usize,
            truncated: usize,
            disconnect: usize,
            upstream_error: usize,
            zero_output: usize,
        }
        let mut by_source: HashMap<(String, String, String), SourceAcc> = HashMap::new();
        let mut issue_samples: Vec<ReliabilitySample> = Vec::new();

        for r in &rows {
            let inp = r.input_tokens.max(0);
            let cached = r.cached_tokens.max(0).min(inp);
            let fresh = (inp - cached).max(0);
            let out = r.output_tokens.max(0);
            let reas = r.reasoning_tokens.max(0);
            total_inp += inp;
            total_cached += cached;
            total_fresh += fresh;
            total_out += out;
            total_reasoning += reas;

            let dec_tps = r
                .decode_x10
                .filter(|&d| d > 0 && out > 1)
                .map(|d| d as f64 / 10.0);
            let ttft_ms_f = r.ttft_ms.filter(|&t| t >= 0).map(|t| t as f64);
            let prefill_tps = match (fresh >= 128, r.ttft_ms) {
                (true, Some(t)) if t > 50 => Some(fresh as f64 / (t as f64 / 1000.0)),
                _ => None,
            };
            let (est_ttfa_ms, ttfa_measured) = if let Some(ta) = r.ttfa_ms.filter(|&v| v >= 0) {
                (Some(ta as f64), true)
            } else if let Some(t) = ttft_ms_f {
                if reas == 0 {
                    (Some(t), false)
                } else if let Some(dx) = r.decode_x10.filter(|&d| d > 0) {
                    (Some(t + (reas as f64 / (dx as f64 / 10.0)) * 1000.0), false)
                } else {
                    (None, false)
                }
            } else {
                (None, false)
            };

            if let Some(d) = dec_tps {
                decs.push(d);
            }
            if let Some(p) = prefill_tps {
                pres.push(p);
            }
            if est_ttfa_ms.is_some() {
                ttfa_total_n += 1;
                if ttfa_measured {
                    ttfa_measured_n += 1;
                }
            }

            if let (Some(read_ms), Some(dur_ms)) = (ttft_ms_f, r.duration_ms.map(|d| d as f64)) {
                if dur_ms >= read_ms {
                    let gen_ms = (dur_ms - read_ms).max(0.0);
                    let think_ms = if ttfa_measured {
                        est_ttfa_ms
                            .filter(|&ta| ta >= read_ms)
                            .map(|ta| (ta - read_ms).min(gen_ms).max(0.0))
                            .unwrap_or(0.0)
                    } else if out > 0 && reas > 0 {
                        gen_ms * ((reas as f64 / out as f64).min(1.0))
                    } else {
                        0.0
                    };
                    let answer_ms = (gen_ms - think_ms).max(0.0);
                    read_ms_v.push(read_ms);
                    think_ms_v.push(think_ms);
                    answer_ms_v.push(answer_ms);
                    turn_ms_v.push(dur_ms);
                }
            } else if let Some(read_ms) = ttft_ms_f {
                read_ms_v.push(read_ms);
            }

            if inp > 0 {
                if let Some(b) = bands.iter_mut().find(|b| inp >= b.min && inp < b.max) {
                    b.reqs += 1;
                    b.inp += inp;
                    b.cached += cached;
                    b.fresh += fresh;
                    if let Some(t) = ttft_ms_f {
                        b.ttfts.push(t);
                    }
                    if let Some(ta) = est_ttfa_ms {
                        b.ttfas.push(ta);
                    }
                    if let Some(d) = dec_tps {
                        b.decs.push(d);
                    }
                    if let Some(p) = prefill_tps {
                        b.pres.push(p);
                    }
                }
            }

            let cache_rate = if inp > 0 {
                cached as f64 / inp as f64
            } else {
                1.0
            };
            if fresh >= 1024 && cache_rate < 0.70 {
                miss_fresh_sum += fresh;
                offenders.push(CacheMissOffender {
                    ts: r.ts,
                    model: r.model.clone(),
                    client: r.client.clone(),
                    engine: r.engine.clone(),
                    session_key: r.session_key.clone(),
                    trace_id: r.trace_id.clone(),
                    input_tokens: inp,
                    cached_tokens: cached,
                    fresh_tokens: fresh,
                    cache_pct: (cache_rate * 1000.0).round() / 10.0,
                    ttft_ms: r.ttft_ms,
                    wasted_cloud_cost: self.est_wasted_cache_cost(&r.model, fresh),
                });
            }

            let issue = classify_request_issue(r);
            match issue {
                "http_error" => counts.http_error += 1,
                "truncated" => counts.truncated += 1,
                "disconnect" => counts.disconnect += 1,
                "upstream_error" => counts.upstream_error += 1,
                "zero_output" => counts.zero_output += 1,
                _ => counts.ok += 1,
            }

            let sk = (r.model.clone(), r.client.clone(), r.engine.clone());
            let sa = by_source.entry(sk).or_insert_with(|| SourceAcc {
                model: r.model.clone(),
                client: r.client.clone(),
                engine: r.engine.clone(),
                reqs: 0,
                http_error: 0,
                truncated: 0,
                disconnect: 0,
                upstream_error: 0,
                zero_output: 0,
            });
            sa.reqs += 1;
            match issue {
                "http_error" => sa.http_error += 1,
                "truncated" => sa.truncated += 1,
                "disconnect" => sa.disconnect += 1,
                "upstream_error" => sa.upstream_error += 1,
                "zero_output" => sa.zero_output += 1,
                _ => {}
            }

            if issue != "ok" {
                issue_samples.push(ReliabilitySample {
                    ts: r.ts,
                    model: r.model.clone(),
                    client: r.client.clone(),
                    engine: r.engine.clone(),
                    session_key: r.session_key.clone(),
                    trace_id: r.trace_id.clone(),
                    status: r.status,
                    finish: r.finish.clone(),
                    issue: issue.to_string(),
                    input_tokens: inp,
                    output_tokens: out,
                    duration_ms: r.duration_ms,
                });
            }
        }

        offenders.sort_by_key(|a| std::cmp::Reverse(a.fresh_tokens));
        let offender_count = offenders.len();
        offenders.truncate(offender_cap);

        issue_samples.sort_by_key(|a| std::cmp::Reverse(a.ts));
        issue_samples.truncate(offender_cap);

        let mut source_rows: Vec<ReliabilitySourceRow> = by_source
            .into_values()
            .filter_map(|s| {
                let issues =
                    s.http_error + s.truncated + s.disconnect + s.upstream_error + s.zero_output;
                if issues == 0 {
                    return None;
                }
                Some(ReliabilitySourceRow {
                    model: s.model,
                    client: s.client,
                    engine: s.engine,
                    reqs: s.reqs,
                    issues,
                    issue_rate: if s.reqs > 0 {
                        issues as f64 / s.reqs as f64
                    } else {
                        0.0
                    },
                    http_error: s.http_error,
                    truncated: s.truncated,
                    disconnect: s.disconnect,
                    upstream_error: s.upstream_error,
                    zero_output: s.zero_output,
                })
            })
            .collect();
        source_rows.sort_by_key(|a| std::cmp::Reverse(a.issues));
        source_rows.truncate(15);

        let context_bands: Vec<ContextBandDiag> = bands
            .into_iter()
            .map(|mut b| ContextBandDiag {
                id: b.id.to_string(),
                label: b.label.to_string(),
                reqs: b.reqs,
                cache_rate: if b.inp > 0 {
                    Some(b.cached as f64 / b.inp as f64)
                } else {
                    None
                },
                avg_fresh_tokens: if b.reqs > 0 {
                    (b.fresh as f64 / b.reqs as f64).round()
                } else {
                    0.0
                },
                ttft_p50_ms: quantile(&mut b.ttfts, 0.5).map(|v| v.round()),
                ttft_p95_ms: quantile(&mut b.ttfts, 0.95).map(|v| v.round()),
                ttfa_p50_ms: quantile(&mut b.ttfas, 0.5).map(|v| v.round()),
                decode_p50_tps: quantile(&mut b.decs, 0.5).map(|v| (v * 10.0).round() / 10.0),
                prefill_p50_tps: quantile(&mut b.pres, 0.5).map(|v| v.round()),
            })
            .collect();

        let ttfa_provenance = if ttfa_total_n == 0 {
            "none"
        } else if ttfa_measured_n == ttfa_total_n {
            "measured"
        } else if ttfa_measured_n > 0 {
            "mix"
        } else {
            "modeled"
        }
        .to_string();

        let latency_phases = PhaseAnatomy {
            read_p50_ms: quantile(&mut read_ms_v, 0.5).map(|v| v.round()),
            read_p95_ms: quantile(&mut read_ms_v, 0.95).map(|v| v.round()),
            think_p50_ms: quantile(&mut think_ms_v, 0.5).map(|v| v.round()),
            think_p95_ms: quantile(&mut think_ms_v, 0.95).map(|v| v.round()),
            answer_p50_ms: quantile(&mut answer_ms_v, 0.5).map(|v| v.round()),
            answer_p95_ms: quantile(&mut answer_ms_v, 0.95).map(|v| v.round()),
            turn_p50_ms: quantile(&mut turn_ms_v, 0.5).map(|v| v.round()),
            turn_p95_ms: quantile(&mut turn_ms_v, 0.95).map(|v| v.round()),
            decode_p50_tps: quantile(&mut decs, 0.5).map(|v| (v * 10.0).round() / 10.0),
            decode_p95_tps: quantile(&mut decs, 0.95).map(|v| (v * 10.0).round() / 10.0),
            prefill_p50_tps: quantile(&mut pres, 0.5).map(|v| v.round()),
            prefill_p95_tps: quantile(&mut pres, 0.95).map(|v| v.round()),
            reasoning_share: if total_out > 0 {
                Some(((total_reasoning as f64 / total_out as f64) * 1000.0).round() / 1000.0)
            } else {
                None
            },
            ttfa_measured_count: ttfa_measured_n,
            ttfa_provenance,
        };

        let overall_cache_rate = if total_inp > 0 {
            Some(total_cached as f64 / total_inp as f64)
        } else {
            None
        };
        let miss_fresh_share = if total_fresh > 0 {
            miss_fresh_sum as f64 / total_fresh as f64
        } else {
            0.0
        };

        let total = rows.len();
        let silent_issues =
            counts.truncated + counts.disconnect + counts.upstream_error + counts.zero_output;
        let total_issues = counts.http_error + silent_issues;
        let clean_rate = if total > 0 {
            counts.ok as f64 / total as f64
        } else {
            1.0
        };

        // Synthesize ranked diagnostic findings to guide model & serving optimization
        let mut findings: Vec<DiagnosticFinding> = Vec::new();
        if total > 0 {
            let trunc_pct = (counts.truncated as f64 / total as f64) * 100.0;
            if counts.truncated >= 2 && trunc_pct >= 5.0 {
                findings.push(DiagnosticFinding {
                    severity: "high".to_string(),
                    category: "reliability".to_string(),
                    title: format!("High output truncation rate ({trunc_pct:.1}%)"),
                    detail: format!(
                        "{} of {total} requests ended with finish=length/max_tokens. Increase max_tokens/context_len or tighten reasoning budgets.",
                        counts.truncated
                    ),
                });
            }
            let err_pct = (counts.http_error as f64 / total as f64) * 100.0;
            if counts.http_error >= 2 && err_pct >= 5.0 {
                findings.push(DiagnosticFinding {
                    severity: "high".to_string(),
                    category: "reliability".to_string(),
                    title: format!("Elevated HTTP error rate ({err_pct:.1}%)"),
                    detail: format!(
                        "{} of {total} requests returned non-200 HTTP status. Inspect reliability.recent_issues and engine VRAM/slot saturation.",
                        counts.http_error
                    ),
                });
            }
            if offender_count >= 2 && miss_fresh_share >= 0.35 {
                findings.push(DiagnosticFinding {
                    severity: "high".to_string(),
                    category: "cache".to_string(),
                    title: format!(
                        "Prefix-cache misses drive {:.0}% of fresh prefill tokens",
                        miss_fresh_share * 100.0
                    ),
                    detail: format!(
                        "{offender_count} requests had >=1024 fresh tokens with <70% cache hit. Check prompt prefix stability, KV cache capacity, or slot eviction."
                    ),
                });
            } else if total >= 10 {
                if let Some(cr) = overall_cache_rate {
                    if cr < 0.50 {
                        findings.push(DiagnosticFinding {
                            severity: "medium".to_string(),
                            category: "cache".to_string(),
                            title: format!("Low overall prefix cache hit rate ({:.1}%)", cr * 100.0),
                            detail: "Less than half of input tokens hit KV cache; verify KV cache size, slot reuse, or dynamic system-prompt prefixes.".to_string(),
                        });
                    }
                }
            }
            if let Some(base_dec) =
                context_bands.first().and_then(
                    |b| {
                        if b.reqs >= 3 {
                            b.decode_p50_tps
                        } else {
                            None
                        }
                    },
                )
            {
                for b in context_bands.iter().skip(2) {
                    if b.reqs >= 3 {
                        if let Some(d) = b.decode_p50_tps {
                            let drop_pct = ((base_dec - d) / base_dec) * 100.0;
                            if drop_pct >= 25.0 {
                                findings.push(DiagnosticFinding {
                                    severity: "medium".to_string(),
                                    category: "context_scaling".to_string(),
                                    title: format!(
                                        "Decode throughput drops {:.0}% at {} context",
                                        drop_pct, b.label
                                    ),
                                    detail: format!(
                                        "Median decode falls from {base_dec:.1} t/s (0-8K) to {d:.1} t/s ({}, n={}). Consider KV quantization (fp8/q8_0), FlashAttention, or tighter context compaction.",
                                        b.label, b.reqs
                                    ),
                                });
                                break;
                            }
                        }
                    }
                }
            }
            if let (Some(think), Some(turn)) =
                (latency_phases.think_p50_ms, latency_phases.turn_p50_ms)
            {
                if turn > 0.0 && think >= 1000.0 && (think / turn) >= 0.60 {
                    findings.push(DiagnosticFinding {
                        severity: "info".to_string(),
                        category: "reasoning_latency".to_string(),
                        title: format!(
                            "Reasoning phase consumes {:.0}% of median turn latency",
                            (think / turn) * 100.0
                        ),
                        detail: format!(
                            "Median thinking latency is {:.0} ms out of {:.0} ms total turn. Test no_think or lower reasoning effort for fast coding loops.",
                            think, turn
                        ),
                    });
                }
            }
        }

        let (currency, currency_symbol) = {
            let p = self.pricing.read().unwrap();
            (
                p.cost_cfg.currency.clone(),
                p.cost_cfg.currency_symbol.clone(),
            )
        };
        Ok(DiagnosticsReport {
            reqs: total,
            currency,
            currency_symbol,
            latency_phases,
            context_bands,
            cache: CacheDiag {
                overall_cache_rate,
                total_input_tokens: total_inp,
                total_cached_tokens: total_cached,
                total_fresh_tokens: total_fresh,
                offender_count,
                miss_fresh_share,
                top_offenders: offenders,
            },
            reliability: ReliabilityDiag {
                total,
                clean_rate,
                total_issues,
                silent_issues,
                counts,
                by_source: source_rows,
                recent_issues: issue_samples,
            },
            findings,
        })
    }

    fn build_session_groups(
        &self,
        rows: Vec<RequestRecord>,
        idle_gap_s: i64,
    ) -> Vec<(String, bool, Vec<RequestRecord>)> {
        let mut explicit: HashMap<String, Vec<RequestRecord>> = HashMap::new();
        let mut inferred_active: HashMap<(String, String), usize> = HashMap::new();
        let mut inferred_groups: Vec<(String, Vec<RequestRecord>)> = Vec::new();

        for r in rows {
            if !r.session_key.trim().is_empty() {
                explicit.entry(r.session_key.clone()).or_default().push(r);
            } else {
                let k = (r.client.clone(), r.model.clone());
                let append_existing = inferred_active
                    .get(&k)
                    .copied()
                    .and_then(|idx| {
                        inferred_groups
                            .get(idx)
                            .and_then(|(_, v)| v.last().map(|last| (idx, last.ts)))
                    })
                    .filter(|(_, last_ts)| r.ts - *last_ts <= idle_gap_s)
                    .map(|(idx, _)| idx);
                if let Some(idx) = append_existing {
                    inferred_groups[idx].1.push(r);
                } else {
                    let id = format!("inferred:{}:{}", r.client, r.ts);
                    let idx = inferred_groups.len();
                    inferred_groups.push((id, vec![r]));
                    inferred_active.insert(k, idx);
                }
            }
        }

        let mut groups = Vec::with_capacity(explicit.len() + inferred_groups.len());
        for (id, turns) in explicit {
            groups.push((id, false, turns));
        }
        for (id, turns) in inferred_groups {
            groups.push((id, true, turns));
        }
        groups
    }

    fn summarize_session_group(
        &self,
        session_key: String,
        inferred: bool,
        turns: &[RequestRecord],
    ) -> SessionSummary {
        let mut inp = 0i64;
        let mut cached = 0i64;
        let mut out = 0i64;
        let mut reasoning = 0i64;
        let mut dur_ms_sum = 0i64;
        let mut errs = 0usize;
        let mut truncated = 0usize;
        let mut peak_ctx = 0i64;
        let mut cloud_sum = 0.0f64;
        let mut has_cloud = false;
        let mut models: Vec<String> = Vec::new();
        let mut engines: Vec<String> = Vec::new();
        let mut decs: Vec<f64> = Vec::new();
        let mut ttfts: Vec<f64> = Vec::new();

        for r in turns {
            let r_inp = r.input_tokens.max(0);
            let r_ca = r.cached_tokens.max(0).min(r_inp);
            let r_out = r.output_tokens.max(0);
            inp += r_inp;
            cached += r_ca;
            out += r_out;
            reasoning += r.reasoning_tokens.max(0);
            if r_inp > peak_ctx {
                peak_ctx = r_inp;
            }
            if let Some(d) = r.duration_ms.filter(|&d| d > 0) {
                dur_ms_sum += d;
            }
            if r.status != 200 {
                errs += 1;
            }
            if classify_request_issue(r) == "truncated" {
                truncated += 1;
            }
            if !models.contains(&r.model) {
                models.push(r.model.clone());
            }
            if !engines.contains(&r.engine) {
                engines.push(r.engine.clone());
            }
            if let Some(dx) = r.decode_x10.filter(|&d| d > 0 && r_out > 1) {
                decs.push(dx as f64 / 10.0);
            }
            if let Some(t) = r.ttft_ms.filter(|&t| t >= 0) {
                ttfts.push(t as f64);
            }
            if let Some(cc) = self.est_cloud_cost(&r.model, r_inp, r_ca, r_out) {
                cloud_sum += cc;
                has_cloud = true;
            }
        }

        let first = &turns[0];
        let last = &turns[turns.len() - 1];
        let model_label = if models.len() <= 1 {
            first.model.clone()
        } else {
            format!("{} (+{})", first.model, models.len() - 1)
        };
        let engine_label = if engines.len() <= 1 {
            first.engine.clone()
        } else {
            format!("{} (+{})", first.engine, engines.len() - 1)
        };

        SessionSummary {
            session_key,
            inferred,
            client: first.client.clone(),
            model: model_label,
            engine: engine_label,
            start_ts: first.ts,
            end_ts: last.ts,
            wall_s: (last.ts - first.ts).max(0),
            active_s: ((dur_ms_sum as f64 / 1000.0) * 10.0).round() / 10.0,
            turn_count: turns.len(),
            input_tokens: inp,
            cached_tokens: cached,
            fresh_tokens: (inp - cached).max(0),
            output_tokens: out,
            reasoning_tokens: reasoning,
            total_tokens: inp + out,
            peak_context_tokens: peak_ctx,
            cache_rate: if inp > 0 {
                Some(cached as f64 / inp as f64)
            } else {
                None
            },
            decode_p50_tps: quantile(&mut decs, 0.5).map(|v| (v * 10.0).round() / 10.0),
            ttft_p50_ms: quantile(&mut ttfts, 0.5).map(|v| v.round()),
            cloud_cost: if has_cloud { Some(cloud_sum) } else { None },
            errs,
            truncated,
        }
    }

    /// List coding-agent sessions (explicit `session_key` + 10-minute idle clustering for untagged rows).
    pub fn query_sessions(
        &self,
        filter: &QueryFilter,
        sort: &str,
        limit: usize,
    ) -> Result<Vec<SessionSummary>, String> {
        let rows = self.query_filtered_requests(filter, 100_000)?;
        let groups = self.build_session_groups(rows, 600);
        let mut summaries: Vec<SessionSummary> = groups
            .into_iter()
            .filter(|(_, _, turns)| !turns.is_empty())
            .map(|(id, inferred, turns)| self.summarize_session_group(id, inferred, &turns))
            .collect();

        match sort {
            "tokens" => summaries.sort_by_key(|a| std::cmp::Reverse(a.total_tokens)),
            "turns" => summaries.sort_by_key(|a| std::cmp::Reverse(a.turn_count)),
            "cache_worst" => summaries.sort_by(|a, b| {
                a.cache_rate
                    .unwrap_or(1.0)
                    .total_cmp(&b.cache_rate.unwrap_or(1.0))
                    .then_with(|| b.fresh_tokens.cmp(&a.fresh_tokens))
            }),
            "errors" => summaries.sort_by(|a, b| {
                (b.errs + b.truncated)
                    .cmp(&(a.errs + a.truncated))
                    .then_with(|| b.end_ts.cmp(&a.end_ts))
            }),
            _ => summaries.sort_by_key(|a| std::cmp::Reverse(a.end_ts)),
        }
        summaries.truncate(limit.clamp(1, 100));
        Ok(summaries)
    }

    /// Turn-by-turn inspection for one session (supports both explicit `session_key` and `inferred:...` IDs).
    pub fn query_session_detail(
        &self,
        session_key: &str,
        filter: &QueryFilter,
        turn_limit: usize,
    ) -> Result<Option<SessionDetail>, String> {
        let key = session_key.trim();
        if key.is_empty() {
            return Ok(None);
        }
        let (inferred, turns) = if key.starts_with("inferred:") {
            let rows = self.query_filtered_requests(filter, 100_000)?;
            let groups = self.build_session_groups(rows, 600);
            match groups.into_iter().find(|(id, _, _)| id == key) {
                Some((_, inf, t)) => (inf, t),
                None => return Ok(None),
            }
        } else {
            let mut f = filter.clone();
            f.session = Some(key.to_string());
            if f.range.is_none() && f.since.is_none() && f.until.is_none() {
                f.range = Some("all".to_string());
            }
            let t = self.query_filtered_requests(&f, 5_000)?;
            if t.is_empty() {
                return Ok(None);
            }
            (false, t)
        };

        let summary = self.summarize_session_group(key.to_string(), inferred, &turns);
        let total_turns = turns.len();
        let cap = turn_limit.clamp(1, 250);
        let mut prev_cache_pct: Option<f64> = None;
        let mut turn_rows = Vec::with_capacity(total_turns.min(cap));

        for (idx, r) in turns.iter().take(cap).enumerate() {
            let inp = r.input_tokens.max(0);
            let cached = r.cached_tokens.max(0).min(inp);
            let fresh = (inp - cached).max(0);
            let cache_pct = if inp > 0 {
                Some(((cached as f64 / inp as f64) * 1000.0).round() / 10.0)
            } else {
                None
            };
            let cache_drop_pct = match (prev_cache_pct, cache_pct) {
                (Some(prev), Some(cur)) if prev - cur >= 15.0 => {
                    Some(((cur - prev) * 10.0).round() / 10.0)
                }
                _ => None,
            };
            prev_cache_pct = cache_pct;

            turn_rows.push(SessionTurn {
                turn: idx + 1,
                ts: r.ts,
                model: r.model.clone(),
                engine: r.engine.clone(),
                input_tokens: inp,
                cached_tokens: cached,
                fresh_tokens: fresh,
                cache_pct,
                cache_drop_pct,
                output_tokens: r.output_tokens.max(0),
                reasoning_tokens: r.reasoning_tokens.max(0),
                ttft_ms: r.ttft_ms,
                ttfa_ms: r.ttfa_ms,
                decode_tps: r.decode_x10.filter(|&d| d > 0).map(|d| (d as f64) / 10.0),
                duration_ms: r.duration_ms,
                status: r.status,
                finish: r.finish.clone(),
                issue: classify_request_issue(r).to_string(),
                trace_id: r.trace_id.clone(),
            });
        }

        Ok(Some(SessionDetail {
            summary,
            total_turns,
            turns: turn_rows,
        }))
    }

    /// Side-by-side comparison of `(model, engine)` pairs across observed traffic + context-length curves.
    pub fn query_compare_stacks(
        &self,
        filter: &QueryFilter,
        selected_pairs: &[String],
    ) -> Result<CompareStacksReport, String> {
        const CONTEXT_BANDS: &[(&str, &str, i64, i64)] = &[
            ("0-8k", "0-8K", 0, 8192),
            ("8-32k", "8-32K", 8192, 32768),
            ("32-64k", "32-64K", 32768, 65536),
            ("64-128k", "64-128K", 65536, 131072),
            ("128k+", "128K+", 131072, i64::MAX),
        ];

        let rows = self.query_filtered_requests(filter, 100_000)?;
        let mut by_pair: HashMap<String, Vec<&RequestRecord>> = HashMap::new();
        for r in &rows {
            let id = format!("{}::{}", r.model, r.engine);
            by_pair.entry(id).or_default().push(r);
        }

        let mut candidates: Vec<CandidatePair> = by_pair
            .iter()
            .map(|(id, list)| {
                let first = list[0];
                let total_tokens: i64 = list
                    .iter()
                    .map(|r| r.input_tokens.max(0) + r.output_tokens.max(0))
                    .sum();
                CandidatePair {
                    id: id.clone(),
                    model: first.model.clone(),
                    engine: first.engine.clone(),
                    reqs: list.len(),
                    total_tokens,
                }
            })
            .collect();
        candidates.sort_by(|a, b| {
            b.reqs
                .cmp(&a.reqs)
                .then_with(|| b.total_tokens.cmp(&a.total_tokens))
        });

        let selected_ids: Vec<String> = if !selected_pairs.is_empty() {
            let mut out = Vec::new();
            for raw in selected_pairs.iter().take(6) {
                let t = raw.trim();
                if by_pair.contains_key(t) && !out.iter().any(|x| x == t) {
                    out.push(t.to_string());
                } else if !t.contains("::") {
                    // Allow passing just a model name and match its top engine pair(s)
                    for c in &candidates {
                        if c.model == t && !out.iter().any(|x| x == &c.id) && out.len() < 6 {
                            out.push(c.id.clone());
                        }
                    }
                }
            }
            out
        } else {
            candidates.iter().take(3).map(|c| c.id.clone()).collect()
        };

        let mut items = Vec::with_capacity(selected_ids.len());
        for id in &selected_ids {
            let Some(sub) = by_pair.get(id) else { continue };
            let first = sub[0];
            let mut inp = 0i64;
            let mut cached = 0i64;
            let mut out = 0i64;
            let mut reas = 0i64;
            let mut errs = 0usize;
            let mut trunc = 0usize;
            let mut issues = 0usize;
            let mut cloud_sum = 0.0f64;
            let mut cloud_tok = 0i64;
            let mut decs: Vec<f64> = Vec::new();
            let mut pres: Vec<f64> = Vec::new();
            let mut ttfts: Vec<f64> = Vec::new();
            let mut ttfas: Vec<f64> = Vec::new();
            let mut thinks: Vec<f64> = Vec::new();
            let mut answers: Vec<f64> = Vec::new();

            for r in sub {
                let r_inp = r.input_tokens.max(0);
                let r_ca = r.cached_tokens.max(0).min(r_inp);
                let r_fresh = (r_inp - r_ca).max(0);
                let r_out = r.output_tokens.max(0);
                let r_reas = r.reasoning_tokens.max(0);
                inp += r_inp;
                cached += r_ca;
                out += r_out;
                reas += r_reas;

                let iss = classify_request_issue(r);
                if r.status != 200 {
                    errs += 1;
                }
                if iss == "truncated" {
                    trunc += 1;
                }
                if iss != "ok" {
                    issues += 1;
                }

                if let Some(dx) = r.decode_x10.filter(|&d| d > 0 && r_out > 1) {
                    decs.push(dx as f64 / 10.0);
                }
                if let Some(t) = r.ttft_ms.filter(|&t| t >= 0) {
                    ttfts.push(t as f64);
                    if r_fresh >= 128 && t > 50 {
                        pres.push(r_fresh as f64 / (t as f64 / 1000.0));
                    }
                    let est_ta = if let Some(ta) = r.ttfa_ms.filter(|&v| v >= 0) {
                        Some((ta as f64, true))
                    } else if r_reas == 0 {
                        Some((t as f64, false))
                    } else {
                        r.decode_x10.filter(|&d| d > 0).map(|dx| {
                            (
                                t as f64 + (r_reas as f64 / (dx as f64 / 10.0)) * 1000.0,
                                false,
                            )
                        })
                    };
                    if let Some((ta_ms, measured)) = est_ta {
                        ttfas.push(ta_ms);
                        if let Some(dur) =
                            r.duration_ms.map(|d| d as f64).filter(|&d| d >= t as f64)
                        {
                            let gen = (dur - t as f64).max(0.0);
                            let th = if measured {
                                (ta_ms - t as f64).min(gen).max(0.0)
                            } else if r_out > 0 && r_reas > 0 {
                                gen * ((r_reas as f64 / r_out as f64).min(1.0))
                            } else {
                                0.0
                            };
                            thinks.push(th);
                            answers.push((gen - th).max(0.0));
                        }
                    }
                }
                if let Some(cc) = self.est_cloud_cost(&r.model, r_inp, r_ca, r_out) {
                    cloud_sum += cc;
                    cloud_tok += r_inp + r_out;
                }
            }

            let ctx_curve: Vec<StackContextPoint> = CONTEXT_BANDS
                .iter()
                .map(|&(bid, blabel, lo, hi)| {
                    let mut b_decs = Vec::new();
                    let mut b_ttfts = Vec::new();
                    let mut b_n = 0usize;
                    let mut b_inp = 0i64;
                    let mut b_ca = 0i64;
                    for r in sub {
                        let r_inp = r.input_tokens.max(0);
                        if r_inp >= lo && r_inp < hi {
                            b_n += 1;
                            b_inp += r_inp;
                            b_ca += r.cached_tokens.max(0).min(r_inp);
                            if let Some(dx) = r.decode_x10.filter(|&d| d > 0 && r.output_tokens > 1)
                            {
                                b_decs.push(dx as f64 / 10.0);
                            }
                            if let Some(t) = r.ttft_ms.filter(|&t| t >= 0) {
                                b_ttfts.push(t as f64);
                            }
                        }
                    }
                    StackContextPoint {
                        id: bid.to_string(),
                        label: blabel.to_string(),
                        n: b_n,
                        decode_p50_tps: quantile(&mut b_decs, 0.5)
                            .map(|v| (v * 10.0).round() / 10.0),
                        ttft_p50_ms: quantile(&mut b_ttfts, 0.5).map(|v| v.round()),
                        cache_rate: if b_inp > 0 {
                            Some(b_ca as f64 / b_inp as f64)
                        } else {
                            None
                        },
                    }
                })
                .collect();

            let reqs = sub.len();
            let total_tokens = inp + out;
            items.push(StackComparisonItem {
                id: id.clone(),
                model: first.model.clone(),
                engine: first.engine.clone(),
                reqs,
                total_tokens,
                cache_rate: if inp > 0 {
                    Some(cached as f64 / inp as f64)
                } else {
                    None
                },
                reason_rate: if out > 0 {
                    Some(reas as f64 / out as f64)
                } else {
                    None
                },
                decode_p50_tps: quantile(&mut decs, 0.5).map(|v| (v * 10.0).round() / 10.0),
                decode_p95_tps: quantile(&mut decs, 0.95).map(|v| (v * 10.0).round() / 10.0),
                prefill_p50_tps: quantile(&mut pres, 0.5).map(|v| v.round()),
                ttft_p50_ms: quantile(&mut ttfts, 0.5).map(|v| v.round()),
                ttft_p95_ms: quantile(&mut ttfts, 0.95).map(|v| v.round()),
                ttfa_p50_ms: quantile(&mut ttfas, 0.5).map(|v| v.round()),
                think_p50_ms: quantile(&mut thinks, 0.5).map(|v| v.round()),
                answer_p50_ms: quantile(&mut answers, 0.5).map(|v| v.round()),
                trunc_rate: if reqs > 0 {
                    trunc as f64 / reqs as f64
                } else {
                    0.0
                },
                err_rate: if reqs > 0 {
                    errs as f64 / reqs as f64
                } else {
                    0.0
                },
                issue_rate: if reqs > 0 {
                    issues as f64 / reqs as f64
                } else {
                    0.0
                },
                cloud_per_1m: if cloud_tok > 0 {
                    Some((cloud_sum / cloud_tok as f64) * 1_000_000.0)
                } else {
                    None
                },
                ctx_curve,
            });
        }

        let (currency, currency_symbol) = {
            let p = self.pricing.read().unwrap();
            (
                p.cost_cfg.currency.clone(),
                p.cost_cfg.currency_symbol.clone(),
            )
        };
        Ok(CompareStacksReport {
            currency,
            currency_symbol,
            candidates,
            selected_ids,
            items,
        })
    }
}

#[derive(Debug)]
pub enum CaptureSessionError {
    BadRequest(String),
    NotFound(String),
    Untimed(String),
    Internal(String),
}

#[derive(Debug, Default)]
struct HwWindowAgg {
    peak_vram_bytes: Option<i64>,
    peak_ram_bytes: Option<i64>,
    peak_temp_c: Option<i64>,
    avg_power_w: Option<f64>,
    sample_count: usize,
}

fn row_to_request_record(row: &rusqlite::Row<'_>) -> rusqlite::Result<RequestRecord> {
    Ok(RequestRecord {
        ts: row.get(0)?,
        source: row.get(1)?,
        model: row.get(2)?,
        client: row.get(3)?,
        engine: row.get(4)?,
        via: row.get(5)?,
        status: row.get(6)?,
        input_tokens: row.get(7)?,
        output_tokens: row.get(8)?,
        cached_tokens: row.get(9)?,
        reasoning_tokens: row.get(10)?,
        duration_ms: row.get(11)?,
        ttft_ms: row.get(12)?,
        ttfa_ms: row.get(13)?,
        decode_x10: row.get(14)?,
        finish: row.get(15)?,
        trace_id: row.get(16)?,
        session_key: row.get(17)?,
        raw_ts: String::new(),
    })
}

fn query_hw_window_stats(
    conn: &Connection,
    start_ts: i64,
    end_ts: i64,
) -> Result<HwWindowAgg, String> {
    let mut stmt = conn
        .prepare(
            "SELECT
                SUM(vram_used_bytes),
                MAX(ram_used_bytes),
                MAX(gpu_temp),
                SUM(gpu_power_mw)
             FROM hw_samples
             WHERE ts >= ?1 AND ts <= ?2
             GROUP BY ts",
        )
        .map_err(|e| format!("hw window prepare: {e}"))?;
    let iter = stmt
        .query_map(params![start_ts, end_ts], |r| {
            Ok((
                r.get::<_, Option<i64>>(0)?,
                r.get::<_, Option<i64>>(1)?,
                r.get::<_, Option<i64>>(2)?,
                r.get::<_, Option<i64>>(3)?,
            ))
        })
        .map_err(|e| format!("hw window query: {e}"))?;

    let mut peak_vram: Option<i64> = None;
    let mut peak_ram: Option<i64> = None;
    let mut peak_temp: Option<i64> = None;
    let mut power_sum = 0.0f64;
    let mut power_n = 0usize;
    let mut count = 0usize;

    for item in iter {
        let (vram, ram, temp, pwr_mw) = item.map_err(|e| format!("hw window row: {e}"))?;
        count += 1;
        if let Some(v) = vram {
            peak_vram = Some(peak_vram.map_or(v, |c| c.max(v)));
        }
        if let Some(rm) = ram {
            peak_ram = Some(peak_ram.map_or(rm, |c| c.max(rm)));
        }
        if let Some(t) = temp {
            peak_temp = Some(peak_temp.map_or(t, |c| c.max(t)));
        }
        if let Some(mw) = pwr_mw.filter(|&m| m > 0) {
            power_sum += mw as f64 / 1000.0;
            power_n += 1;
        }
    }

    Ok(HwWindowAgg {
        peak_vram_bytes: peak_vram,
        peak_ram_bytes: peak_ram,
        peak_temp_c: peak_temp,
        avg_power_w: if power_n > 0 {
            Some(((power_sum / power_n as f64) * 10.0).round() / 10.0)
        } else {
            None
        },
        sample_count: count,
    })
}

fn sample_stddev(vals: &[f64]) -> Option<f64> {
    if vals.len() < 2 {
        return None;
    }
    let mean = vals.iter().sum::<f64>() / vals.len() as f64;
    let var = vals.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / (vals.len() - 1) as f64;
    Some(var.sqrt())
}

const BENCH_RUN_SELECT: &str = "
    r.id, r.schema_version, r.ts, r.status, r.source, r.timing_source,
    r.suite_id, r.suite_version, r.import_hash,
    r.model, r.quant, r.kv_quant, r.flash_attn, r.context_len,
    r.engine, r.engine_version, r.speculative_mode, r.harness, r.session_key,
    r.hardware_fingerprint, r.hardware_label, r.gpus_json, r.cpu_model, r.ram_total_bytes, r.os_arch,
    r.pp_tps, r.pp_stddev, r.tg_tps, r.tg_stddev, r.ttft_ms, r.ttfa_ms,
    r.cache_hit_pct, r.warm_ttft_ms, r.peak_vram_bytes, r.peak_ram_bytes, r.peak_temp_c,
    r.avg_power_w, r.tok_per_watt, r.duration_ms, r.notes, r.tags_json, r.extras_json
";

const BENCH_POINT_SELECT_P: &str = "
    p.seq, p.label, p.target_depth, p.prompt_depth, p.gen_tokens, p.cold_vs_warm, p.reps,
    p.pp_tps, p.pp_stddev, p.tg_tps, p.tg_stddev, p.ttft_ms, p.ttfa_ms, p.cache_hit_pct,
    p.peak_vram_bytes, p.avg_power_w, p.tok_per_watt, p.duration_ms, p.finish, p.extras_json
";

const BENCH_POINT_SELECT_P_ALIASED: &str = "
    p.seq AS p_seq, p.label AS p_label, p.target_depth AS p_target_depth,
    p.prompt_depth AS p_prompt_depth, p.gen_tokens AS p_gen_tokens,
    p.cold_vs_warm AS p_cold_vs_warm, p.reps AS p_reps,
    p.pp_tps AS p_pp_tps, p.pp_stddev AS p_pp_stddev,
    p.tg_tps AS p_tg_tps, p.tg_stddev AS p_tg_stddev,
    p.ttft_ms AS p_ttft_ms, p.ttfa_ms AS p_ttfa_ms,
    p.cache_hit_pct AS p_cache_hit_pct, p.peak_vram_bytes AS p_peak_vram_bytes,
    p.avg_power_w AS p_avg_power_w, p.tok_per_watt AS p_tok_per_watt,
    p.duration_ms AS p_duration_ms, p.finish AS p_finish, p.extras_json AS p_extras_json
";

fn row_to_bench_run(row: &rusqlite::Row<'_>, base: usize) -> rusqlite::Result<BenchRun> {
    let flash_raw: Option<i64> = row.get(base + 12)?;
    let gpus_str: String = row.get(base + 21)?;
    let tags_str: String = row.get(base + 40)?;
    let extras_str: String = row.get(base + 41)?;
    let gpus: Vec<BenchGpuInfo> = serde_json::from_str(&gpus_str).unwrap_or_default();
    let tags: Vec<String> = serde_json::from_str(&tags_str).unwrap_or_default();
    let extras: serde_json::Value =
        serde_json::from_str(&extras_str).unwrap_or_else(|_| serde_json::json!({}));

    Ok(BenchRun {
        id: row.get(base)?,
        schema_version: row.get(base + 1)?,
        ts: row.get(base + 2)?,
        status: row.get(base + 3)?,
        source: row.get(base + 4)?,
        timing_source: row.get(base + 5)?,
        suite_id: row.get(base + 6)?,
        suite_version: row.get(base + 7)?,
        import_hash: row.get(base + 8)?,
        model: row.get(base + 9)?,
        quant: row.get(base + 10)?,
        kv_quant: row.get(base + 11)?,
        flash_attn: flash_raw.map(|v| v != 0),
        context_len: row.get(base + 13)?,
        engine: row.get(base + 14)?,
        engine_version: row.get(base + 15)?,
        speculative_mode: row.get(base + 16)?,
        harness: row.get(base + 17)?,
        session_key: row.get(base + 18)?,
        hardware_fingerprint: row.get(base + 19)?,
        hardware_label: row.get(base + 20)?,
        gpus,
        cpu_model: row.get(base + 22)?,
        ram_total_bytes: row.get(base + 23)?,
        os_arch: row.get(base + 24)?,
        pp_tps: row.get(base + 25)?,
        pp_stddev: row.get(base + 26)?,
        tg_tps: row.get(base + 27)?,
        tg_stddev: row.get(base + 28)?,
        ttft_ms: row.get(base + 29)?,
        ttfa_ms: row.get(base + 30)?,
        cache_hit_pct: row.get(base + 31)?,
        warm_ttft_ms: row.get(base + 32)?,
        peak_vram_bytes: row.get(base + 33)?,
        peak_ram_bytes: row.get(base + 34)?,
        peak_temp_c: row.get(base + 35)?,
        avg_power_w: row.get(base + 36)?,
        tok_per_watt: row.get(base + 37)?,
        duration_ms: row.get(base + 38)?,
        notes: row.get(base + 39)?,
        tags,
        extras,
    })
}

fn row_to_bench_point(row: &rusqlite::Row<'_>, base: usize) -> rusqlite::Result<BenchPoint> {
    let extras_str: String = row.get(base + 19)?;
    let extras: serde_json::Value =
        serde_json::from_str(&extras_str).unwrap_or_else(|_| serde_json::json!({}));
    Ok(BenchPoint {
        seq: row.get(base)?,
        label: row.get(base + 1)?,
        target_depth: row.get(base + 2)?,
        prompt_depth: row.get(base + 3)?,
        gen_tokens: row.get(base + 4)?,
        cold_vs_warm: row.get(base + 5)?,
        reps: row.get(base + 6)?,
        pp_tps: row.get(base + 7)?,
        pp_stddev: row.get(base + 8)?,
        tg_tps: row.get(base + 9)?,
        tg_stddev: row.get(base + 10)?,
        ttft_ms: row.get(base + 11)?,
        ttfa_ms: row.get(base + 12)?,
        cache_hit_pct: row.get(base + 13)?,
        peak_vram_bytes: row.get(base + 14)?,
        avg_power_w: row.get(base + 15)?,
        tok_per_watt: row.get(base + 16)?,
        duration_ms: row.get(base + 17)?,
        finish: row.get(base + 18)?,
        extras,
    })
}

fn load_bench_points_for_run(conn: &Connection, run_id: &str) -> Result<Vec<BenchPoint>, String> {
    let sql = format!(
        "SELECT {BENCH_POINT_SELECT_P} FROM bench_points p WHERE p.run_id = ?1 ORDER BY p.seq ASC"
    );
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|e| format!("load bench points prepare: {e}"))?;
    let iter = stmt
        .query_map(params![run_id], |row| row_to_bench_point(row, 0))
        .map_err(|e| format!("load bench points query: {e}"))?;
    let mut out = Vec::new();
    for item in iter {
        out.push(item.map_err(|e| format!("load bench point row: {e}"))?);
    }
    Ok(out)
}

fn query_bench_facets(
    conn: &Connection,
    suite_id: &str,
    include_imported: bool,
) -> Result<BenchLeaderboardFacets, String> {
    let imp_clause = if include_imported {
        ""
    } else {
        " AND source != 'imported_json'"
    };

    let fetch_strings = |sql: &str| -> Result<Vec<String>, String> {
        let mut stmt = conn
            .prepare(sql)
            .map_err(|e| format!("bench facet prepare: {e}"))?;
        let rows = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(|e| format!("bench facet query: {e}"))?;
        let mut out = Vec::new();
        for v in rows.flatten() {
            if !v.is_empty() {
                out.push(v);
            }
        }
        Ok(out)
    };

    let suites = fetch_strings(&format!(
        "SELECT DISTINCT suite_id FROM bench_runs WHERE status = 'completed'{imp_clause} ORDER BY suite_id"
    ))?;
    let engines = fetch_strings(&format!(
        "SELECT DISTINCT engine FROM bench_runs WHERE status = 'completed'{imp_clause} ORDER BY engine"
    ))?;
    let harnesses = fetch_strings(&format!(
        "SELECT DISTINCT harness FROM bench_runs WHERE status = 'completed'{imp_clause} ORDER BY harness"
    ))?;

    let depths = {
        let mut bind: Vec<rusqlite::types::Value> = Vec::new();
        let mut sql = format!(
            "SELECT DISTINCT p.target_depth
             FROM bench_points p
             INNER JOIN bench_runs r ON r.id = p.run_id
             WHERE r.status = 'completed' AND p.cold_vs_warm = 'cold'{imp_clause}"
        );
        if suite_id != "all" {
            sql.push_str(" AND r.suite_id = ?");
            bind.push(rusqlite::types::Value::Text(suite_id.to_string()));
        }
        sql.push_str(" ORDER BY p.target_depth ASC");
        let mut stmt = conn
            .prepare(&sql)
            .map_err(|e| format!("bench depth facet prepare: {e}"))?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(bind.iter()), |r| {
                r.get::<_, i64>(0)
            })
            .map_err(|e| format!("bench depth facet query: {e}"))?;
        rows.flatten().collect::<Vec<_>>()
    };

    let hardwares = {
        let sql = format!(
            "SELECT hardware_fingerprint, MAX(hardware_label), COUNT(*)
             FROM bench_runs
             WHERE status = 'completed' AND hardware_fingerprint != ''{imp_clause}
             GROUP BY hardware_fingerprint
             ORDER BY COUNT(*) DESC, MAX(hardware_label) ASC"
        );
        let mut stmt = conn
            .prepare(&sql)
            .map_err(|e| format!("bench hw facet prepare: {e}"))?;
        let rows = stmt
            .query_map([], |r| {
                Ok(HardwareFacet {
                    fingerprint: r.get(0)?,
                    label: r.get(1)?,
                    runs: r.get(2)?,
                })
            })
            .map_err(|e| format!("bench hw facet query: {e}"))?;
        rows.flatten().collect::<Vec<_>>()
    };

    let imported_runs: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM bench_runs WHERE status = 'completed' AND source = 'imported_json'",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);

    Ok(BenchLeaderboardFacets {
        suites,
        engines,
        harnesses,
        depths,
        hardwares,
        imported_runs,
    })
}

fn quantile(vals: &mut [f64], p: f64) -> Option<f64> {
    if vals.is_empty() {
        return None;
    }
    vals.sort_by(|a, b| a.total_cmp(b));
    let pos = (vals.len() - 1) as f64 * p;
    let lo = pos.floor() as usize;
    let hi = pos.ceil() as usize;
    if lo == hi {
        Some(vals[lo])
    } else {
        Some(vals[lo] + (vals[hi] - vals[lo]) * (pos - lo as f64))
    }
}

fn migrate_schema(conn: &Connection) -> Result<(), String> {
    let cur_ver: i64 = conn
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap_or(0);

    // Ensure requests table exists before checking columns
    conn.execute_batch(SCHEMA_SQL)
        .map_err(|e| format!("schema init failed: {e}"))?;

    // Upgrade legacy v0 DBs missing ttfa_ms
    let mut cols: HashSet<String> = HashSet::new();
    {
        let mut stmt = conn
            .prepare("PRAGMA table_info(requests)")
            .map_err(|e| format!("table_info: {e}"))?;
        let rows = stmt
            .query_map([], |r| r.get::<_, String>(1))
            .map_err(|e| format!("table_info query: {e}"))?;
        for c in rows.flatten() {
            cols.insert(c);
        }
    }
    if !cols.contains("ttfa_ms") {
        conn.execute("ALTER TABLE requests ADD COLUMN ttfa_ms INTEGER", [])
            .map_err(|e| format!("alter requests add ttfa_ms: {e}"))?;
    }

    // Backfill rollups_hour once when upgrading from v0/v1 -> v2, and bump user_version -> v3
    if cur_ver < 2 {
        let rollup_rows: i64 = conn
            .query_row("SELECT COUNT(*) FROM rollups_hour", [], |r| r.get(0))
            .unwrap_or(0);
        let req_rows: i64 = conn
            .query_row("SELECT COUNT(*) FROM requests", [], |r| r.get(0))
            .unwrap_or(0);
        if rollup_rows == 0 && req_rows > 0 {
            conn.execute_batch(
                "INSERT INTO rollups_hour (
                    hour_ts, model, client, engine,
                    reqs, ok_reqs, err_reqs,
                    input_tokens, output_tokens, cached_tokens, reasoning_tokens,
                    duration_ms_sum, ttft_ms_sum, ttft_count, ttfa_ms_sum, ttfa_count,
                    decode_x10_sum, decode_count
                 )
                 SELECT
                    (ts / 3600) * 3600 AS hour_ts, model, client, engine,
                    COUNT(*),
                    SUM(CASE WHEN status = 200 THEN 1 ELSE 0 END),
                    SUM(CASE WHEN status != 200 THEN 1 ELSE 0 END),
                    SUM(input_tokens), SUM(output_tokens), SUM(cached_tokens), SUM(reasoning_tokens),
                    COALESCE(SUM(CASE WHEN duration_ms > 0 THEN duration_ms ELSE 0 END), 0),
                    COALESCE(SUM(CASE WHEN ttft_ms >= 0 THEN ttft_ms ELSE 0 END), 0),
                    SUM(CASE WHEN ttft_ms >= 0 THEN 1 ELSE 0 END),
                    COALESCE(SUM(CASE WHEN ttfa_ms >= 0 THEN ttfa_ms ELSE 0 END), 0),
                    SUM(CASE WHEN ttfa_ms >= 0 THEN 1 ELSE 0 END),
                    COALESCE(SUM(CASE WHEN decode_x10 > 0 THEN decode_x10 ELSE 0 END), 0),
                    SUM(CASE WHEN decode_x10 > 0 THEN 1 ELSE 0 END)
                 FROM requests
                 GROUP BY hour_ts, model, client, engine;",
            )
            .map_err(|e| format!("rollups_hour backfill failed: {e}"))?;
        }
    }
    if cur_ver < SCHEMA_VERSION {
        conn.pragma_update(None, "user_version", SCHEMA_VERSION)
            .map_err(|e| format!("set user_version: {e}"))?;
    }
    Ok(())
}

fn load_db_price_overrides(conn: &Connection) -> Result<BTreeMap<String, DbPriceOverride>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT model, alias_key, reference, input_per_1m, cached_per_1m, cached_fallback, output_per_1m, updated_ts
             FROM model_price_overrides",
        )
        .map_err(|e| format!("prepare model_price_overrides: {e}"))?;
    let rows = stmt
        .query_map([], |r| {
            let model: String = r.get(0)?;
            let alias_key: String = r.get(1)?;
            let reference: String = r.get(2)?;
            let input_per_1m: f64 = r.get(3)?;
            let cached: f64 = r.get(4)?;
            let cached_fallback: i64 = r.get(5)?;
            let out: f64 = r.get(6)?;
            let updated_ts: i64 = r.get(7)?;
            Ok((
                model,
                DbPriceOverride {
                    alias_key,
                    price: ModelPrice {
                        reference,
                        input_per_1m,
                        cached,
                        cached_fallback: cached_fallback != 0,
                        out,
                    },
                    updated_ts,
                },
            ))
        })
        .map_err(|e| format!("query model_price_overrides: {e}"))?;
    let mut out = BTreeMap::new();
    for item in rows {
        let (k, v) = item.map_err(|e| format!("row model_price_overrides: {e}"))?;
        out.insert(k, v);
    }
    Ok(out)
}

fn query_initial_stats(conn: &Connection) -> Result<(u64, Option<i64>, Option<i64>), String> {
    conn.query_row("SELECT COUNT(*), MIN(ts), MAX(ts) FROM requests", [], |r| {
        Ok((
            r.get::<_, i64>(0)?.max(0) as u64,
            r.get::<_, Option<i64>>(1)?,
            r.get::<_, Option<i64>>(2)?,
        ))
    })
    .map_err(|e| format!("initial stats: {e}"))
}

fn hydrate_dicts(conn: &Connection) -> Result<DictTables, String> {
    let mut dicts = DictTables::default();
    let queries = [
        ("SELECT DISTINCT model FROM requests ORDER BY model", 0u8),
        ("SELECT DISTINCT client FROM requests ORDER BY client", 1),
        ("SELECT DISTINCT engine FROM requests ORDER BY engine", 2),
        ("SELECT DISTINCT via FROM requests ORDER BY via", 3),
        ("SELECT DISTINCT finish FROM requests ORDER BY finish", 4),
    ];
    for (sql, slot) in queries {
        let mut stmt = conn
            .prepare(sql)
            .map_err(|e| format!("hydrate dicts: {e}"))?;
        let rows = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(|e| format!("hydrate dicts query: {e}"))?;
        for val in rows.flatten() {
            match slot {
                0 => {
                    DictTables::intern(&mut dicts.models, &mut dicts.idx_models, &val);
                }
                1 => {
                    DictTables::intern(&mut dicts.clients, &mut dicts.idx_clients, &val);
                }
                2 => {
                    DictTables::intern(&mut dicts.engines, &mut dicts.idx_engines, &val);
                }
                3 => {
                    DictTables::intern(&mut dicts.vias, &mut dicts.idx_vias, &val);
                }
                _ => {
                    DictTables::intern(&mut dicts.finishes, &mut dicts.idx_finishes, &val);
                }
            }
        }
    }
    Ok(dicts)
}

fn insert_one_in_tx(tx: &rusqlite::Transaction<'_>, rec: &RequestRecord) -> Result<bool, String> {
    let dk = dedup_key(rec);
    let via = if rec.via.is_empty() {
        &rec.source
    } else {
        &rec.via
    };
    let changed = tx
        .execute(
            INSERT_REQ_SQL,
            params![
                dk,
                rec.ts,
                rec.source,
                rec.model,
                rec.client,
                rec.engine,
                via,
                rec.status,
                rec.input_tokens,
                rec.output_tokens,
                rec.cached_tokens,
                rec.reasoning_tokens,
                rec.duration_ms,
                rec.ttft_ms,
                rec.ttfa_ms,
                rec.decode_x10,
                rec.finish,
                rec.trace_id,
                rec.session_key,
            ],
        )
        .map_err(|e| format!("insert request failed: {e}"))?;

    if changed != 1 {
        return Ok(false);
    }

    let hour_ts = (rec.ts / 3600) * 3600;
    let ok = if rec.status == 200 { 1i64 } else { 0 };
    let err = 1 - ok;
    let dur = rec.duration_ms.filter(|&d| d > 0).unwrap_or(0);
    let (ttft_sum, ttft_cnt) = match rec.ttft_ms.filter(|&t| t >= 0) {
        Some(t) => (t, 1i64),
        None => (0, 0),
    };
    let (ttfa_sum, ttfa_cnt) = match rec.ttfa_ms.filter(|&t| t >= 0) {
        Some(t) => (t, 1i64),
        None => (0, 0),
    };
    let (dec_sum, dec_cnt) = match rec.decode_x10.filter(|&d| d > 0) {
        Some(d) => (d, 1i64),
        None => (0, 0),
    };

    tx.execute(
        UPSERT_ROLLUP_SQL,
        params![
            hour_ts,
            rec.model,
            rec.client,
            rec.engine,
            ok,
            err,
            rec.input_tokens,
            rec.output_tokens,
            rec.cached_tokens,
            rec.reasoning_tokens,
            dur,
            ttft_sum,
            ttft_cnt,
            ttfa_sum,
            ttfa_cnt,
            dec_sum,
            dec_cnt,
        ],
    )
    .map_err(|e| format!("upsert rollup failed: {e}"))?;

    Ok(true)
}

fn log_paths_with_rotation(path: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
        let rotated = path.with_file_name(format!("{name}.1"));
        if rotated.is_file() {
            out.push(rotated);
        }
    }
    if path.is_file() {
        out.push(path.to_path_buf());
    }
    out
}

/// Strictly read-only bounded 64 KiB streaming JSONL tailer (no full-file RAM spikes).
fn sync_file_streaming(
    conn: &mut Connection,
    src: &SourceConfig,
    path: &Path,
) -> Result<(bool, Vec<RequestRecord>, u64), String> {
    let path_key = path.display().to_string();
    let cur: Option<(i64, i64, Vec<u8>)> = conn
        .query_row(
            "SELECT inode, byte_off, leftover FROM cursors WHERE path = ?1",
            params![path_key],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .ok();

    if !path.is_file() {
        if cur.is_some() {
            conn.execute("DELETE FROM cursors WHERE path = ?1", params![path_key])
                .ok();
        }
        return Ok((false, Vec::new(), 0));
    }

    let Ok(meta) = fs::metadata(path) else {
        return Ok((false, Vec::new(), 0));
    };
    let ino = file_inode(&meta);
    let size = meta.len() as i64;

    let (mut offset, mut pending) = match cur {
        Some((saved_ino, saved_off, saved_left)) if saved_ino == ino && size >= saved_off => {
            if size == saved_off {
                return Ok((false, Vec::new(), 0));
            }
            (saved_off as u64, saved_left)
        }
        _ => (0u64, Vec::new()),
    };

    let Ok(mut fh) = File::open(path) else {
        return Ok((false, Vec::new(), 0));
    };
    if fh.seek(SeekFrom::Start(offset)).is_err() {
        return Ok((false, Vec::new(), 0));
    }

    let mut inserted = Vec::new();
    let mut skipped = 0u64;
    let mut buf = [0u8; 65536];

    let tx = conn.transaction().map_err(|e| format!("sync tx: {e}"))?;
    loop {
        let n = fh.read(&mut buf).map_err(|e| format!("read log: {e}"))?;
        if n == 0 {
            break;
        }
        offset += n as u64;
        pending.extend_from_slice(&buf[..n]);

        let mut start = 0usize;
        while let Some(pos) = memchr::memchr(b'\n', &pending[start..]) {
            let line_end = start + pos;
            let line_str = String::from_utf8_lossy(&pending[start..line_end]);
            match parse_jsonl_line(&line_str, &src.name, &src.format, &src.field_map) {
                LineParse::Record(rec) => {
                    if insert_one_in_tx(&tx, &rec)? {
                        inserted.push(*rec);
                    }
                }
                LineParse::Malformed => skipped += 1,
                LineParse::Ignore => {}
            }
            start = line_end + 1;
        }
        if start > 0 {
            pending.drain(..start);
        }
    }

    let now_ts = Utc::now().timestamp();
    tx.execute(
        "INSERT INTO cursors(path, inode, byte_off, leftover, updated_ts)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(path) DO UPDATE SET
             inode = excluded.inode,
             byte_off = excluded.byte_off,
             leftover = excluded.leftover,
             updated_ts = excluded.updated_ts",
        params![path_key, ino, offset as i64, pending, now_ts],
    )
    .map_err(|e| format!("update cursor: {e}"))?;
    tx.commit().map_err(|e| format!("commit sync: {e}"))?;

    Ok((true, inserted, skipped))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn v1_db_auto_migrates_and_backfills_rollups() {
        let dir = tempdir().unwrap();
        let db = dir.path().join("v1.db");
        {
            let c = Connection::open(&db).unwrap();
            c.execute_batch(
                "CREATE TABLE requests (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    dedup_key TEXT NOT NULL UNIQUE,
                    ts INTEGER NOT NULL,
                    source TEXT NOT NULL,
                    model TEXT NOT NULL,
                    client TEXT NOT NULL,
                    engine TEXT NOT NULL,
                    via TEXT NOT NULL,
                    status INTEGER NOT NULL,
                    input_tokens INTEGER NOT NULL,
                    output_tokens INTEGER NOT NULL,
                    cached_tokens INTEGER NOT NULL,
                    reasoning_tokens INTEGER NOT NULL,
                    duration_ms INTEGER,
                    ttft_ms INTEGER,
                    decode_x10 INTEGER,
                    finish TEXT NOT NULL,
                    trace_id TEXT NOT NULL,
                    session_key TEXT NOT NULL
                );
                INSERT INTO requests (dedup_key, ts, source, model, client, engine, via, status, input_tokens, output_tokens, cached_tokens, reasoning_tokens, duration_ms, ttft_ms, decode_x10, finish, trace_id, session_key)
                VALUES ('abc123', 1797950000, 'strata', 'qwen3-coder-32b', 'vibe', 'basalt', 'strata', 200, 2000, 150, 1500, 60, 2000, 200, 900, 'stop', 't1', 's1');
                PRAGMA user_version = 1;",
            )
            .unwrap();
        }

        let cfg = GhntConfig {
            db_path: Some(db.clone()),
            ..Default::default()
        };
        let store = UsageStore::open(&cfg, false).unwrap();
        assert_eq!(store.total_records(), 1);

        let ts = store
            .query_timeseries(
                &QueryFilter {
                    range: Some("all".into()),
                    ..Default::default()
                },
                "hour",
            )
            .unwrap();
        assert_eq!(ts.len(), 1);
        assert_eq!(ts[0].reqs, 1);
        assert_eq!(ts[0].input_tokens, 2000);

        let summary = store
            .query_summary(&QueryFilter {
                range: Some("all".into()),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(summary.current.reqs, 1);
        assert!(summary.current.cloud_cost.is_some()); // bundled pricing matched qwen3-coder-32b!

        let paged = store
            .query_requests_paginated(
                &QueryFilter {
                    range: Some("all".into()),
                    ..Default::default()
                },
                1,
                10,
                "ts",
                "desc",
                Some("s1"),
            )
            .unwrap();
        assert_eq!(paged.total, 1);
        assert_eq!(paged.items[0].session_key, "s1");
    }

    #[test]
    fn streaming_jsonl_rotation_partial_lines_and_dedup() {
        let dir = tempdir().unwrap();
        let active = dir.path().join("requests.jsonl");
        let rotated = dir.path().join("requests.jsonl.1");
        let db = dir.path().join("ghnt.db");

        fs::write(
            &rotated,
            "{\"ts\":\"2026-12-20T10:00:00Z\",\"path\":\"/v1/chat/completions\",\"model\":\"mistral-5-nano\",\"client\":\"vibe\",\"status\":200,\"input_tokens\":1000,\"cached_tokens\":800,\"output_tokens\":90,\"ttft_s\":0.2,\"ttfa_s\":0.9,\"trace_id\":\"r1\"}\nnot-json\n",
        )
        .unwrap();
        fs::write(
            &active,
            "{\"ts\":\"2026-12-20T10:05:00Z\",\"path\":\"/v1/chat/completions\",\"model\":\"qwen3-coder-32b\",\"client\":\"opencode\",\"status\":200,\"input_tokens\":500,\"output_tokens\":40,\"trace_id\":\"r2\"}\n{\"ts\":\"2026-12-20T10:06:00Z\",\"path\":\"/v1/chat/completions\",\"model\":\"qwen3-coder-32b\"",
        )
        .unwrap();

        let cfg = GhntConfig {
            db_path: Some(db.clone()),
            sources: vec![SourceConfig {
                name: "strata".into(),
                path: active.clone(),
                kind: "jsonl".into(),
                format: "strata".into(),
                field_map: Default::default(),
            }],
            ..Default::default()
        };
        let store = UsageStore::open(&cfg, false).unwrap();
        assert_eq!(store.total_records(), 2);
        assert_eq!(store.skipped_lines(), 1);

        // Complete the trailing partial line
        use std::io::Write;
        let mut fh = fs::OpenOptions::new().append(true).open(&active).unwrap();
        writeln!(
            fh,
            ",\"status\":200,\"input_tokens\":120,\"output_tokens\":20,\"trace_id\":\"r3\"}}"
        )
        .unwrap();
        let delta = store.poll_changes().unwrap().unwrap();
        assert_eq!(delta.appended.len(), 1);
        assert_eq!(store.total_records(), 3);

        // Reopen persistent DB -> zero duplicates
        let store2 = UsageStore::open(&cfg, false).unwrap();
        assert_eq!(store2.total_records(), 3);
    }

    #[test]
    fn compact_prunes_old_raw_rows_while_preserving_rollups() {
        let dir = tempdir().unwrap();
        let db = dir.path().join("compact.db");
        let cfg = GhntConfig {
            db_path: Some(db),
            ..Default::default()
        };
        let store = UsageStore::open(&cfg, false).unwrap();
        let now = Utc::now().timestamp();
        let old_ts = now - 60 * 86_400; // 60 days ago
        let rec_old = RequestRecord {
            ts: old_ts,
            source: "proxy".into(),
            model: "qwen3-coder-32b".into(),
            client: "vibe".into(),
            engine: "ollama".into(),
            via: "proxy".into(),
            status: 200,
            input_tokens: 1000,
            output_tokens: 100,
            cached_tokens: 500,
            reasoning_tokens: 20,
            duration_ms: Some(1200),
            ttft_ms: Some(150),
            ttfa_ms: Some(400),
            decode_x10: Some(850),
            finish: "stop".into(),
            trace_id: "old-1".into(),
            session_key: "s-old".into(),
            raw_ts: "old-1".into(),
        };
        let mut rec_new = rec_old.clone();
        rec_new.ts = now - 60;
        rec_new.trace_id = "new-1".into();
        rec_new.raw_ts = "new-1".into();

        store.insert_many(&[rec_old, rec_new]).unwrap();
        assert_eq!(store.total_records(), 2);

        let rep = store.compact(30).unwrap();
        assert_eq!(rep.pruned_requests, 1);
        assert_eq!(rep.rollups_preserved, 2); // both old & new hourly rollups survive!
        assert_eq!(store.total_records(), 1);

        let stats = store.db_stats().unwrap();
        assert_eq!(stats.requests, 1);
        assert_eq!(stats.rollups_hour, 2);
    }

    #[test]
    fn bundled_sqlite_is_patched_and_export_redacts_host_paths() {
        // Bundled SQLite must be >= 3.54.0 (patches CVE-2025-6965, CVE-2025-29087, CVE-2025-7709, RUSTSEC-2026-0459)
        assert!(
            rusqlite::version_number() >= 3_054_000,
            "bundled SQLite {} is older than 3.54.0",
            rusqlite::version()
        );

        let dir = tempdir().unwrap();
        let db = dir.path().join("secret-user-path.db");
        let log_file = dir.path().join("requests.jsonl");
        std::fs::write(&log_file, "").unwrap();
        let cfg = GhntConfig {
            db_path: Some(db.clone()),
            sources: vec![SourceConfig {
                name: "strata".to_string(),
                kind: "jsonl".to_string(),
                format: "strata".to_string(),
                path: log_file.clone(),
                field_map: BTreeMap::new(),
            }],
            ..Default::default()
        };
        let store = UsageStore::open(&cfg, false).unwrap();
        let _ = store.poll_changes().unwrap();

        let mut dirty_bench = crate::bench::BenchRunDetail {
            run: crate::bench::BenchRun {
                id: "export-priv-run".into(),
                schema_version: crate::bench::BENCH_SCHEMA_VERSION.into(),
                ts: 1_798_286_400,
                status: "completed".into(),
                source: "synthetic_runner".into(),
                timing_source: "client_sse".into(),
                suite_id: "standard".into(),
                suite_version: 1,
                import_hash: None,
                model: "test-model".into(),
                quant: "Q4".into(),
                kv_quant: "fp8".into(),
                flash_attn: Some(true),
                context_len: Some(8192),
                engine: "llamacpp".into(),
                engine_version: String::new(),
                speculative_mode: String::new(),
                harness: "none".into(),
                session_key: "secret-session-123".into(),
                hardware_fingerprint: "0011223344556677".into(),
                hardware_label: "Test GPU".into(),
                gpus: vec![],
                cpu_model: String::new(),
                ram_total_bytes: 0,
                os_arch: "linux-x86_64".into(),
                pp_tps: Some(1000.0),
                pp_stddev: None,
                tg_tps: Some(80.0),
                tg_stddev: None,
                ttft_ms: Some(200),
                ttfa_ms: Some(250),
                cache_hit_pct: Some(0.0),
                warm_ttft_ms: None,
                peak_vram_bytes: None,
                peak_ram_bytes: None,
                peak_temp_c: None,
                avg_power_w: None,
                tok_per_watt: None,
                duration_ms: Some(1000),
                notes: "run on http://192.168.1.50:8081 from /home/alice/work".into(),
                tags: vec!["clean".into(), "10.0.0.5".into()],
                extras: serde_json::json!({
                    "reasoning_mode": "default",
                    "target_url": "http://192.168.1.50:8081",
                    "error": "connect failed to (http://192.168.1.50:8081/v1)"
                }),
            },
            points: vec![crate::bench::BenchPoint {
                seq: 0,
                label: "pp512".into(),
                target_depth: 512,
                prompt_depth: 512,
                gen_tokens: 128,
                cold_vs_warm: "cold".into(),
                reps: 1,
                pp_tps: Some(1000.0),
                pp_stddev: None,
                tg_tps: Some(80.0),
                tg_stddev: None,
                ttft_ms: Some(200),
                ttfa_ms: Some(250),
                cache_hit_pct: Some(0.0),
                peak_vram_bytes: None,
                avg_power_w: None,
                tok_per_watt: None,
                duration_ms: Some(1000),
                finish: "stop".into(),
                extras: serde_json::json!({
                    "ttfa_truncated": false,
                    "host_path": "/home/alice/secret"
                }),
            }],
        };
        dirty_bench.run.import_hash = Some("hash123".into());
        store.insert_bench_run(&dirty_bench).unwrap();

        let export_snap = store
            .snapshot(SnapshotOpts {
                live: false,
                ..Default::default()
            })
            .unwrap();
        assert!(
            export_snap.db_path.is_empty(),
            "export snapshot must redact db_path"
        );
        assert!(
            export_snap.sources.is_empty(),
            "export snapshot must redact sources"
        );
        assert!(
            export_snap.generated_at.ends_with('Z'),
            "export generated_at must be UTC, got {}",
            export_snap.generated_at
        );
        let export_bench_json = serde_json::to_string(&export_snap.bench_runs).unwrap();
        assert!(!export_bench_json.contains("secret-session-123"));
        assert!(!export_bench_json.contains("192.168.1.50"));
        assert!(!export_bench_json.contains("10.0.0.5"));
        assert!(!export_bench_json.contains("/home/alice"));

        let live_snap = store
            .snapshot(SnapshotOpts {
                live: true,
                ..Default::default()
            })
            .unwrap();
        assert_eq!(live_snap.db_path, "secret-user-path.db");
        assert!(!live_snap.db_path.contains('/'));
        assert_eq!(live_snap.sources, vec!["strata:requests.jsonl".to_string()]);
        assert!(live_snap.sources.iter().all(|s| !s.contains('/')));
    }

    #[test]
    fn migrates_v2_database_losslessly_to_v3_and_preserves_benchmarks_on_compact() {
        let dir = tempdir().unwrap();
        let db = dir.path().join("legacy-v2.db");

        // Build a raw SQLite v2 DB with an existing request row and no bench tables.
        {
            let conn = Connection::open(&db).unwrap();
            conn.execute_batch(
                "CREATE TABLE cursors (path TEXT PRIMARY KEY, inode INTEGER NOT NULL, byte_off INTEGER NOT NULL, leftover BLOB NOT NULL, updated_ts INTEGER NOT NULL);
                 CREATE TABLE requests (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    dedup_key TEXT NOT NULL UNIQUE, ts INTEGER NOT NULL, source TEXT NOT NULL,
                    model TEXT NOT NULL, client TEXT NOT NULL, engine TEXT NOT NULL, via TEXT NOT NULL,
                    status INTEGER NOT NULL, input_tokens INTEGER NOT NULL, output_tokens INTEGER NOT NULL,
                    cached_tokens INTEGER NOT NULL, reasoning_tokens INTEGER NOT NULL,
                    duration_ms INTEGER, ttft_ms INTEGER, ttfa_ms INTEGER, decode_x10 INTEGER,
                    finish TEXT NOT NULL, trace_id TEXT NOT NULL, session_key TEXT NOT NULL
                 );
                 CREATE TABLE rollups_hour (
                    hour_ts INTEGER NOT NULL, model TEXT NOT NULL, client TEXT NOT NULL, engine TEXT NOT NULL,
                    reqs INTEGER NOT NULL DEFAULT 0, ok_reqs INTEGER NOT NULL DEFAULT 0, err_reqs INTEGER NOT NULL DEFAULT 0,
                    input_tokens INTEGER NOT NULL DEFAULT 0, output_tokens INTEGER NOT NULL DEFAULT 0,
                    cached_tokens INTEGER NOT NULL DEFAULT 0, reasoning_tokens INTEGER NOT NULL DEFAULT 0,
                    duration_ms_sum INTEGER NOT NULL DEFAULT 0, ttft_ms_sum INTEGER NOT NULL DEFAULT 0,
                    ttft_count INTEGER NOT NULL DEFAULT 0, ttfa_ms_sum INTEGER NOT NULL DEFAULT 0,
                    ttfa_count INTEGER NOT NULL DEFAULT 0, decode_x10_sum INTEGER NOT NULL DEFAULT 0,
                    decode_count INTEGER NOT NULL DEFAULT 0,
                    PRIMARY KEY (hour_ts, model, client, engine)
                 );
                 CREATE TABLE hw_samples (
                    ts INTEGER NOT NULL, gpu_index INTEGER NOT NULL, gpu_util INTEGER, gpu_temp INTEGER,
                    gpu_power_mw INTEGER, vram_used_bytes INTEGER, cpu_pct_x10 INTEGER, ram_used_bytes INTEGER,
                    PRIMARY KEY (ts, gpu_index)
                 );
                 INSERT INTO requests (dedup_key, ts, source, model, client, engine, via, status, input_tokens, output_tokens, cached_tokens, reasoning_tokens, duration_ms, ttft_ms, ttfa_ms, decode_x10, finish, trace_id, session_key)
                 VALUES ('k1', 1700000000, 'proxy', 'qwen3-32b', 'vibe', 'ollama', 'proxy', 200, 1200, 200, 600, 40, 2200, 250, 700, 910, 'stop', 't1', 's1');
                 PRAGMA user_version = 2;",
            )
            .unwrap();
        }

        let cfg = GhntConfig {
            db_path: Some(db.clone()),
            ..Default::default()
        };
        let store = UsageStore::open(&cfg, false).unwrap();
        assert_eq!(store.total_records(), 1);

        // Verify PRAGMA user_version == SCHEMA_VERSION
        let ver: i64 = Connection::open(&db)
            .unwrap()
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(ver, SCHEMA_VERSION);

        let make_run = |id: &str, ts: i64, tg: f64| BenchRunDetail {
            run: BenchRun {
                id: id.to_string(),
                schema_version: crate::bench::BENCH_SCHEMA_VERSION.to_string(),
                ts,
                status: "completed".to_string(),
                source: "synthetic_runner".to_string(),
                timing_source: "client_sse".to_string(),
                suite_id: "standard".to_string(),
                suite_version: 1,
                import_hash: None,
                model: "qwen3-coder-32b".to_string(),
                quant: "Q4_K_M".to_string(),
                kv_quant: "fp8".to_string(),
                flash_attn: Some(true),
                context_len: Some(131_072),
                engine: "basalt".to_string(),
                engine_version: "0.10.0".to_string(),
                speculative_mode: String::new(),
                harness: "none".to_string(),
                session_key: String::new(),
                hardware_fingerprint: "hw-rtx5080".to_string(),
                hardware_label: "RTX 5080 16GB".to_string(),
                gpus: vec![BenchGpuInfo {
                    name: "RTX 5080".to_string(),
                    vram_bytes: Some(16 * 1024 * 1024 * 1024),
                }],
                cpu_model: "Ryzen 9".to_string(),
                ram_total_bytes: 64 * 1024 * 1024 * 1024,
                os_arch: "linux-x86_64".to_string(),
                pp_tps: Some(2400.0),
                pp_stddev: Some(35.0),
                tg_tps: Some(tg),
                tg_stddev: Some(1.1),
                ttft_ms: Some(320),
                ttfa_ms: Some(410),
                cache_hit_pct: Some(92.0),
                warm_ttft_ms: Some(110),
                peak_vram_bytes: Some(14 * 1024 * 1024 * 1024),
                peak_ram_bytes: Some(24 * 1024 * 1024 * 1024),
                peak_temp_c: Some(61),
                avg_power_w: Some(210.0),
                tok_per_watt: Some(tg / 210.0),
                duration_ms: Some(42_000),
                notes: "test run".to_string(),
                tags: vec!["baseline".to_string()],
                extras: serde_json::json!({"reasoning_mode": "default"}),
            },
            points: vec![
                BenchPoint {
                    seq: 0,
                    label: "pp512".to_string(),
                    target_depth: 512,
                    prompt_depth: 516,
                    gen_tokens: 256,
                    cold_vs_warm: "cold".to_string(),
                    reps: 3,
                    pp_tps: Some(2600.0),
                    pp_stddev: Some(20.0),
                    tg_tps: Some(tg + 4.0),
                    tg_stddev: Some(0.9),
                    ttft_ms: Some(210),
                    ttfa_ms: Some(290),
                    cache_hit_pct: Some(0.0),
                    peak_vram_bytes: Some(14 * 1024 * 1024 * 1024),
                    avg_power_w: Some(205.0),
                    tok_per_watt: Some((tg + 4.0) / 205.0),
                    duration_ms: Some(10_000),
                    finish: "stop".to_string(),
                    extras: serde_json::json!({}),
                },
                BenchPoint {
                    seq: 1,
                    label: "pp2048".to_string(),
                    target_depth: 2048,
                    prompt_depth: 2055,
                    gen_tokens: 256,
                    cold_vs_warm: "cold".to_string(),
                    reps: 3,
                    pp_tps: Some(2200.0),
                    pp_stddev: Some(30.0),
                    tg_tps: Some(tg - 4.0),
                    tg_stddev: Some(1.2),
                    ttft_ms: Some(430),
                    ttfa_ms: Some(530),
                    cache_hit_pct: Some(0.0),
                    peak_vram_bytes: Some(14 * 1024 * 1024 * 1024),
                    avg_power_w: Some(215.0),
                    tok_per_watt: Some((tg - 4.0) / 215.0),
                    duration_ms: Some(12_000),
                    finish: "stop".to_string(),
                    extras: serde_json::json!({}),
                },
            ],
        };

        let old_ts = Utc::now().timestamp() - 90 * 86_400;
        store
            .insert_bench_run(&make_run("run-slow", old_ts, 78.0))
            .unwrap();
        store
            .insert_bench_run(&make_run("run-fast", old_ts + 60, 92.5))
            .unwrap();

        // Compact must never delete bench_runs / bench_points
        store.compact(30).unwrap();
        let stats = store.db_stats().unwrap();
        assert_eq!(stats.bench_runs, 2);
        assert_eq!(stats.bench_points, 4);

        // Leaderboard groups same stack+hw and picks fastest run (run-fast)
        let lb = store
            .query_bench_leaderboard(
                &BenchLeaderboardQuery {
                    suite_id: Some("standard".to_string()),
                    metric: Some("tg_tps".to_string()),
                    ..Default::default()
                },
                Some(("hw-rtx5080".to_string(), "RTX 5080 16GB".to_string())),
            )
            .unwrap();
        assert_eq!(lb.items.len(), 1);
        assert_eq!(lb.items[0].run.id, "run-fast");
        assert_eq!(lb.items[0].run_count_in_group, 2);

        // Depth-filtered leaderboard returns point metrics at depth=2048
        let lb_d = store
            .query_bench_leaderboard(
                &BenchLeaderboardQuery {
                    suite_id: Some("standard".to_string()),
                    metric: Some("tg_tps".to_string()),
                    depth: Some(2048),
                    ..Default::default()
                },
                None,
            )
            .unwrap();
        assert_eq!(lb_d.items.len(), 1);
        assert_eq!(lb_d.items[0].point.as_ref().unwrap().target_depth, 2048);

        // Delete cascades cleanly to bench_points
        assert!(store.delete_bench_run("run-fast").unwrap());
        assert!(store.get_bench_run("run-fast").unwrap().is_none());
        let stats2 = store.db_stats().unwrap();
        assert_eq!(stats2.bench_runs, 1);
        assert_eq!(stats2.bench_points, 2);
    }

    #[test]
    fn capture_session_correlates_hw_samples_and_rejects_untimed_native_sessions() {
        let cfg = GhntConfig {
            in_memory: true,
            ..Default::default()
        };
        let store = UsageStore::open(&cfg, true).unwrap();
        let t0 = 1_798_200_000i64;

        // 1. Timed proxy session across 2 depth buckets + matching hw_samples
        let proxy_recs = vec![
            RequestRecord {
                ts: t0,
                source: "proxy".into(),
                model: "qwen3-coder-32b".into(),
                client: "opencode".into(),
                engine: "ollama".into(),
                via: "proxy".into(),
                status: 200,
                input_tokens: 1800,
                output_tokens: 220,
                cached_tokens: 0,
                reasoning_tokens: 40,
                duration_ms: Some(2500),
                ttft_ms: Some(320),
                ttfa_ms: Some(610),
                decode_x10: Some(920),
                finish: "stop".into(),
                trace_id: "cap-1".into(),
                session_key: "sess-proxy-1".into(),
                raw_ts: "cap-1".into(),
            },
            RequestRecord {
                ts: t0 + 12,
                source: "proxy".into(),
                model: "qwen3-coder-32b".into(),
                client: "opencode".into(),
                engine: "ollama".into(),
                via: "proxy".into(),
                status: 200,
                input_tokens: 11_400,
                output_tokens: 310,
                cached_tokens: 10_200,
                reasoning_tokens: 60,
                duration_ms: Some(3900),
                ttft_ms: Some(280),
                ttfa_ms: Some(740),
                decode_x10: Some(860),
                finish: "stop".into(),
                trace_id: "cap-2".into(),
                session_key: "sess-proxy-1".into(),
                raw_ts: "cap-2".into(),
            },
            // 2. Untimed native agent session (decode_x10 = None, ttft_ms = None)
            RequestRecord {
                ts: t0 + 100,
                source: "agent:claude".into(),
                model: "qwen3-coder-32b".into(),
                client: "claude".into(),
                engine: "native".into(),
                via: "agent".into(),
                status: 200,
                input_tokens: 8400,
                output_tokens: 260,
                cached_tokens: 7200,
                reasoning_tokens: 0,
                duration_ms: None,
                ttft_ms: None,
                ttfa_ms: None,
                decode_x10: None,
                finish: "stop".into(),
                trace_id: "cap-3".into(),
                session_key: "sess-native-untimed".into(),
                raw_ts: "cap-3".into(),
            },
        ];
        store.insert_many(&proxy_recs).unwrap();

        let mut hw = HardwareSnapshot::default();
        hw.gpus.push(crate::models::GpuTelemetry {
            index: 0,
            name: "RTX 5080".into(),
            util: Some(78),
            temp: Some(63),
            power: Some(215.0),
            vram_used: Some(15 * 1024 * 1024 * 1024),
            vram_total: Some(16 * 1024 * 1024 * 1024),
            ..Default::default()
        });
        hw.ram_used = Some(32 * 1024 * 1024 * 1024);
        hw.sync_primary_gpu_fields();
        store.insert_hw_sample(t0 + 5, &hw).unwrap();

        let hw_id = (
            "hw-fp".to_string(),
            "RTX 5080 16GB".to_string(),
            vec![BenchGpuInfo {
                name: "RTX 5080".to_string(),
                vram_bytes: Some(16 * 1024 * 1024 * 1024),
            }],
            "Ryzen 9".to_string(),
            64 * 1024 * 1024 * 1024,
            "linux-x86_64".to_string(),
        );

        // Timed session promotes cleanly with correlated VRAM/temp/power + 2 depth buckets
        let detail = store
            .capture_session_as_bench(
                &CaptureSessionRequest {
                    session_key: Some("sess-proxy-1".to_string()),
                    quant: Some("Q4_K_M".to_string()),
                    ..Default::default()
                },
                hw_id.clone(),
            )
            .unwrap();
        assert_eq!(detail.run.suite_id, SUITE_HARNESS_SESSION_ID);
        assert_eq!(detail.run.harness, "opencode");
        assert_eq!(detail.points.len(), 2);
        assert_eq!(detail.run.peak_vram_bytes, Some(15 * 1024 * 1024 * 1024));
        assert_eq!(detail.run.peak_temp_c, Some(63));
        assert_eq!(detail.run.avg_power_w, Some(215.0));
        assert!(detail.run.tok_per_watt.unwrap() > 0.3);

        // Untimed native session returns actionable Untimed error naming `--proxy`
        let err = store
            .capture_session_as_bench(
                &CaptureSessionRequest {
                    session_key: Some("sess-native-untimed".to_string()),
                    ..Default::default()
                },
                hw_id,
            )
            .unwrap_err();
        match err {
            CaptureSessionError::Untimed(msg) => {
                assert!(
                    msg.contains("--proxy"),
                    "expected --proxy guidance, got: {msg}"
                );
            }
            other => panic!("expected Untimed error, got {other:?}"),
        }
    }

    #[test]
    fn price_overrides_persist_in_sqlite_and_update_live_overview() {
        let dir = tempdir().unwrap();
        let db = dir.path().join("prices-test.db");
        let cfg = GhntConfig {
            db_path: Some(db),
            ..Default::default()
        };

        let store = UsageStore::open(&cfg, false).unwrap();
        let rec = RequestRecord {
            ts: 1_760_000_000,
            source: "test".to_string(),
            model: "custom-finetune-v1".to_string(),
            client: "opencode".to_string(),
            engine: "llama.cpp".to_string(),
            via: "proxy".to_string(),
            status: 200,
            input_tokens: 1_000_000,
            output_tokens: 500_000,
            cached_tokens: 0,
            reasoning_tokens: 0,
            duration_ms: Some(1000),
            ttft_ms: Some(100),
            ttfa_ms: None,
            decode_x10: Some(500),
            finish: "stop".to_string(),
            trace_id: "t-price-1".to_string(),
            session_key: String::new(),
            raw_ts: String::new(),
        };
        store.insert_record(&rec).unwrap();

        let before = store.pricing_overview(&[]);
        assert_eq!(before.models.len(), 1);
        assert_eq!(before.models[0].match_source, PriceMatchSource::Unmapped);
        assert!(!before.cost.mappings.contains_key("custom-finetune-v1"));

        let v0 = store.version();
        store
            .upsert_price_override(
                "custom-finetune-v1",
                "",
                ModelPrice {
                    reference: "custom".to_string(),
                    input_per_1m: 0.40,
                    cached: 0.10,
                    cached_fallback: false,
                    out: 1.20,
                },
            )
            .unwrap();
        assert!(store.version() > v0);

        let after = store.pricing_overview(&[]);
        assert_eq!(after.models[0].match_source, PriceMatchSource::Override);
        assert!(after.models[0].has_override);
        let mapped = after.cost.mappings.get("custom-finetune-v1").unwrap();
        assert!((mapped.input_per_1m - 0.40).abs() < 1e-9);
        assert!((mapped.out - 1.20).abs() < 1e-9);
        drop(store);

        // Reopen from disk and confirm override persisted and cost computes cleanly
        let reopened = UsageStore::open(&cfg, false).unwrap();
        let reloaded = reopened.pricing_overview(&[]);
        assert_eq!(reloaded.models[0].match_source, PriceMatchSource::Override);
        let cost = reopened
            .est_cloud_cost("custom-finetune-v1", 1_000_000, 0, 500_000)
            .unwrap();
        assert!((cost - 1.0).abs() < 1e-6);

        // Delete override returns model to unmapped
        assert!(reopened
            .delete_price_override("custom-finetune-v1")
            .unwrap());
        let reset = reopened.pricing_overview(&[]);
        assert_eq!(reset.models[0].match_source, PriceMatchSource::Unmapped);
    }
}
