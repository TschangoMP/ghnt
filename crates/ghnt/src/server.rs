//! Hardened Axum HTTP + lock-free SSE server (gzip, CSP, v0.1 + v0.2 endpoints, optional proxy & demo).

use crate::adapters::hardware::HardwareProber;
use crate::adapters::RuntimeCoordinator;
use crate::agents::discover_installed_agents;
use crate::auth::ResolvedAuth;
use crate::bench::export::{
    sanitize_bench_detail, sanitize_bench_run, sanitize_point, to_portable_json, to_reddit_markdown,
};
use crate::bench::import::{parse_import_bytes, ImportError};
use crate::bench::runner::{BenchCoordinator, BenchPolicy, BenchStartError};
use crate::bench::{
    builtin_suite_infos, BenchCapabilities, BenchCompareResponse, BenchImportResponse,
    BenchLeaderboardQuery, BenchListFilter, BenchProgressEvent, BenchRunRequest, BenchStatus,
    BenchSuitesResponse, CaptureSessionRequest, MAX_IMPORT_BYTES,
};
use crate::config::{BenchConfig, GhntConfig, McpConfig, OtlpConfig};
use crate::demo::{seed_demo_store, DemoRuntimeEngine};
use crate::mcp::{handle_jsonrpc_payload, McpContext, RuntimeSource};
use crate::models::{LiveRuntime, RecentWindowStats, RequestRecord};
use crate::otlp::{parse_otlp_logs, parse_otlp_traces, OtlpError, OtlpFormat};
use crate::pricing::{sync_prices, ModelPrice, PriceSource};
use crate::proxy::{build_proxy_router_with_auth, is_allowed_loopback_request, is_loopback_host};
use crate::render::{get_static_asset, render_live_html};
use crate::store::{
    range_seconds, CaptureSessionError, DeltaData, PricingOverview, QueryFilter, SnapshotOpts,
    UsageStore,
};
use axum::{
    body::{Body, Bytes},
    extract::{DefaultBodyLimit, Path as AxumPath, Query, State},
    http::{header, HeaderMap, HeaderValue, Method, Request, StatusCode},
    middleware::{self, Next},
    response::{
        sse::{Event, KeepAlive, Sse},
        IntoResponse, Response,
    },
    routing::{delete, get, post, put},
    Json, Router,
};
use chrono::Utc;
use futures_util::stream::Stream;
use serde::{Deserialize, Serialize};
use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc, Mutex,
};
use std::time::{Duration, Instant};
use tokio::net::TcpListener;
use tokio::sync::{broadcast, watch};
use tower_http::compression::CompressionLayer;

pub const WINDOW_AUTO_THRESHOLD: u64 = 25_000;

const CSP_HEADER: &str = "default-src 'none'; style-src 'self' 'unsafe-inline'; script-src 'self'; img-src 'self' data:; connect-src 'self'; font-src 'self' data:; base-uri 'none'; frame-ancestors 'none'";

#[derive(Debug, Clone, Serialize)]
pub struct RuntimeEnvelope {
    pub ts: i64,
    pub version: u64,
    pub live_runtime: LiveRuntime,
    pub recent: RecentWindowStats,
}

#[derive(Debug, Default, Clone, Serialize)]
struct Diagnostics {
    last_ingest_error: Option<String>,
    last_probe_error: Option<String>,
    ingest_error_count: u64,
    probe_error_count: u64,
}

#[derive(Clone)]
pub struct AppState {
    pub store: Arc<UsageStore>,
    pub bench: Arc<BenchCoordinator>,
    pub bench_config: BenchConfig,
    pub mcp_config: McpConfig,
    pub otlp_config: OtlpConfig,
    pub auth: ResolvedAuth,
    pub otlp_ingested: Arc<AtomicUsize>,
    pub runtime_tx: watch::Sender<RuntimeEnvelope>,
    pub delta_tx: broadcast::Sender<DeltaData>,
    pub shutdown_tx: watch::Sender<bool>,
    pub sse_clients: Arc<AtomicUsize>,
    pub max_sse_clients: usize,
    pub demo: bool,
    pub loopback_only: bool,
    pub proxy_url: Option<String>,
    diagnostics: Arc<Mutex<Diagnostics>>,
}

impl AppState {
    pub fn bench_capabilities(&self) -> BenchCapabilities {
        let read_only = self.bench_config.read_only;
        let lan_blocked = !self.loopback_only && !self.bench_config.allow_lan_bench;
        let can_run = !read_only && self.bench_config.allow_http_trigger && !lan_blocked;
        let can_delete = !read_only && !lan_blocked;
        let can_import = !read_only && !lan_blocked;
        let reason = if read_only {
            Some("Read-only mode enabled (--read-only)".to_string())
        } else if lan_blocked {
            Some(
                "Benchmark mutations are disabled on non-loopback binds (pass --allow-lan-bench or set GHNT_ALLOW_NONLOOPBACK_BENCH=1)".to_string(),
            )
        } else if !self.bench_config.allow_http_trigger {
            Some("HTTP benchmark triggering is disabled (--no-bench-trigger)".to_string())
        } else {
            None
        };
        BenchCapabilities {
            can_run,
            can_delete,
            can_import,
            read_only,
            demo: self.demo,
            reason,
        }
    }

    pub fn pricing_capabilities(&self) -> (bool, bool, Option<String>) {
        let read_only = self.bench_config.read_only;
        let lan_blocked = !self.loopback_only && !self.bench_config.allow_lan_bench;
        let can_edit = !read_only && !lan_blocked;
        let can_sync = can_edit && !self.demo;
        let reason = if read_only {
            Some("Read-only mode enabled (--read-only)".to_string())
        } else if lan_blocked {
            Some(
                "Pricing mutations are disabled on non-loopback binds (pass --allow-lan-bench or set GHNT_ALLOW_NONLOOPBACK_BENCH=1)".to_string(),
            )
        } else if self.demo {
            Some("Catalog sync is disabled in demo mode".to_string())
        } else {
            None
        };
        (can_edit, can_sync, reason)
    }

    pub fn broadcast_version_bump(&self) {
        let now_ts = Utc::now().timestamp();
        let mut cur = self.runtime_tx.borrow().clone();
        cur.ts = now_ts;
        cur.version = self.store.version();
        self.runtime_tx.send_replace(cur);
    }

    pub fn record_ingest_error(&self, msg: String) {
        if let Ok(mut d) = self.diagnostics.lock() {
            d.last_ingest_error = Some(msg);
            d.ingest_error_count += 1;
        }
    }

    pub fn record_probe_error(&self, msg: String) {
        if let Ok(mut d) = self.diagnostics.lock() {
            d.last_probe_error = Some(msg);
            d.probe_error_count += 1;
        }
    }

    pub fn ingest_live_record(&self, rec: RequestRecord) {
        match self.store.insert_record(&rec) {
            Ok(Some(delta)) => {
                let _ = self.delta_tx.send(delta);
                let now_ts = Utc::now().timestamp();
                let mut cur = self.runtime_tx.borrow().clone();
                cur.ts = now_ts;
                cur.version = self.store.version();
                if let Ok(recent) = self.store.recent_window_stats(Some(now_ts), 300) {
                    cur.recent = recent;
                }
                self.runtime_tx.send_replace(cur);
            }
            Ok(None) => {}
            Err(e) => self.record_ingest_error(e),
        }
    }
}

async fn loopback_guard(State(state): State<AppState>, req: Request<Body>, next: Next) -> Response {
    if state.loopback_only && !is_allowed_loopback_request(req.headers()) {
        let mut resp = (
            StatusCode::FORBIDDEN,
            "rejected non-loopback Host or cross-site browser request",
        )
            .into_response();
        security_headers(&mut resp, false);
        return resp;
    }
    next.run(req).await
}

async fn auth_guard(State(state): State<AppState>, req: Request<Body>, next: Next) -> Response {
    if !state.auth.is_enabled() {
        return next.run(req).await;
    }
    if req.uri().path() == "/health" && state.auth.public_health {
        return next.run(req).await;
    }
    if !state.auth.verify_headers(req.headers(), false) {
        return state.auth.unauthorized_response();
    }
    next.run(req).await
}

async fn bench_mutation_guard(
    State(state): State<AppState>,
    req: Request<Body>,
    next: Next,
) -> Response {
    let caps = state.bench_capabilities();
    let method = req.method().clone();
    let path = req.uri().path().to_string();

    if caps.read_only {
        return json_err(
            StatusCode::FORBIDDEN,
            caps.reason
                .as_deref()
                .unwrap_or("read-only mode forbids benchmark mutations"),
        );
    }
    if !state.loopback_only && !state.bench_config.allow_lan_bench {
        return json_err(
            StatusCode::FORBIDDEN,
            caps.reason
                .as_deref()
                .unwrap_or("benchmark mutations disabled on non-loopback binds"),
        );
    }
    if method == Method::POST && path == "/api/bench/run" && !caps.can_run {
        return json_err(
            StatusCode::FORBIDDEN,
            caps.reason
                .as_deref()
                .unwrap_or("HTTP benchmark triggering is disabled"),
        );
    }
    if state.loopback_only && !is_allowed_loopback_request(req.headers()) {
        return json_err(
            StatusCode::FORBIDDEN,
            "rejected non-loopback Host or cross-site browser request",
        );
    }
    if let Some(sfs) = req
        .headers()
        .get("sec-fetch-site")
        .and_then(|v| v.to_str().ok())
    {
        if sfs.eq_ignore_ascii_case("cross-site") {
            return json_err(StatusCode::FORBIDDEN, "cross-site request rejected");
        }
    }
    if method == Method::POST
        && (path == "/api/bench/run"
            || path == "/api/bench/capture-session"
            || path == "/api/bench/import")
    {
        let ct = req
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        if !ct.to_ascii_lowercase().starts_with("application/json") {
            return json_err(
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "Content-Type must be application/json",
            );
        }
    }
    next.run(req).await
}

async fn pricing_mutation_guard(
    State(state): State<AppState>,
    req: Request<Body>,
    next: Next,
) -> Response {
    let (can_edit, can_sync, reason) = state.pricing_capabilities();
    let method = req.method().clone();
    let path = req.uri().path().to_string();

    if !can_edit {
        return json_err(
            StatusCode::FORBIDDEN,
            reason
                .as_deref()
                .unwrap_or("pricing mutations are disabled"),
        );
    }
    if method == Method::POST && path == "/api/prices/sync" && !can_sync {
        return json_err(
            StatusCode::FORBIDDEN,
            reason
                .as_deref()
                .unwrap_or("pricing catalog sync is disabled"),
        );
    }
    if state.loopback_only && !is_allowed_loopback_request(req.headers()) {
        return json_err(
            StatusCode::FORBIDDEN,
            "rejected non-loopback Host or cross-site browser request",
        );
    }
    if let Some(sfs) = req
        .headers()
        .get("sec-fetch-site")
        .and_then(|v| v.to_str().ok())
    {
        if sfs.eq_ignore_ascii_case("cross-site") {
            return json_err(StatusCode::FORBIDDEN, "cross-site request rejected");
        }
    }
    if method == Method::POST || method == Method::PUT {
        let ct = req
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        if !ct.to_ascii_lowercase().starts_with("application/json") {
            return json_err(
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "Content-Type must be application/json",
            );
        }
    }
    next.run(req).await
}

fn json_err(status: StatusCode, msg: &str) -> Response {
    let mut resp = (status, Json(serde_json::json!({ "error": msg }))).into_response();
    security_headers(&mut resp, false);
    resp
}

pub fn build_app_router(state: AppState) -> Router {
    let bench_mutations = Router::new()
        .route("/api/bench/run", post(handle_bench_start))
        .route("/api/bench/cancel", post(handle_bench_cancel))
        .route(
            "/api/bench/capture-session",
            post(handle_bench_capture_session),
        )
        .route(
            "/api/bench/import",
            post(handle_bench_import).layer(DefaultBodyLimit::max(MAX_IMPORT_BYTES + 64 * 1024)),
        )
        .route("/api/bench/runs/{id}", delete(handle_bench_delete))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            bench_mutation_guard,
        ));

    let pricing_mutations = Router::new()
        .route("/api/prices/sync", post(handle_api_prices_sync))
        .route(
            "/api/prices/mappings",
            put(handle_api_prices_upsert_mapping).delete(handle_api_prices_delete_mapping),
        )
        .layer(DefaultBodyLimit::max(64 * 1024))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            pricing_mutation_guard,
        ));

    let mcp_routes = Router::new()
        .route(
            "/mcp",
            post(handle_mcp_post)
                .get(handle_mcp_get)
                .delete(handle_mcp_delete),
        )
        .layer(DefaultBodyLimit::max(1024 * 1024))
        .layer(middleware::from_fn_with_state(state.clone(), mcp_guard));

    let otlp_limit = state.otlp_config.max_body_bytes.saturating_add(64 * 1024);
    let otlp_routes = Router::new()
        .route("/v1/traces", post(handle_otlp_traces))
        .route("/v1/logs", post(handle_otlp_logs))
        .layer(DefaultBodyLimit::max(otlp_limit))
        .layer(middleware::from_fn_with_state(state.clone(), otlp_guard));

    Router::new()
        .route("/", get(handle_index))
        .route("/index.html", get(handle_index))
        .route("/assets/{*path}", get(handle_asset))
        .route("/api/usage", get(handle_api_usage))
        .route("/api/live", get(handle_api_live))
        .route("/api/summary", get(handle_api_summary))
        .route("/api/timeseries", get(handle_api_timeseries))
        .route("/api/breakdown", get(handle_api_breakdown))
        .route("/api/requests", get(handle_api_requests))
        .route("/api/prices", get(handle_api_prices))
        .route("/api/prices/catalog", get(handle_api_prices_catalog))
        .route("/api/bench/suites", get(handle_bench_suites))
        .route("/api/bench/status", get(handle_bench_status))
        .route("/api/bench/runs", get(handle_bench_runs))
        .route("/api/bench/runs/{id}", get(handle_bench_run_detail))
        .route("/api/bench/leaderboard", get(handle_bench_leaderboard))
        .route("/api/bench/compare", get(handle_bench_compare))
        .merge(bench_mutations)
        .merge(pricing_mutations)
        .merge(mcp_routes)
        .merge(otlp_routes)
        .route("/health", get(handle_health))
        .route("/events", get(handle_events))
        .layer(middleware::from_fn_with_state(state.clone(), auth_guard))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            loopback_guard,
        ))
        .layer(CompressionLayer::new())
        .with_state(state)
}

fn security_headers(resp: &mut Response, include_csp: bool) {
    let h = resp.headers_mut();
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    if include_csp {
        h.insert(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(CSP_HEADER),
        );
    }
}

async fn handle_index(State(state): State<AppState>) -> Response {
    let rt_env = state.runtime_tx.borrow().clone();
    let store = state.store.clone();
    let demo = state.demo;
    let proxy_url = state.proxy_url.clone();

    let res = tokio::task::spawn_blocking(move || {
        let auto_range = if store.total_records() > WINDOW_AUTO_THRESHOLD {
            Some("14d")
        } else {
            None
        };
        let recent = store.recent_window_stats(None, 300).ok();
        let snap = store.snapshot(SnapshotOpts {
            live: true,
            live_runtime: Some(rt_env.live_runtime),
            range_name: auto_range.map(str::to_string),
            demo,
            proxy_url,
            recent,
            ..Default::default()
        })?;
        render_live_html(&snap)
    })
    .await;

    match res {
        Ok(Ok(html)) => {
            let mut resp = (
                [
                    (header::CONTENT_TYPE, "text/html; charset=utf-8"),
                    (header::CACHE_CONTROL, "no-store"),
                ],
                html,
            )
                .into_response();
            security_headers(&mut resp, true);
            resp
        }
        Ok(Err(e)) => (StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn handle_asset(AxumPath(path): AxumPath<String>, headers: HeaderMap) -> Response {
    match get_static_asset(&path) {
        Some((bytes, mime, etag)) => {
            if headers
                .get(header::IF_NONE_MATCH)
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| v.trim() == etag)
            {
                let mut resp = (
                    StatusCode::NOT_MODIFIED,
                    [
                        (
                            header::CACHE_CONTROL,
                            "public, max-age=31536000, immutable".to_string(),
                        ),
                        (header::ETAG, etag),
                    ],
                )
                    .into_response();
                security_headers(&mut resp, false);
                return resp;
            }
            let mut resp = (
                [
                    (header::CONTENT_TYPE, mime.to_string()),
                    (
                        header::CACHE_CONTROL,
                        "public, max-age=31536000, immutable".to_string(),
                    ),
                    (header::ETAG, etag),
                ],
                bytes,
            )
                .into_response();
            security_headers(&mut resp, false);
            resp
        }
        None => (StatusCode::NOT_FOUND, "not found").into_response(),
    }
}

#[derive(Deserialize)]
struct UsageParams {
    range: Option<String>,
    since: Option<i64>,
    until: Option<i64>,
}

async fn handle_api_usage(State(state): State<AppState>, Query(p): Query<UsageParams>) -> Response {
    let rt_env = state.runtime_tx.borrow().clone();
    let store = state.store.clone();
    let demo = state.demo;
    let proxy_url = state.proxy_url.clone();

    let res = tokio::task::spawn_blocking(move || {
        let valid_range = p
            .range
            .as_deref()
            .filter(|r| range_seconds(r).is_some())
            .map(str::to_string);
        let recent = store.recent_window_stats(None, 300).ok();
        store.snapshot(SnapshotOpts {
            live: true,
            live_runtime: Some(rt_env.live_runtime),
            since: p.since,
            until: p.until,
            range_name: valid_range,
            demo,
            proxy_url,
            recent,
        })
    })
    .await;

    match res {
        Ok(Ok(snap)) => {
            let mut resp = ([(header::CACHE_CONTROL, "no-store")], Json(snap)).into_response();
            security_headers(&mut resp, false);
            resp
        }
        Ok(Err(e)) => (StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn handle_api_live(State(state): State<AppState>) -> Response {
    let mut env = state.runtime_tx.borrow().clone();
    env.ts = Utc::now().timestamp();
    env.version = state.store.version();
    if let Ok(recent) = state.store.recent_window_stats(Some(env.ts), 300) {
        env.recent = recent;
    }
    let mut resp = ([(header::CACHE_CONTROL, "no-store")], Json(env)).into_response();
    security_headers(&mut resp, false);
    resp
}

async fn handle_api_summary(
    State(state): State<AppState>,
    Query(filter): Query<QueryFilter>,
) -> Response {
    let store = state.store.clone();
    match tokio::task::spawn_blocking(move || store.query_summary(&filter)).await {
        Ok(Ok(summary)) => {
            let mut resp = ([(header::CACHE_CONTROL, "no-store")], Json(summary)).into_response();
            security_headers(&mut resp, false);
            resp
        }
        Ok(Err(e)) => (StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct TimeseriesParams {
    #[serde(flatten)]
    filter: QueryFilter,
    bucket: Option<String>,
}

async fn handle_api_timeseries(
    State(state): State<AppState>,
    Query(p): Query<TimeseriesParams>,
) -> Response {
    let store = state.store.clone();
    let bucket = p.bucket.unwrap_or_else(|| "auto".to_string());
    match tokio::task::spawn_blocking(move || store.query_timeseries(&p.filter, &bucket)).await {
        Ok(Ok(series)) => {
            let mut resp = ([(header::CACHE_CONTROL, "no-store")], Json(series)).into_response();
            security_headers(&mut resp, false);
            resp
        }
        Ok(Err(e)) => (StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct BreakdownParams {
    #[serde(flatten)]
    filter: QueryFilter,
    group_by: Option<String>,
}

async fn handle_api_breakdown(
    State(state): State<AppState>,
    Query(p): Query<BreakdownParams>,
) -> Response {
    let store = state.store.clone();
    let gb = p.group_by.unwrap_or_else(|| "model".to_string());
    match tokio::task::spawn_blocking(move || store.query_breakdown(&p.filter, &gb)).await {
        Ok(Ok(rows)) => {
            let mut resp = ([(header::CACHE_CONTROL, "no-store")], Json(rows)).into_response();
            security_headers(&mut resp, false);
            resp
        }
        Ok(Err(e)) => (StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct RequestsParams {
    #[serde(flatten)]
    filter: QueryFilter,
    page: Option<usize>,
    limit: Option<usize>,
    sort: Option<String>,
    dir: Option<String>,
    q: Option<String>,
}

async fn handle_api_requests(
    State(state): State<AppState>,
    Query(p): Query<RequestsParams>,
) -> Response {
    let store = state.store.clone();
    let page = p.page.unwrap_or(1);
    let limit = p.limit.unwrap_or(50);
    let sort = p.sort.unwrap_or_else(|| "ts".to_string());
    let dir = p.dir.unwrap_or_else(|| "desc".to_string());
    let q = p.q;
    match tokio::task::spawn_blocking(move || {
        store.query_requests_paginated(&p.filter, page, limit, &sort, &dir, q.as_deref())
    })
    .await
    {
        Ok(Ok(paged)) => {
            let mut resp = ([(header::CACHE_CONTROL, "no-store")], Json(paged)).into_response();
            security_headers(&mut resp, false);
            resp
        }
        Ok(Err(e)) => (StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

#[derive(Debug, Serialize)]
struct PricingHttpResponse {
    #[serde(flatten)]
    overview: PricingOverview,
    version: u64,
    can_edit: bool,
    can_sync: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
}

fn build_pricing_http_response(state: &AppState) -> PricingHttpResponse {
    let active_models: Vec<String> = state
        .runtime_tx
        .borrow()
        .live_runtime
        .active_models
        .iter()
        .map(|m| m.model.clone())
        .collect();
    let overview = state.store.pricing_overview(&active_models);
    let (can_edit, can_sync, reason) = state.pricing_capabilities();
    PricingHttpResponse {
        overview,
        version: state.store.version(),
        can_edit,
        can_sync,
        reason,
    }
}

async fn handle_api_prices(State(state): State<AppState>) -> Response {
    let st = state.clone();
    match tokio::task::spawn_blocking(move || build_pricing_http_response(&st)).await {
        Ok(payload) => {
            let mut resp = ([(header::CACHE_CONTROL, "no-store")], Json(payload)).into_response();
            security_headers(&mut resp, false);
            resp
        }
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

#[derive(Debug, Deserialize)]
struct PriceCatalogQuery {
    q: Option<String>,
    limit: Option<usize>,
}

async fn handle_api_prices_catalog(
    State(state): State<AppState>,
    Query(params): Query<PriceCatalogQuery>,
) -> Response {
    let store = state.store.clone();
    let q = params.q.unwrap_or_default();
    let limit = params.limit.unwrap_or(30).clamp(1, 200);
    match tokio::task::spawn_blocking(move || store.search_price_catalog(&q, limit)).await {
        Ok(res) => {
            let mut resp = ([(header::CACHE_CONTROL, "no-store")], Json(res)).into_response();
            security_headers(&mut resp, false);
            resp
        }
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

#[derive(Debug, Default, Deserialize)]
struct PriceSyncBody {
    #[serde(default)]
    source: Option<String>,
}

async fn handle_api_prices_sync(
    State(state): State<AppState>,
    Json(body): Json<PriceSyncBody>,
) -> Response {
    let source_raw = body
        .source
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("models.dev");
    let source = match PriceSource::parse(source_raw) {
        Ok(s) => s,
        Err(e) => return json_err(StatusCode::BAD_REQUEST, &e),
    };
    let out_path = state.store.prices_path();
    let catalog = match sync_prices(source, &out_path).await {
        Ok(c) => c,
        Err(e) => return json_err(StatusCode::BAD_GATEWAY, &e),
    };
    state.store.apply_synced_catalog(catalog);
    state.broadcast_version_bump();

    let st = state.clone();
    match tokio::task::spawn_blocking(move || build_pricing_http_response(&st)).await {
        Ok(payload) => {
            let mut resp = ([(header::CACHE_CONTROL, "no-store")], Json(payload)).into_response();
            security_headers(&mut resp, false);
            resp
        }
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

#[derive(Debug, Deserialize)]
struct PriceMappingBody {
    model: String,
    #[serde(default)]
    alias_key: Option<String>,
    #[serde(default)]
    reference: Option<String>,
    #[serde(rename = "in", default)]
    input_per_1m: Option<f64>,
    #[serde(default)]
    cached: Option<f64>,
    #[serde(default)]
    out: Option<f64>,
}

fn validate_usd_rate(name: &str, v: f64) -> Result<f64, String> {
    if !v.is_finite() || !(0.0..=100_000.0).contains(&v) {
        return Err(format!(
            "{name} rate must be a finite number between 0 and 100,000"
        ));
    }
    Ok(v)
}

async fn handle_api_prices_upsert_mapping(
    State(state): State<AppState>,
    Json(body): Json<PriceMappingBody>,
) -> Response {
    let model = body.model.trim().to_string();
    if model.is_empty() {
        return json_err(StatusCode::BAD_REQUEST, "model name cannot be empty");
    }
    if model.len() > 240 {
        return json_err(
            StatusCode::BAD_REQUEST,
            "model name exceeds 240 character limit",
        );
    }

    let alias_key = body
        .alias_key
        .as_deref()
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    if alias_key.len() > 240 {
        return json_err(
            StatusCode::BAD_REQUEST,
            "alias_key exceeds 240 character limit",
        );
    }

    let input_rate = match body.input_per_1m {
        Some(v) => match validate_usd_rate("input", v) {
            Ok(x) => Some(x),
            Err(e) => return json_err(StatusCode::BAD_REQUEST, &e),
        },
        None => None,
    };
    let cached_rate = match body.cached {
        Some(v) => match validate_usd_rate("cached", v) {
            Ok(x) => Some(x),
            Err(e) => return json_err(StatusCode::BAD_REQUEST, &e),
        },
        None => None,
    };
    let output_rate = match body.out {
        Some(v) => match validate_usd_rate("output", v) {
            Ok(x) => Some(x),
            Err(e) => return json_err(StatusCode::BAD_REQUEST, &e),
        },
        None => None,
    };

    let custom_ref = body
        .reference
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(160).collect::<String>());

    let price = if !alias_key.is_empty() {
        if let Some(mut resolved) = state.store.resolve_alias_price(&alias_key) {
            if let Some(r) = custom_ref {
                resolved.reference = r;
            }
            resolved
        } else if let (Some(inp), Some(out)) = (input_rate, output_rate) {
            let (cached, cached_fallback) = match cached_rate {
                Some(c) => (c, false),
                None => (inp, true),
            };
            ModelPrice {
                reference: custom_ref.unwrap_or_else(|| alias_key.clone()),
                input_per_1m: inp,
                cached,
                cached_fallback,
                out,
            }
        } else {
            return json_err(
                StatusCode::BAD_REQUEST,
                &format!("unknown catalog reference '{alias_key}'"),
            );
        }
    } else {
        let (Some(inp), Some(out)) = (input_rate, output_rate) else {
            return json_err(
                StatusCode::BAD_REQUEST,
                "input ('in') and output ('out') USD rates per 1M tokens are required",
            );
        };
        let (cached, cached_fallback) = match cached_rate {
            Some(c) => (c, false),
            None => (inp, true),
        };
        ModelPrice {
            reference: custom_ref.unwrap_or_else(|| "custom".to_string()),
            input_per_1m: inp,
            cached,
            cached_fallback,
            out,
        }
    };

    let store = state.store.clone();
    let upsert_res =
        tokio::task::spawn_blocking(move || store.upsert_price_override(&model, &alias_key, price))
            .await;
    match upsert_res {
        Ok(Ok(_)) => {
            state.broadcast_version_bump();
            let st = state.clone();
            match tokio::task::spawn_blocking(move || build_pricing_http_response(&st)).await {
                Ok(payload) => {
                    let mut resp =
                        ([(header::CACHE_CONTROL, "no-store")], Json(payload)).into_response();
                    security_headers(&mut resp, false);
                    resp
                }
                Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
            }
        }
        Ok(Err(e)) => json_err(StatusCode::BAD_REQUEST, &e),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

#[derive(Debug, Deserialize)]
struct DeletePriceMappingQuery {
    model: Option<String>,
}

async fn handle_api_prices_delete_mapping(
    State(state): State<AppState>,
    Query(params): Query<DeletePriceMappingQuery>,
) -> Response {
    let model = params
        .model
        .as_deref()
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    if model.is_empty() {
        return json_err(StatusCode::BAD_REQUEST, "missing 'model' query parameter");
    }
    let store = state.store.clone();
    let del_res = tokio::task::spawn_blocking(move || store.delete_price_override(&model)).await;
    match del_res {
        Ok(Ok(deleted)) => {
            if deleted {
                state.broadcast_version_bump();
            }
            let st = state.clone();
            match tokio::task::spawn_blocking(move || build_pricing_http_response(&st)).await {
                Ok(payload) => {
                    let mut resp = (
                        [(header::CACHE_CONTROL, "no-store")],
                        Json(serde_json::json!({
                            "ok": true,
                            "deleted": deleted,
                            "pricing": payload,
                        })),
                    )
                        .into_response();
                    security_headers(&mut resp, false);
                    resp
                }
                Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
            }
        }
        Ok(Err(e)) => json_err(StatusCode::BAD_REQUEST, &e),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

async fn mcp_guard(State(state): State<AppState>, req: Request<Body>, next: Next) -> Response {
    if !state.mcp_config.enabled {
        return json_err(
            StatusCode::NOT_FOUND,
            "MCP HTTP endpoint is disabled (--no-mcp)",
        );
    }
    if !state.loopback_only && !state.mcp_config.allow_lan {
        return json_err(
            StatusCode::FORBIDDEN,
            "MCP HTTP endpoint is restricted to loopback binds (pass --allow-lan-mcp or set [mcp] allow_lan = true)",
        );
    }
    if state.loopback_only && !is_allowed_loopback_request(req.headers()) {
        return json_err(
            StatusCode::FORBIDDEN,
            "rejected non-loopback Host or cross-site browser request",
        );
    }
    if let Some(sfs) = req
        .headers()
        .get("sec-fetch-site")
        .and_then(|v| v.to_str().ok())
    {
        if sfs.eq_ignore_ascii_case("cross-site") {
            return json_err(StatusCode::FORBIDDEN, "cross-site request rejected");
        }
    }
    if req.method() == Method::POST {
        let ct = req
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        if !ct.to_ascii_lowercase().starts_with("application/json") {
            return json_err(
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "Content-Type must be application/json",
            );
        }
    }
    next.run(req).await
}

async fn handle_mcp_post(State(state): State<AppState>, body: Bytes) -> Response {
    let Ok(raw) = std::str::from_utf8(&body) else {
        return json_err(StatusCode::BAD_REQUEST, "request body must be valid UTF-8");
    };
    let caps = state.bench_capabilities();
    let ctx = McpContext {
        store: state.store.clone(),
        bench: state.bench.clone(),
        runtime: RuntimeSource::Watch(state.runtime_tx.subscribe()),
        allow_bench: state.mcp_config.allow_bench && caps.can_run,
        read_only: caps.read_only,
        demo: state.demo,
        proxy_url: state.proxy_url.clone(),
    };

    match handle_jsonrpc_payload(&ctx, raw).await {
        Ok(Some(v)) => {
            let mut resp = ([(header::CACHE_CONTROL, "no-store")], Json(v)).into_response();
            security_headers(&mut resp, false);
            resp
        }
        Ok(None) => {
            let mut resp =
                (StatusCode::ACCEPTED, [(header::CACHE_CONTROL, "no-store")]).into_response();
            security_headers(&mut resp, false);
            resp
        }
        Err(err_val) => {
            let mut resp = (
                StatusCode::BAD_REQUEST,
                [(header::CACHE_CONTROL, "no-store")],
                Json(err_val),
            )
                .into_response();
            security_headers(&mut resp, false);
            resp
        }
    }
}

async fn handle_mcp_get() -> Response {
    let mut resp = (
        StatusCode::METHOD_NOT_ALLOWED,
        [
            (header::ALLOW, "POST, DELETE"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        Json(serde_json::json!({
            "error": "GHNT MCP Streamable HTTP endpoint accepts JSON-RPC 2.0 POST requests on /mcp"
        })),
    )
        .into_response();
    security_headers(&mut resp, false);
    resp
}

async fn handle_mcp_delete() -> Response {
    let mut resp = (
        StatusCode::NO_CONTENT,
        [(header::CACHE_CONTROL, "no-store")],
    )
        .into_response();
    security_headers(&mut resp, false);
    resp
}

async fn otlp_guard(State(state): State<AppState>, req: Request<Body>, next: Next) -> Response {
    if !state.otlp_config.enabled {
        return json_err(
            StatusCode::NOT_FOUND,
            "OTLP/HTTP receiver is disabled (--no-otlp)",
        );
    }
    if !state.loopback_only && !state.otlp_config.allow_lan {
        return json_err(
            StatusCode::FORBIDDEN,
            "OTLP/HTTP receiver is restricted to loopback binds (pass --allow-lan-otlp or set [otlp] allow_lan = true)",
        );
    }
    if state.loopback_only && !is_allowed_loopback_request(req.headers()) {
        return json_err(
            StatusCode::FORBIDDEN,
            "rejected non-loopback Host or cross-site browser request",
        );
    }
    if let Some(sfs) = req
        .headers()
        .get("sec-fetch-site")
        .and_then(|v| v.to_str().ok())
    {
        if sfs.eq_ignore_ascii_case("cross-site") {
            return json_err(StatusCode::FORBIDDEN, "cross-site request rejected");
        }
    }
    next.run(req).await
}

fn otlp_ok_response(format: OtlpFormat) -> Response {
    let mut resp = match format {
        OtlpFormat::Json => (
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, "application/json"),
                (header::CACHE_CONTROL, "no-store"),
            ],
            r#"{"partialSuccess":{}}"#,
        )
            .into_response(),
        OtlpFormat::Protobuf => (
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, "application/x-protobuf"),
                (header::CACHE_CONTROL, "no-store"),
            ],
            Vec::<u8>::new(),
        )
            .into_response(),
    };
    security_headers(&mut resp, false);
    resp
}

fn otlp_err_response(err: OtlpError) -> Response {
    match err {
        OtlpError::TooLarge(m) => json_err(StatusCode::PAYLOAD_TOO_LARGE, &m),
        OtlpError::UnsupportedMediaType(m) => json_err(StatusCode::UNSUPPORTED_MEDIA_TYPE, &m),
        OtlpError::Invalid(m) => json_err(StatusCode::BAD_REQUEST, &m),
    }
}

async fn handle_otlp_traces(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let ct = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/json");
    let ce = headers
        .get(header::CONTENT_ENCODING)
        .and_then(|v| v.to_str().ok());
    let parsed = match parse_otlp_traces(&body, ct, ce, state.otlp_config.max_body_bytes) {
        Ok(p) => p,
        Err(e) => return otlp_err_response(e),
    };
    let count = parsed.records.len();
    for rec in parsed.records {
        state.ingest_live_record(rec);
    }
    if count > 0 {
        state.otlp_ingested.fetch_add(count, Ordering::Relaxed);
    }
    otlp_ok_response(parsed.format)
}

async fn handle_otlp_logs(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let ct = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/json");
    let ce = headers
        .get(header::CONTENT_ENCODING)
        .and_then(|v| v.to_str().ok());
    let parsed = match parse_otlp_logs(&body, ct, ce, state.otlp_config.max_body_bytes) {
        Ok(p) => p,
        Err(e) => return otlp_err_response(e),
    };
    let count = parsed.records.len();
    for rec in parsed.records {
        state.ingest_live_record(rec);
    }
    if count > 0 {
        state.otlp_ingested.fetch_add(count, Ordering::Relaxed);
    }
    otlp_ok_response(parsed.format)
}

async fn handle_health(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if state.auth.is_enabled()
        && state.auth.public_health
        && !state.auth.verify_headers(&headers, false)
    {
        let mut resp = (
            [(header::CACHE_CONTROL, "no-store")],
            Json(serde_json::json!({ "ok": true })),
        )
            .into_response();
        security_headers(&mut resp, false);
        return resp;
    }
    let rt = state.runtime_tx.borrow().live_runtime.clone();
    let diag = state
        .diagnostics
        .lock()
        .map(|d| d.clone())
        .unwrap_or_default();
    let mcp_http_active =
        state.mcp_config.enabled && (state.loopback_only || state.mcp_config.allow_lan);
    let mcp_allow_bench =
        mcp_http_active && state.mcp_config.allow_bench && state.bench_capabilities().can_run;
    let otlp_http_active =
        state.otlp_config.enabled && (state.loopback_only || state.otlp_config.allow_lan);
    let body = serde_json::json!({
        "ok": true,
        "runtime_backend": "rust",
        "version": state.store.version(),
        "records": state.store.total_records(),
        "db": state.store.db_name_for_http(),
        "demo": state.demo,
        "proxy_url": state.proxy_url,
        "auth_enabled": state.auth.is_enabled(),
        "auth_mode": state.auth.mode_summary(),
        "mcp_enabled": mcp_http_active,
        "mcp_allow_bench": mcp_allow_bench,
        "otlp_enabled": otlp_http_active,
        "otlp_ingested": state.otlp_ingested.load(Ordering::Relaxed),
        "sse_clients": state.sse_clients.load(Ordering::Relaxed),
        "max_sse_clients": state.max_sse_clients,
        "adapters": rt.adapters,
        "strata_up": rt.strata_up,
        "llama_up": rt.llama_up,
        "last_ingest_error": diag.last_ingest_error,
        "last_probe_error": diag.last_probe_error,
        "ingest_error_count": diag.ingest_error_count,
        "probe_error_count": diag.probe_error_count,
    });
    let mut resp = ([(header::CACHE_CONTROL, "no-store")], Json(body)).into_response();
    security_headers(&mut resp, false);
    resp
}

struct SseClientGuard {
    counter: Arc<AtomicUsize>,
}

impl Drop for SseClientGuard {
    fn drop(&mut self) {
        self.counter.fetch_sub(1, Ordering::AcqRel);
    }
}

async fn handle_events(State(state): State<AppState>) -> Response {
    // Enforce max_sse_clients cap atomically
    let prev = state.sse_clients.fetch_add(1, Ordering::AcqRel);
    if prev >= state.max_sse_clients {
        state.sse_clients.fetch_sub(1, Ordering::AcqRel);
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(serde_json::json!({ "error": "too many SSE clients" })),
        )
            .into_response();
    }

    let guard = SseClientGuard {
        counter: state.sse_clients.clone(),
    };
    let mut runtime_rx = state.runtime_tx.subscribe();
    let delta_rx = state.delta_tx.subscribe();
    let bench_rx = state.bench.subscribe_progress();
    let bench_initial = state.bench.status();
    let shutdown_rx = state.shutdown_tx.subscribe();
    let store = state.store.clone();
    let initial = runtime_rx.borrow_and_update().clone();

    let stream = async_stream(
        guard,
        initial,
        runtime_rx,
        delta_rx,
        bench_initial,
        bench_rx,
        shutdown_rx,
        store,
    );

    let mut resp = Sse::new(stream)
        .keep_alive(
            KeepAlive::new()
                .interval(Duration::from_secs(15))
                .text("keepalive"),
        )
        .into_response();
    resp.headers_mut().insert(
        header::HeaderName::from_static("x-accel-buffering"),
        HeaderValue::from_static("no"),
    );
    security_headers(&mut resp, false);
    resp
}

#[derive(Debug, Deserialize)]
struct BenchRunDetailQuery {
    format: Option<String>,
}

async fn handle_bench_suites(State(state): State<AppState>) -> Response {
    let latest_rt = state.runtime_tx.borrow().live_runtime.clone();
    let bench = state.bench.clone();
    let caps = state.bench_capabilities();
    let res = tokio::task::spawn_blocking(move || {
        let targets = bench.targets(Some(&latest_rt));
        let (fp, lbl) = bench.current_hardware_pair(Some(&latest_rt));
        BenchSuitesResponse {
            suites: builtin_suite_infos(),
            capabilities: caps,
            targets,
            current_hardware_fingerprint: Some(fp),
            current_hardware_label: Some(lbl),
        }
    })
    .await;

    match res {
        Ok(payload) => {
            let mut resp = Json(payload).into_response();
            resp.headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            security_headers(&mut resp, false);
            resp
        }
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

async fn handle_bench_status(State(state): State<AppState>) -> Response {
    let mut resp = Json(state.bench.status()).into_response();
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    security_headers(&mut resp, false);
    resp
}

async fn handle_bench_runs(
    State(state): State<AppState>,
    Query(filter): Query<BenchListFilter>,
) -> Response {
    let store = state.store.clone();
    let res = tokio::task::spawn_blocking(move || store.list_bench_runs(&filter)).await;
    match res {
        Ok(Ok(mut page)) => {
            page.items = page.items.iter().map(sanitize_bench_run).collect();
            let mut resp = Json(page).into_response();
            resp.headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            security_headers(&mut resp, false);
            resp
        }
        Ok(Err(e)) => json_err(StatusCode::INTERNAL_SERVER_ERROR, &e),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

async fn handle_bench_run_detail(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<BenchRunDetailQuery>,
) -> Response {
    let store = state.store.clone();
    let res = tokio::task::spawn_blocking(move || store.get_bench_run(&id)).await;
    match res {
        Ok(Ok(Some(detail))) => {
            let fmt = q
                .format
                .as_deref()
                .map(str::trim)
                .unwrap_or("")
                .to_ascii_lowercase();
            let mut resp = if fmt == "markdown" || fmt == "md" {
                let md = to_reddit_markdown(&detail);
                ([(header::CONTENT_TYPE, "text/markdown; charset=utf-8")], md).into_response()
            } else if fmt == "portable" {
                Json(to_portable_json(&detail)).into_response()
            } else {
                Json(sanitize_bench_detail(&detail)).into_response()
            };
            resp.headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            security_headers(&mut resp, false);
            resp
        }
        Ok(Ok(None)) => json_err(StatusCode::NOT_FOUND, "benchmark run not found"),
        Ok(Err(e)) => json_err(StatusCode::INTERNAL_SERVER_ERROR, &e),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

async fn handle_bench_leaderboard(
    State(state): State<AppState>,
    Query(q): Query<BenchLeaderboardQuery>,
) -> Response {
    let store = state.store.clone();
    let bench = state.bench.clone();
    let latest_rt = state.runtime_tx.borrow().live_runtime.clone();
    let res = tokio::task::spawn_blocking(move || {
        let hw = bench.current_hardware_pair(Some(&latest_rt));
        store.query_bench_leaderboard(&q, Some(hw))
    })
    .await;
    match res {
        Ok(Ok(mut lb)) => {
            for item in &mut lb.items {
                item.run = sanitize_bench_run(&item.run);
                if let Some(p) = &item.point {
                    item.point = Some(sanitize_point(p));
                }
            }
            let mut resp = Json(lb).into_response();
            resp.headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            security_headers(&mut resp, false);
            resp
        }
        Ok(Err(e)) => json_err(StatusCode::INTERNAL_SERVER_ERROR, &e),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

async fn handle_bench_start(
    State(state): State<AppState>,
    Json(req): Json<BenchRunRequest>,
) -> Response {
    let latest_rt = state.runtime_tx.borrow().live_runtime.clone();
    match state.bench.start_run(req, Some(latest_rt)).await {
        Ok(ack) => {
            let mut resp = (
                StatusCode::ACCEPTED,
                Json(serde_json::json!({
                    "run_id": ack.run_id,
                    "status": ack.status,
                })),
            )
                .into_response();
            security_headers(&mut resp, false);
            resp
        }
        Err(BenchStartError::Busy(cur)) => {
            let mut resp = (
                StatusCode::CONFLICT,
                Json(serde_json::json!({
                    "error": "a benchmark run is already in progress",
                    "status": cur,
                })),
            )
                .into_response();
            security_headers(&mut resp, false);
            resp
        }
        Err(BenchStartError::BadRequest(msg)) => json_err(StatusCode::BAD_REQUEST, &msg),
        Err(BenchStartError::Internal(msg)) => json_err(StatusCode::INTERNAL_SERVER_ERROR, &msg),
    }
}

async fn handle_bench_cancel(State(state): State<AppState>) -> Response {
    let cancelled = state.bench.request_cancel();
    let mut resp = Json(serde_json::json!({
        "ok": true,
        "cancelling": cancelled,
        "status": state.bench.status(),
    }))
    .into_response();
    security_headers(&mut resp, false);
    resp
}

async fn handle_bench_delete(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    let store = state.store.clone();
    let res = tokio::task::spawn_blocking(move || store.delete_bench_run(&id)).await;
    match res {
        Ok(Ok(true)) => {
            let mut resp = Json(serde_json::json!({ "ok": true, "deleted": true })).into_response();
            security_headers(&mut resp, false);
            resp
        }
        Ok(Ok(false)) => json_err(StatusCode::NOT_FOUND, "benchmark run not found"),
        Ok(Err(e)) => json_err(StatusCode::INTERNAL_SERVER_ERROR, &e),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

#[derive(Debug, Deserialize)]
struct BenchCompareQuery {
    ids: Option<String>,
}

async fn handle_bench_compare(
    State(state): State<AppState>,
    Query(q): Query<BenchCompareQuery>,
) -> Response {
    let ids: Vec<String> = q
        .ids
        .unwrap_or_default()
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .take(4)
        .collect();
    if ids.is_empty() {
        let mut resp = Json(BenchCompareResponse { runs: Vec::new() }).into_response();
        security_headers(&mut resp, false);
        return resp;
    }
    let store = state.store.clone();
    let res = tokio::task::spawn_blocking(move || store.get_bench_runs_by_ids(&ids)).await;
    match res {
        Ok(Ok(runs)) => {
            let runs = runs.iter().map(sanitize_bench_detail).collect();
            let mut resp = Json(BenchCompareResponse { runs }).into_response();
            resp.headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            security_headers(&mut resp, false);
            resp
        }
        Ok(Err(e)) => json_err(StatusCode::INTERNAL_SERVER_ERROR, &e),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

async fn handle_bench_capture_session(
    State(state): State<AppState>,
    Json(req): Json<CaptureSessionRequest>,
) -> Response {
    let store = state.store.clone();
    let bench = state.bench.clone();
    let latest_rt = state.runtime_tx.borrow().live_runtime.clone();
    let res = tokio::task::spawn_blocking(move || {
        let hw = bench.current_hardware_full(Some(&latest_rt));
        store.capture_session_as_bench(&req, hw)
    })
    .await;
    match res {
        Ok(Ok(detail)) => {
            let mut resp =
                (StatusCode::CREATED, Json(sanitize_bench_detail(&detail))).into_response();
            security_headers(&mut resp, false);
            resp
        }
        Ok(Err(CaptureSessionError::BadRequest(msg))) => json_err(StatusCode::BAD_REQUEST, &msg),
        Ok(Err(CaptureSessionError::NotFound(msg))) => json_err(StatusCode::NOT_FOUND, &msg),
        Ok(Err(CaptureSessionError::Untimed(msg))) => {
            json_err(StatusCode::UNPROCESSABLE_ENTITY, &msg)
        }
        Ok(Err(CaptureSessionError::Internal(msg))) => {
            json_err(StatusCode::INTERNAL_SERVER_ERROR, &msg)
        }
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

async fn handle_bench_import(State(state): State<AppState>, body: Bytes) -> Response {
    let parsed = match parse_import_bytes(&body) {
        Ok(p) => p,
        Err(ImportError::TooLarge(msg)) => return json_err(StatusCode::PAYLOAD_TOO_LARGE, &msg),
        Err(ImportError::Invalid(msg)) => return json_err(StatusCode::BAD_REQUEST, &msg),
    };
    let format = parsed.format;
    let store = state.store.clone();
    let res = tokio::task::spawn_blocking(move || store.import_bench_runs(parsed.runs)).await;
    match res {
        Ok(Ok((imported, skipped_duplicates))) => {
            let code = if imported.is_empty() {
                StatusCode::OK
            } else {
                StatusCode::CREATED
            };
            let mut resp = (
                code,
                Json(BenchImportResponse {
                    imported,
                    skipped_duplicates,
                    format,
                }),
            )
                .into_response();
            security_headers(&mut resp, false);
            resp
        }
        Ok(Err(e)) => json_err(StatusCode::INTERNAL_SERVER_ERROR, &e),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

#[allow(clippy::too_many_arguments)]
fn async_stream(
    guard: SseClientGuard,
    initial: RuntimeEnvelope,
    mut runtime_rx: watch::Receiver<RuntimeEnvelope>,
    mut delta_rx: broadcast::Receiver<DeltaData>,
    bench_initial: BenchStatus,
    mut bench_rx: broadcast::Receiver<BenchProgressEvent>,
    mut shutdown_rx: watch::Receiver<bool>,
    store: Arc<UsageStore>,
) -> impl Stream<Item = Result<Event, Infallible>> + Send + 'static {
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<Event, Infallible>>(32);
    tokio::spawn(async move {
        let _guard = guard;
        if *shutdown_rx.borrow() {
            return;
        }
        if let Ok(json) = serde_json::to_string(&initial) {
            if tx
                .send(Ok(Event::default().event("runtime").data(json)))
                .await
                .is_err()
            {
                return;
            }
        }
        if bench_initial.running {
            let ev = BenchProgressEvent {
                kind: "phase".to_string(),
                status: bench_initial,
                message: None,
                completed_run_id: None,
                error: None,
            };
            if let Ok(json) = serde_json::to_string(&ev) {
                if tx
                    .send(Ok(Event::default().event("bench_progress").data(json)))
                    .await
                    .is_err()
                {
                    return;
                }
            }
        }
        loop {
            tokio::select! {
                _ = shutdown_rx.changed() => {
                    if *shutdown_rx.borrow() {
                        break;
                    }
                }
                res = delta_rx.recv() => {
                    match res {
                        Ok(delta) => {
                            if let Ok(json) = serde_json::to_string(&delta) {
                                if tx.send(Ok(Event::default().event("delta").data(json))).await.is_err() {
                                    break;
                                }
                            }
                        }
                        Err(broadcast::error::RecvError::Lagged(_)) => {
                            let reset = serde_json::json!({ "version": store.version() }).to_string();
                            if tx.send(Ok(Event::default().event("reset").data(reset))).await.is_err() {
                                break;
                            }
                        }
                        Err(broadcast::error::RecvError::Closed) => break,
                    }
                }
                res = bench_rx.recv() => {
                    match res {
                        Ok(ev) => {
                            if let Ok(json) = serde_json::to_string(&ev) {
                                if tx.send(Ok(Event::default().event("bench_progress").data(json))).await.is_err() {
                                    break;
                                }
                            }
                        }
                        Err(broadcast::error::RecvError::Lagged(_)) => {}
                        Err(broadcast::error::RecvError::Closed) => break,
                    }
                }
                res = runtime_rx.changed() => {
                    if res.is_err() {
                        break;
                    }
                    let env = runtime_rx.borrow_and_update().clone();
                    if let Ok(json) = serde_json::to_string(&env) {
                        if tx.send(Ok(Event::default().event("runtime").data(json))).await.is_err() {
                            break;
                        }
                    }
                }
            }
        }
    });
    tokio_stream::wrappers::ReceiverStream::new(rx)
}

#[cfg(test)]
pub fn validate_proxy_bind_safety(cfg: &crate::config::ProxyConfig) -> Result<(), String> {
    validate_proxy_bind_safety_with_auth(cfg, &ResolvedAuth::default())
}

pub fn validate_proxy_bind_safety_with_auth(
    cfg: &crate::config::ProxyConfig,
    auth: &ResolvedAuth,
) -> Result<(), String> {
    if is_loopback_host(&cfg.host) || auth.proxy_auth_enabled() {
        return Ok(());
    }
    let allow_override = std::env::var("GHNT_ALLOW_UNAUTH_NONLOOPBACK_PROXY")
        .ok()
        .as_deref()
        == Some("1");
    let mut key_envs: Vec<&str> = Vec::new();
    if !cfg.upstream_api_key_env.is_empty() {
        key_envs.push(cfg.upstream_api_key_env.as_str());
    }
    for r in &cfg.routes {
        if !r.api_key_env.is_empty() {
            key_envs.push(r.api_key_env.as_str());
        }
    }
    if !key_envs.is_empty() && !allow_override {
        return Err(format!(
            "refusing to bind unauthenticated proxy on non-loopback address {:?} while upstream API key env(s) {:?} are configured; enable GHNT_AUTH_TOKEN/GHNT_BASIC_AUTH, bind to 127.0.0.1, place behind an authenticating reverse proxy, or set GHNT_ALLOW_UNAUTH_NONLOOPBACK_PROXY=1",
            cfg.host, key_envs
        ));
    }
    eprintln!(
        "ghnt warning: binding unauthenticated proxy to non-loopback address {:?} (set GHNT_AUTH_TOKEN / GHNT_BASIC_AUTH, place behind a reverse proxy, or use --proxy-host 127.0.0.1).",
        cfg.host
    );
    Ok(())
}

pub async fn serve_dashboard(
    cfg: GhntConfig,
    probe_runtime: bool,
    demo: bool,
) -> Result<(), String> {
    let resolved_auth = ResolvedAuth::from_config(&cfg.auth)?;
    if !is_loopback_host(&cfg.host) {
        if resolved_auth.is_enabled() {
            eprintln!(
                "ghnt note: binding to non-loopback address {:?} with {} auth enabled (terminate TLS via Caddy/nginx/Tailscale when crossing untrusted networks).",
                cfg.host,
                resolved_auth.mode_summary()
            );
        } else {
            eprintln!(
                "ghnt warning: binding to non-loopback address {:?} without authentication (set GHNT_AUTH_TOKEN / GHNT_BASIC_AUTH, place behind a reverse proxy, or use --host 127.0.0.1).",
                cfg.host
            );
        }
    }

    let store = Arc::new(UsageStore::open(&cfg, demo)?);
    if !demo && cfg.scan_agents {
        let targets = discover_installed_agents();
        let reports = store.scan_native_agents(&targets);
        for r in reports {
            if r.inserted_records > 0 {
                println!(
                    "GHNT scan: {} +{} requests ({})",
                    r.agent,
                    r.inserted_records,
                    r.path.display()
                );
            }
        }
    }
    let mut demo_engine: Option<DemoRuntimeEngine> = None;
    let mut coordinator: Option<Arc<RuntimeCoordinator>> = None;

    let init_rt = if demo {
        seed_demo_store(&store, 320, 72, 42)?;
        let mut eng = DemoRuntimeEngine::new(7);
        let (rt, _) = eng.tick();
        demo_engine = Some(eng);
        rt
    } else if probe_runtime {
        let coord = Arc::new(RuntimeCoordinator::from_config(&cfg).await?);
        let rt = coord.probe().await;
        coordinator = Some(coord);
        rt
    } else {
        LiveRuntime::empty(Utc::now().timestamp())
    };

    let init_recent = store
        .recent_window_stats(Some(init_rt.ts), 300)
        .unwrap_or_default();
    let (runtime_tx, _) = watch::channel(RuntimeEnvelope {
        ts: init_rt.ts,
        version: store.version(),
        live_runtime: init_rt,
        recent: init_recent,
    });
    let (delta_tx, _) = broadcast::channel::<DeltaData>(256);
    let (shutdown_tx, _) = watch::channel::<bool>(false);

    // Optional embedded OpenAI-compatible proxy (single or hybrid multi-upstream)
    let mut proxy_listener: Option<TcpListener> = None;
    let mut proxy_url: Option<String> = None;
    if cfg.proxy.enabled && cfg.proxy.has_upstreams() && !demo {
        validate_proxy_bind_safety_with_auth(&cfg.proxy, &resolved_auth)?;
        let p_addr: SocketAddr = format!("{}:{}", cfg.proxy.host, cfg.proxy.port)
            .parse()
            .map_err(|e| format!("invalid proxy bind address: {e}"))?;
        let listener = TcpListener::bind(p_addr)
            .await
            .map_err(|e| format!("failed binding proxy on {p_addr}: {e}"))?;
        let actual = listener
            .local_addr()
            .map_err(|e| format!("proxy local_addr: {e}"))?;
        proxy_url = Some(format!("http://{}:{}", cfg.proxy.host, actual.port()));
        proxy_listener = Some(listener);
    }

    let hw_prober = coordinator
        .as_ref()
        .map(|c| c.hardware_prober())
        .unwrap_or_else(|| Arc::new(HardwareProber::new(&cfg.hardware)));
    let bench = Arc::new(BenchCoordinator::new(
        store.clone(),
        coordinator.clone(),
        hw_prober,
        BenchPolicy {
            allowed_targets: cfg.bench.allowed_targets.clone(),
            max_run_duration_s: cfg.bench.max_run_duration_s,
            demo,
        },
    ));

    let state = AppState {
        store: store.clone(),
        bench,
        bench_config: cfg.bench.clone(),
        mcp_config: cfg.mcp.clone(),
        otlp_config: cfg.otlp.clone(),
        auth: resolved_auth.clone(),
        otlp_ingested: Arc::new(AtomicUsize::new(0)),
        runtime_tx: runtime_tx.clone(),
        delta_tx: delta_tx.clone(),
        shutdown_tx: shutdown_tx.clone(),
        sse_clients: Arc::new(AtomicUsize::new(0)),
        max_sse_clients: cfg.max_sse_clients,
        demo,
        loopback_only: is_loopback_host(&cfg.host),
        proxy_url: proxy_url.clone(),
        diagnostics: Arc::new(Mutex::new(Diagnostics::default())),
    };

    if let Some(p_listener) = proxy_listener {
        let st_cb = state.clone();
        let mut p_shutdown = shutdown_tx.subscribe();
        let proxy_router = build_proxy_router_with_auth(
            &cfg.proxy,
            resolved_auth.clone(),
            Arc::new(move |rec| {
                st_cb.ingest_live_record(rec);
            }),
        )?;
        tokio::spawn(async move {
            let sig = async move {
                while !*p_shutdown.borrow() {
                    if p_shutdown.changed().await.is_err() {
                        break;
                    }
                }
            };
            if let Err(e) = axum::serve(p_listener, proxy_router)
                .with_graceful_shutdown(sig)
                .await
            {
                eprintln!("ghnt proxy error: {e}");
            }
        });
    }

    // Background async watcher (JSONL polling + runtime/hardware probing + 10s hw_samples persistence)
    let w_state = state.clone();
    let w_coordinator = coordinator.clone();
    let mut w_shutdown = shutdown_tx.subscribe();
    let poll_dur = Duration::from_secs_f64(cfg.poll_interval.max(0.2));
    let probe_cadence = Duration::from_secs_f64(cfg.poll_interval.clamp(1.0, 1.5));
    tokio::spawn(async move {
        let mut last_probe = Instant::now() - probe_cadence;
        let mut last_hw_save = Instant::now() - Duration::from_secs(10);
        let mut last_err_log = Instant::now() - Duration::from_secs(60);

        loop {
            if *w_shutdown.borrow() {
                break;
            }
            let mut changed = false;
            if !demo {
                let st = w_state.store.clone();
                match tokio::task::spawn_blocking(move || st.poll_changes()).await {
                    Ok(Ok(Some(delta))) => {
                        changed = true;
                        let _ = w_state.delta_tx.send(delta);
                    }
                    Ok(Ok(None)) => {}
                    Ok(Err(e)) => {
                        w_state.record_ingest_error(e.clone());
                        if last_err_log.elapsed() >= Duration::from_secs(30) {
                            eprintln!("ghnt warn [ingest]: {e}");
                            last_err_log = Instant::now();
                        }
                    }
                    Err(e) => w_state.record_ingest_error(e.to_string()),
                }
            }

            if last_probe.elapsed() >= probe_cadence {
                last_probe = Instant::now();
                if let Some(ref mut eng) = demo_engine {
                    let (rt, rec) = eng.tick();
                    if let Some(r) = rec {
                        if let Ok(Some(delta)) = w_state.store.insert_record(&r) {
                            let _ = w_state.delta_tx.send(delta);
                        }
                    }
                    let recent = w_state
                        .store
                        .recent_window_stats(Some(rt.ts), 300)
                        .unwrap_or_default();
                    w_state.runtime_tx.send_replace(RuntimeEnvelope {
                        ts: rt.ts,
                        version: w_state.store.version(),
                        live_runtime: rt,
                        recent,
                    });
                } else if let Some(ref coord) = w_coordinator {
                    let rt = coord.probe().await;
                    for (name, st) in &rt.adapters {
                        if let Some(ref err) = st.error {
                            w_state.record_probe_error(format!("{name}: {err}"));
                        }
                    }
                    if last_hw_save.elapsed() >= Duration::from_secs(10) {
                        if let Some(ref hw) = rt.hardware {
                            let _ = w_state.store.insert_hw_sample(rt.ts, hw);
                            last_hw_save = Instant::now();
                        }
                    }
                    let recent = w_state
                        .store
                        .recent_window_stats(Some(rt.ts), 300)
                        .unwrap_or_default();
                    w_state.runtime_tx.send_replace(RuntimeEnvelope {
                        ts: rt.ts,
                        version: w_state.store.version(),
                        live_runtime: rt,
                        recent,
                    });
                }
            } else if changed {
                let now_ts = Utc::now().timestamp();
                let mut cur = w_state.runtime_tx.borrow().clone();
                cur.ts = now_ts;
                cur.version = w_state.store.version();
                if let Ok(recent) = w_state.store.recent_window_stats(Some(now_ts), 300) {
                    cur.recent = recent;
                }
                w_state.runtime_tx.send_replace(cur);
            }

            tokio::select! {
                _ = tokio::time::sleep(poll_dur) => {}
                _ = w_shutdown.changed() => {
                    if *w_shutdown.borrow() {
                        break;
                    }
                }
            }
        }
    });

    let bind_addr: SocketAddr = format!("{}:{}", cfg.host, cfg.port)
        .parse()
        .map_err(|e| format!("invalid bind address {}:{}: {e}", cfg.host, cfg.port))?;
    let listener = TcpListener::bind(bind_addr)
        .await
        .map_err(|e| format!("failed binding dashboard on {bind_addr}: {e}"))?;
    let actual_port = listener.local_addr().map_err(|e| e.to_string())?.port();

    let mode_lbl = if demo { "demo" } else { "live" };
    println!(
        "GHNT ({mode_lbl}, rust): http://{}:{actual_port}  (db: {})",
        cfg.host,
        store.db_path_display()
    );
    if let Some(ref coord) = coordinator {
        let discovered = coord.adapter_summary();
        if !discovered.is_empty() {
            let list: Vec<String> = discovered
                .into_iter()
                .map(|(n, k)| format!("{n}({k})"))
                .collect();
            println!("GHNT runtimes: {}", list.join(", "));
        }
    }
    if let Some(ref pu) = proxy_url {
        if cfg.proxy.routes.is_empty() {
            println!("GHNT proxy:    {pu}/v1  ->  {}", cfg.proxy.upstream);
        } else {
            let route_list: Vec<String> = cfg
                .proxy
                .routes
                .iter()
                .map(|r| format!("{}={}", r.name, r.upstream))
                .collect();
            println!("GHNT proxy:    {pu}/v1  ->  {}", route_list.join(", "));
        }
    }
    if resolved_auth.is_enabled() {
        println!(
            "GHNT auth:     {} (proxy_auth={}, public_health={})",
            resolved_auth.mode_summary(),
            resolved_auth.protect_proxy,
            resolved_auth.public_health
        );
    }
    if cfg.otlp.enabled && (state.loopback_only || cfg.otlp.allow_lan) {
        println!(
            "GHNT otlp:     http://{}:{actual_port}/v1/{{traces,logs}}  (JSON + Protobuf)",
            cfg.host
        );
    }
    if cfg.mcp.enabled && (state.loopback_only || cfg.mcp.allow_lan) {
        let mcp_mode = if cfg.mcp.allow_bench && state.bench_capabilities().can_run {
            "allow-bench"
        } else {
            "read-only"
        };
        println!(
            "GHNT mcp:      http://{}:{actual_port}/mcp  ({mcp_mode})",
            cfg.host
        );
    }
    println!("Press Ctrl+C to stop.");

    let app = build_app_router(state);
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal(shutdown_tx))
        .await
        .map_err(|e| format!("server error: {e}"))?;
    Ok(())
}

async fn shutdown_signal(shutdown_tx: watch::Sender<bool>) {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sig.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }

    // Close all active SSE streams and background loops immediately so axum graceful shutdown completes cleanly.
    let _ = shutdown_tx.send(true);

    // Safety net: if any client connection still stalls shutdown past 2s (or user hits Ctrl+C again), force exit.
    tokio::spawn(async {
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(2)) => {}
            _ = tokio::signal::ctrl_c() => {}
        }
        std::process::exit(0);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    fn make_test_state(
        store: Arc<UsageStore>,
        loopback_only: bool,
        bench_config: BenchConfig,
        demo: bool,
    ) -> (AppState, watch::Sender<bool>) {
        let (rt_tx, _) = watch::channel(RuntimeEnvelope {
            ts: Utc::now().timestamp(),
            version: store.version(),
            live_runtime: LiveRuntime::empty(Utc::now().timestamp()),
            recent: RecentWindowStats::default(),
        });
        let (delta_tx, _) = broadcast::channel(32);
        let (shutdown_tx, _) = watch::channel(false);
        let hw = Arc::new(HardwareProber::new(&crate::config::HardwareConfig {
            enabled: false,
            nvidia_smi: false,
            host_proc: false,
        }));
        let bench = Arc::new(BenchCoordinator::new(
            store.clone(),
            None,
            hw,
            BenchPolicy {
                allowed_targets: bench_config.allowed_targets.clone(),
                max_run_duration_s: bench_config.max_run_duration_s,
                demo,
            },
        ));
        let state = AppState {
            store,
            bench,
            bench_config,
            mcp_config: McpConfig::default(),
            otlp_config: OtlpConfig::default(),
            auth: ResolvedAuth::default(),
            otlp_ingested: Arc::new(AtomicUsize::new(0)),
            runtime_tx: rt_tx,
            delta_tx,
            shutdown_tx: shutdown_tx.clone(),
            sse_clients: Arc::new(AtomicUsize::new(0)),
            max_sse_clients: 4,
            demo,
            loopback_only,
            proxy_url: None,
            diagnostics: Arc::new(Mutex::new(Diagnostics::default())),
        };
        (state, shutdown_tx)
    }

    #[tokio::test]
    async fn server_serves_csp_health_and_v2_summary_endpoints() {
        let cfg = crate::demo::demo_config("127.0.0.1".into(), 0, 1.0);
        let store = Arc::new(UsageStore::open(&cfg, true).unwrap());
        seed_demo_store(&store, 50, 24, 99).unwrap();
        let (state, _) = make_test_state(store, true, BenchConfig::default(), true);
        let app = build_app_router(state);

        // GET /
        let resp = app
            .clone()
            .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let csp = resp
            .headers()
            .get(header::CONTENT_SECURITY_POLICY)
            .unwrap()
            .to_str()
            .unwrap();
        assert!(csp.contains("default-src 'none'"));
        assert!(csp.contains("script-src 'self'"));
        assert!(!csp.contains("script-src 'unsafe-inline'"));
        let html = String::from_utf8(
            resp.into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .to_vec(),
        )
        .unwrap();
        assert!(!html.contains("__USAGE_"));
        assert!(html.contains("GHNT"));
        assert!(!html.contains("http://") && !html.contains("https://"));

        // Verify hashed /assets/* caching + 304 Not Modified via ETag
        let asset_url = html
            .split('"')
            .find(|s| s.starts_with("/assets/ghnt-") && s.ends_with(".js"))
            .expect("live HTML must reference hashed JS bundle");
        let a_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(asset_url)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(a_resp.status(), StatusCode::OK);
        let etag = a_resp
            .headers()
            .get(header::ETAG)
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();
        let a_304 = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(asset_url)
                    .header(header::IF_NONE_MATCH, etag)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(a_304.status(), StatusCode::NOT_MODIFIED);

        // GET /health
        let h_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/health")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let h_json: serde_json::Value =
            serde_json::from_slice(&h_resp.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(h_json["ok"], true);
        assert_eq!(h_json["runtime_backend"], "rust");
        assert_eq!(h_json["records"], 50);

        // GET /api/summary & /api/breakdown?group_by=session & /api/requests
        let s_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/summary?range=24h")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(s_resp.status(), StatusCode::OK);
        let s_json: serde_json::Value =
            serde_json::from_slice(&s_resp.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert!(s_json["current"]["reqs"].as_i64().unwrap() > 0);
        assert!(s_json["current"]["ttfa_measured_count"].as_u64().unwrap() > 0);

        let b_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/breakdown?range=all&group_by=session")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let b_json: serde_json::Value =
            serde_json::from_slice(&b_resp.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert!(!b_json.as_array().unwrap().is_empty());

        let r_resp = app
            .oneshot(
                Request::builder()
                    .uri("/api/requests?range=all&page=1&limit=10")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let r_json: serde_json::Value =
            serde_json::from_slice(&r_resp.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(r_json["total"], 50);
        assert_eq!(r_json["items"].as_array().unwrap().len(), 10);
    }

    #[tokio::test]
    async fn server_blocks_asset_html_traversal_and_dns_rebinding() {
        let cfg = crate::demo::demo_config("127.0.0.1".into(), 0, 1.0);
        let store = Arc::new(UsageStore::open(&cfg, true).unwrap());
        let (state, _) = make_test_state(store, true, BenchConfig::default(), true);
        let app = build_app_router(state);

        // /assets/index.html and traversal paths must return 404
        for uri in ["/assets/index.html", "/assets/../export/index.html"] {
            let resp = app
                .clone()
                .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::NOT_FOUND, "uri {uri}");
        }

        // Non-loopback Host header rejected with 403
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/health")
                    .header(header::HOST, "evil.example:8963")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);

        // Cross-site browser request rejected with 403
        let resp = app
            .oneshot(
                Request::builder()
                    .uri("/api/summary")
                    .header(header::HOST, "127.0.0.1:8963")
                    .header("sec-fetch-site", "cross-site")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);

        // Non-loopback proxy with auto-injected API key must be refused
        let unsafe_proxy = crate::config::ProxyConfig {
            enabled: true,
            host: "0.0.0.0".into(),
            upstream: "https://api.example.com".into(),
            upstream_api_key_env: "OPENAI_API_KEY".into(),
            ..Default::default()
        };
        assert!(validate_proxy_bind_safety(&unsafe_proxy).is_err());
    }

    #[tokio::test]
    async fn sse_stream_closes_immediately_on_shutdown_signal() {
        let cfg = crate::demo::demo_config("127.0.0.1".into(), 0, 1.0);
        let store = Arc::new(UsageStore::open(&cfg, true).unwrap());
        let (state, shutdown_tx) = make_test_state(store, true, BenchConfig::default(), true);
        let app = build_app_router(state.clone());

        let resp = app
            .oneshot(
                Request::builder()
                    .uri("/events")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(state.sse_clients.load(Ordering::Relaxed), 1);

        // Let the spawned stream emit its initial runtime event, then trigger shutdown.
        tokio::time::sleep(Duration::from_millis(20)).await;
        let _ = shutdown_tx.send(true);
        let collected = tokio::time::timeout(Duration::from_secs(2), resp.into_body().collect())
            .await
            .expect("SSE stream must close promptly on shutdown")
            .unwrap()
            .to_bytes();
        assert!(!collected.is_empty());
        // Wait briefly for dropped guard task to decrement sse_clients to 0
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(state.sse_clients.load(Ordering::Relaxed), 0);
    }

    #[tokio::test]
    async fn bench_api_enforces_non_loopback_403_read_only_and_happy_paths() {
        let cfg = crate::demo::demo_config("127.0.0.1".into(), 0, 1.0);
        let store = Arc::new(UsageStore::open(&cfg, true).unwrap());
        seed_demo_store(&store, 10, 24, 99).unwrap();

        // 1. Non-loopback bind must block POST /api/bench/run and DELETE with 403 by default
        let (lan_state, _) = make_test_state(store.clone(), false, BenchConfig::default(), true);
        let lan_app = build_app_router(lan_state);
        let r_lan = lan_app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/bench/run")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(r#"{"suite_id":"quick"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_lan.status(), StatusCode::FORBIDDEN);

        let r_del_lan = lan_app
            .oneshot(
                Request::builder()
                    .method("DELETE")
                    .uri("/api/bench/runs/demo-bench-01")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_del_lan.status(), StatusCode::FORBIDDEN);

        // 2. Read-only mode blocks mutations even on loopback
        let ro_cfg = BenchConfig {
            read_only: true,
            ..Default::default()
        };
        let (ro_state, _) = make_test_state(store.clone(), true, ro_cfg, true);
        let ro_app = build_app_router(ro_state);
        let r_ro = ro_app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/bench/run")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(r#"{"suite_id":"quick"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_ro.status(), StatusCode::FORBIDDEN);

        // 3. Loopback happy paths + bad Content-Type rejection
        let store_ref = store.clone();
        let (state, _) = make_test_state(store, true, BenchConfig::default(), true);
        let app = build_app_router(state);

        // Wrong Content-Type rejected (CSRF protection)
        let r_ct = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/bench/run")
                    .header(header::CONTENT_TYPE, "text/plain")
                    .body(Body::from(r#"{"suite_id":"quick"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_ct.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);

        // GET /api/bench/suites
        let r_suites = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/bench/suites")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_suites.status(), StatusCode::OK);
        let j_suites: serde_json::Value =
            serde_json::from_slice(&r_suites.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(j_suites["suites"].as_array().unwrap().len(), 5);
        assert_eq!(j_suites["capabilities"]["can_run"], true);

        // GET /api/bench/compare?ids=demo-bench-01,demo-bench-02
        let r_cmp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/bench/compare?ids=demo-bench-01,demo-bench-02")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_cmp.status(), StatusCode::OK);
        let j_cmp: serde_json::Value =
            serde_json::from_slice(&r_cmp.into_body().collect().await.unwrap().to_bytes()).unwrap();
        assert_eq!(j_cmp["runs"].as_array().unwrap().len(), 2);

        // POST /api/bench/capture-session -> 422 on untimed session, 201 on timed session
        let untimed_rec = RequestRecord {
            ts: Utc::now().timestamp(),
            source: "agent:vibe".into(),
            model: "mistral-5-nano-mxfp4".into(),
            client: "vibe".into(),
            engine: "native".into(),
            via: "agent".into(),
            status: 200,
            input_tokens: 4200,
            output_tokens: 180,
            cached_tokens: 3000,
            reasoning_tokens: 0,
            duration_ms: None,
            ttft_ms: None,
            ttfa_ms: None,
            decode_x10: None,
            finish: "stop".into(),
            trace_id: "srv-untimed".into(),
            session_key: "srv-untimed-sess".into(),
            raw_ts: "srv-untimed".into(),
        };
        let timed_rec = RequestRecord {
            ts: Utc::now().timestamp(),
            source: "proxy".into(),
            model: "mistral-5-nano-mxfp4".into(),
            client: "opencode".into(),
            engine: "basalt".into(),
            via: "proxy".into(),
            status: 200,
            input_tokens: 6400,
            output_tokens: 240,
            cached_tokens: 5200,
            reasoning_tokens: 80,
            duration_ms: Some(2900),
            ttft_ms: Some(240),
            ttfa_ms: Some(980),
            decode_x10: Some(890),
            finish: "stop".into(),
            trace_id: "srv-timed".into(),
            session_key: "srv-timed-sess".into(),
            raw_ts: "srv-timed".into(),
        };
        store_ref.insert_many(&[untimed_rec, timed_rec]).unwrap();

        let r_un = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/bench/capture-session")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(r#"{"session_key":"srv-untimed-sess"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_un.status(), StatusCode::UNPROCESSABLE_ENTITY);

        let r_cap = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/bench/capture-session")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        r#"{"session_key":"srv-timed-sess","quant":"MXFP4"}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_cap.status(), StatusCode::CREATED);
        let j_cap: serde_json::Value =
            serde_json::from_slice(&r_cap.into_body().collect().await.unwrap().to_bytes()).unwrap();
        assert_eq!(j_cap["suite_id"], "harness-session");
        assert_eq!(j_cap["harness"], "opencode");

        // GET /api/bench/leaderboard
        let r_lb = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/bench/leaderboard?suite_id=standard&metric=tg_tps")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_lb.status(), StatusCode::OK);
        let j_lb: serde_json::Value =
            serde_json::from_slice(&r_lb.into_body().collect().await.unwrap().to_bytes()).unwrap();
        assert!(j_lb["items"].as_array().unwrap().len() >= 3);

        // GET /api/bench/runs/{id}?format=markdown
        let r_md = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/bench/runs/demo-bench-02?format=markdown")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_md.status(), StatusCode::OK);
        let md_text = String::from_utf8(
            r_md.into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .to_vec(),
        )
        .unwrap();
        assert!(md_text.contains("**mistral-5-nano-mxfp4**"));
        assert!(!md_text.contains('·'));

        // POST /api/bench/import -> 201 on fresh portable JSON, 200 dedup on repeat, 400 on bad data, 413 on >2MiB
        let imp_payload = serde_json::json!({
            "schema_version": "ghnt_bench_v1",
            "ts": 1798286400,
            "suite_id": "standard",
            "model": "community-qwen3-32b",
            "quant": "Q4_K_M",
            "engine": "llamacpp",
            "hardware": {
                "label": "RTX 4090 24GB",
                "gpus": [{"name": "NVIDIA GeForce RTX 4090", "vram_bytes": 25769803776_i64}]
            },
            "notes": "community share http://192.168.1.9:8080",
            "points": [{
                "seq": 0, "label": "pp512", "target_depth": 512, "prompt_depth": 512,
                "gen_tokens": 256, "cold_vs_warm": "cold", "reps": 3,
                "pp_tps": 2100.0, "tg_tps": 82.4, "ttft_ms": 245
            }]
        })
        .to_string();

        let r_imp1 = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/bench/import")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(imp_payload.clone()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_imp1.status(), StatusCode::CREATED);
        let imp1_body: serde_json::Value =
            serde_json::from_slice(&r_imp1.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(imp1_body["imported"].as_array().unwrap().len(), 1);
        assert_eq!(imp1_body["skipped_duplicates"], 0);
        assert_eq!(imp1_body["imported"][0]["source"], "imported_json");
        assert!(!imp1_body["imported"][0]["notes"]
            .as_str()
            .unwrap()
            .contains("192.168.1.9"));

        // Duplicate import -> skipped cleanly with 200 OK
        let r_imp_dup = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/bench/import")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(imp_payload))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_imp_dup.status(), StatusCode::OK);
        let imp_dup_body: serde_json::Value =
            serde_json::from_slice(&r_imp_dup.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(imp_dup_body["imported"].as_array().unwrap().len(), 0);
        assert_eq!(imp_dup_body["skipped_duplicates"], 1);

        // Oversized (>2 MiB) -> 413 Payload Too Large
        let big = vec![b' '; MAX_IMPORT_BYTES + 32];
        let r_big = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/bench/import")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(big))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_big.status(), StatusCode::PAYLOAD_TOO_LARGE);

        // Leaderboard excludes imported by default and includes with include_imported=true
        let r_lb_local = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/bench/leaderboard?suite_id=standard&hardware=all")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let lb_local_json: serde_json::Value =
            serde_json::from_slice(&r_lb_local.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(lb_local_json["facets"]["imported_runs"], 1);
        assert!(!lb_local_json["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|it| it["run"]["model"] == "community-qwen3-32b"));

        let r_lb_imp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/bench/leaderboard?suite_id=standard&hardware=all&include_imported=true")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let lb_imp_json: serde_json::Value =
            serde_json::from_slice(&r_lb_imp.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert!(lb_imp_json["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|it| it["run"]["model"] == "community-qwen3-32b"));

        // DELETE /api/bench/runs/{id}
        let r_del = app
            .oneshot(
                Request::builder()
                    .method("DELETE")
                    .uri("/api/bench/runs/demo-bench-06")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_del.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn mcp_http_endpoint_enforces_loopback_policy_and_serves_jsonrpc() {
        let cfg = crate::demo::demo_config("127.0.0.1".into(), 0, 1.0);
        let store = Arc::new(UsageStore::open(&cfg, true).unwrap());
        seed_demo_store(&store, 40, 24, 99).unwrap();

        // 1. Default loopback state: POST /mcp works in read-only mode
        let (state, _) = make_test_state(store.clone(), true, BenchConfig::default(), true);
        let app = build_app_router(state);

        let r_init = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/mcp")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_init.status(), StatusCode::OK);
        let j_init: serde_json::Value =
            serde_json::from_slice(&r_init.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(j_init["result"]["serverInfo"]["name"], "ghnt");

        // Notification returns 202 Accepted
        let r_notif = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/mcp")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_notif.status(), StatusCode::ACCEPTED);

        // Tool call over HTTP returns real summary data
        let r_call = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/mcp")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"ghnt_usage_summary","arguments":{"range":"24h"}}}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_call.status(), StatusCode::OK);
        let j_call: serde_json::Value =
            serde_json::from_slice(&r_call.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(j_call["result"]["isError"], false);

        // Wrong Content-Type rejected with 415
        let r_ct = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/mcp")
                    .header(header::CONTENT_TYPE, "text/plain")
                    .body(Body::from(r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_ct.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);

        // GET /mcp returns 405 Method Not Allowed
        let r_get = app
            .oneshot(Request::builder().uri("/mcp").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(r_get.status(), StatusCode::METHOD_NOT_ALLOWED);

        // 2. Non-loopback bind blocks /mcp with 403 unless allow_lan is set
        let (lan_state, _) = make_test_state(store.clone(), false, BenchConfig::default(), true);
        let lan_app = build_app_router(lan_state);
        let r_lan = lan_app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/mcp")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_lan.status(), StatusCode::FORBIDDEN);

        // 3. Disabled MCP (--no-mcp) returns 404
        let (mut dis_state, _) = make_test_state(store.clone(), true, BenchConfig::default(), true);
        dis_state.mcp_config.enabled = false;
        let dis_app = build_app_router(dis_state);
        let r_dis = dis_app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/mcp")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_dis.status(), StatusCode::NOT_FOUND);

        // 4. --read-only prevents MCP bench actions even if mcp.allow_bench = true
        let ro_bench = BenchConfig {
            read_only: true,
            ..Default::default()
        };
        let (mut ro_state, _) = make_test_state(store, true, ro_bench, true);
        ro_state.mcp_config.allow_bench = true;
        let ro_app = build_app_router(ro_state);
        let r_list = ro_app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/mcp")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        r#"{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        let j_list: serde_json::Value =
            serde_json::from_slice(&r_list.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        let names: Vec<&str> = j_list["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        assert!(!names.contains(&"ghnt_bench_action"));
    }

    #[tokio::test]
    async fn otlp_http_endpoints_ingest_traces_and_logs_and_enforce_loopback_policy() {
        let cfg = crate::demo::demo_config("127.0.0.1".into(), 0, 1.0);
        let store = Arc::new(UsageStore::open(&cfg, true).unwrap());
        let (state, _) = make_test_state(store.clone(), true, BenchConfig::default(), false);
        let app = build_app_router(state.clone());

        // 1. POST /v1/traces (JSON) ingests LLM span and drops prompt content
        let trace_body = serde_json::json!({
            "resourceSpans": [{
                "resource": {
                    "attributes": [{"key": "service.name", "value": {"stringValue": "langchain-app"}}]
                },
                "scopeSpans": [{
                    "spans": [{
                        "traceId": "abcdef0123456789abcdef0123456789",
                        "spanId": "1122334455667788",
                        "name": "chat qwen3-32b",
                        "startTimeUnixNano": "1766000000000000000",
                        "endTimeUnixNano": "1766000001500000000",
                        "attributes": [
                            {"key": "gen_ai.provider.name", "value": {"stringValue": "vllm"}},
                            {"key": "gen_ai.request.model", "value": {"stringValue": "qwen3-32b"}},
                            {"key": "gen_ai.usage.input_tokens", "value": {"intValue": "2048"}},
                            {"key": "gen_ai.usage.output_tokens", "value": {"intValue": "128"}},
                            {"key": "gen_ai.prompt", "value": {"stringValue": "NEVER_PERSIST_OTLP_PROMPT"}}
                        ]
                    }]
                }]
            }]
        })
        .to_string();

        let r_tr = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/traces")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(trace_body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_tr.status(), StatusCode::OK);
        assert_eq!(store.total_records(), 1);
        assert_eq!(state.otlp_ingested.load(Ordering::Relaxed), 1);

        // 2. POST /v1/logs (Claude Code OTel api_request)
        let log_body = serde_json::json!({
            "resourceLogs": [{
                "resource": {
                    "attributes": [{"key": "service.name", "value": {"stringValue": "claude-code"}}]
                },
                "scopeLogs": [{
                    "logRecords": [{
                        "timeUnixNano": "1766000010000000000",
                        "eventName": "claude_code.api_request",
                        "body": {"stringValue": "NEVER_PERSIST_OTLP_LOG_BODY"},
                        "attributes": [
                            {"key": "model", "value": {"stringValue": "claude-sonnet-4-5"}},
                            {"key": "input_tokens", "value": {"intValue": "200"}},
                            {"key": "cache_read_tokens", "value": {"intValue": "1800"}},
                            {"key": "output_tokens", "value": {"intValue": "90"}},
                            {"key": "duration_ms", "value": {"intValue": "1400"}},
                            {"key": "session.id", "value": {"stringValue": "cc-otlp-1"}}
                        ]
                    }]
                }]
            }]
        })
        .to_string();

        let r_lg = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/logs")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(log_body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_lg.status(), StatusCode::OK);
        assert_eq!(store.total_records(), 2);

        // Unsupported media type rejected with 415
        let r_415 = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/traces")
                    .header(header::CONTENT_TYPE, "text/plain")
                    .body(Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_415.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);

        // Non-loopback bind blocks OTLP unless allow_lan is set
        let (lan_state, _) = make_test_state(store.clone(), false, BenchConfig::default(), false);
        let lan_app = build_app_router(lan_state);
        let r_lan = lan_app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/traces")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_lan.status(), StatusCode::FORBIDDEN);

        // Disabled OTLP (--no-otlp) returns 404
        let (mut dis_state, _) = make_test_state(store, true, BenchConfig::default(), false);
        dis_state.otlp_config.enabled = false;
        let dis_app = build_app_router(dis_state);
        let r_dis = dis_app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/logs")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_dis.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn lan_auth_protects_dashboard_api_otlp_and_supports_public_health() {
        use base64::Engine as _;

        let cfg = crate::demo::demo_config("0.0.0.0".into(), 0, 1.0);
        let store = Arc::new(UsageStore::open(&cfg, true).unwrap());
        let (mut state, _) = make_test_state(store, false, BenchConfig::default(), false);
        state.otlp_config.allow_lan = true;
        state.auth =
            ResolvedAuth::from_raw_for_test(Some("lan-tok-42"), Some("ops:homelab"), true, true);
        let app = build_app_router(state);

        // Unauthenticated /api/summary -> 401 with WWW-Authenticate: Basic
        let r_unauth = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/summary")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_unauth.status(), StatusCode::UNAUTHORIZED);
        assert!(r_unauth
            .headers()
            .get(header::WWW_AUTHENTICATE)
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("Basic "));

        // Unauthenticated /health with public_health=true returns minimal {"ok": true}
        let r_pub_h = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/health")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_pub_h.status(), StatusCode::OK);
        let j_pub_h: serde_json::Value =
            serde_json::from_slice(&r_pub_h.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(j_pub_h, serde_json::json!({ "ok": true }));

        // Authenticated Bearer /health returns full diagnostics
        let r_auth_h = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/health")
                    .header(header::AUTHORIZATION, "Bearer lan-tok-42")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_auth_h.status(), StatusCode::OK);
        let j_auth_h: serde_json::Value =
            serde_json::from_slice(&r_auth_h.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(j_auth_h["auth_enabled"], true);
        assert_eq!(j_auth_h["auth_mode"], "bearer+basic");

        // Authenticated Basic /api/summary succeeds
        let b64 = base64::engine::general_purpose::STANDARD.encode("ops:homelab");
        let r_basic = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/summary")
                    .header(header::AUTHORIZATION, format!("Basic {b64}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_basic.status(), StatusCode::OK);

        // Unauthenticated POST /v1/traces rejected with 401; Bearer accepted
        let r_otlp_unauth = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/traces")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_otlp_unauth.status(), StatusCode::UNAUTHORIZED);

        let r_otlp_ok = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/traces")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::AUTHORIZATION, "Bearer lan-tok-42")
                    .body(Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_otlp_ok.status(), StatusCode::OK);

        // Non-loopback hybrid route with api_key_env refused without auth, allowed with auth
        let route_proxy = crate::config::ProxyConfig {
            enabled: true,
            host: "0.0.0.0".into(),
            routes: vec![crate::config::ProxyRouteConfig {
                name: "cloud".into(),
                upstream: "https://api.anthropic.com".into(),
                api_key_env: "ANTHROPIC_API_KEY".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        assert!(validate_proxy_bind_safety(&route_proxy).is_err());
        let ok_auth = ResolvedAuth::from_raw_for_test(Some("lan-tok"), None, true, false);
        assert!(validate_proxy_bind_safety_with_auth(&route_proxy, &ok_auth).is_ok());
    }

    #[tokio::test]
    async fn pricing_endpoints_support_catalog_search_mapping_and_guards() {
        let mut cfg = crate::demo::demo_config("127.0.0.1".into(), 0, 1.0);
        cfg.sources.clear();
        let store = Arc::new(UsageStore::open(&cfg, true).unwrap());
        store
            .insert_record(&RequestRecord {
                ts: Utc::now().timestamp(),
                source: "proxy".into(),
                model: "my-unmapped-finetune-q4".into(),
                client: "opencode".into(),
                engine: "llamacpp".into(),
                via: "proxy".into(),
                status: 200,
                input_tokens: 1000,
                output_tokens: 200,
                cached_tokens: 0,
                reasoning_tokens: 0,
                duration_ms: Some(1200),
                ttft_ms: Some(150),
                ttfa_ms: Some(150),
                decode_x10: Some(500),
                finish: "stop".into(),
                trace_id: "pricing-trace-1".into(),
                session_key: String::new(),
                raw_ts: String::new(),
            })
            .unwrap();

        let (state, _) = make_test_state(store.clone(), true, BenchConfig::default(), false);
        let app = build_app_router(state);

        // 1. GET /api/prices shows unmapped observed model + enabled capabilities
        let r_get = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/prices")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_get.status(), StatusCode::OK);
        let j_get: serde_json::Value =
            serde_json::from_slice(&r_get.into_body().collect().await.unwrap().to_bytes()).unwrap();
        assert_eq!(j_get["can_edit"], true);
        assert_eq!(j_get["can_sync"], true);
        assert_eq!(j_get["models"][0]["model"], "my-unmapped-finetune-q4");
        assert_eq!(j_get["models"][0]["match_source"], "unmapped");
        let v0 = j_get["version"].as_u64().unwrap();

        // 2. GET /api/prices/catalog searches offline bundled catalog
        let r_cat = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/prices/catalog?q=qwen&limit=10")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_cat.status(), StatusCode::OK);
        let j_cat: serde_json::Value =
            serde_json::from_slice(&r_cat.into_body().collect().await.unwrap().to_bytes()).unwrap();
        assert_eq!(j_cat["source"], "bundled");
        assert!(j_cat["total"].as_u64().unwrap() > 0);
        let first_id = j_cat["items"][0]["id"].as_str().unwrap().to_string();

        // 3. PUT /api/prices/mappings rejects non-JSON Content-Type and negative rates
        let r_bad_ct = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/prices/mappings")
                    .body(Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_bad_ct.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);

        let r_bad_rate = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/prices/mappings")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "model": "my-unmapped-finetune-q4",
                            "in": -1.0,
                            "out": 2.0
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_bad_rate.status(), StatusCode::BAD_REQUEST);

        // 4. PUT /api/prices/mappings with catalog alias links & bumps version
        let r_put = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/prices/mappings")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "model": "my-unmapped-finetune-q4",
                            "alias_key": first_id,
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_put.status(), StatusCode::OK);
        let j_put: serde_json::Value =
            serde_json::from_slice(&r_put.into_body().collect().await.unwrap().to_bytes()).unwrap();
        assert!(j_put["version"].as_u64().unwrap() > v0);
        assert_eq!(j_put["models"][0]["match_source"], "override");
        assert_eq!(j_put["models"][0]["has_override"], true);
        assert_eq!(j_put["models"][0]["alias_key"], first_id);

        // 5. DELETE /api/prices/mappings resets override and returns updated pricing payload
        let r_del = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("DELETE")
                    .uri("/api/prices/mappings?model=my-unmapped-finetune-q4")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_del.status(), StatusCode::OK);
        let del_json: serde_json::Value =
            serde_json::from_slice(&r_del.into_body().collect().await.unwrap().to_bytes()).unwrap();
        assert_eq!(del_json["deleted"], true);
        assert_eq!(del_json["pricing"]["models"][0]["match_source"], "unmapped");
        assert_eq!(del_json["pricing"]["models"][0]["has_override"], false);

        // 6. Read-only mode blocks pricing mutations (403)
        let ro_cfg = BenchConfig {
            read_only: true,
            ..Default::default()
        };
        let (ro_state, _) = make_test_state(store.clone(), true, ro_cfg, false);
        let ro_app = build_app_router(ro_state);
        let r_ro = ro_app
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/prices/mappings")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "model": "my-unmapped-finetune-q4",
                            "in": 0.2,
                            "out": 0.8
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_ro.status(), StatusCode::FORBIDDEN);

        // 7. Non-loopback LAN bind blocks pricing mutations unless allow_lan_bench is set
        let (lan_state, _) = make_test_state(store.clone(), false, BenchConfig::default(), false);
        let lan_app = build_app_router(lan_state);
        let r_lan = lan_app
            .oneshot(
                Request::builder()
                    .method("DELETE")
                    .uri("/api/prices/mappings?model=my-unmapped-finetune-q4")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_lan.status(), StatusCode::FORBIDDEN);

        // 8. Demo mode allows local mapping edits but forbids network catalog sync
        let (demo_state, _) = make_test_state(store, true, BenchConfig::default(), true);
        let demo_app = build_app_router(demo_state);
        let r_demo_sync = demo_app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/prices/sync")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(r#"{"source":"models.dev"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_demo_sync.status(), StatusCode::FORBIDDEN);
    }
}
