//! Zero-proxy, strictly read-only native coding-agent log scanners.
//!
//! Supported harnesses (verified against on-disk 2026 schemas):
//! - **Claude Code** (`~/.claude/projects/**/*.jsonl`)
//! - **OpenCode** (`~/.local/share/opencode/opencode.db`, both `session_message` and legacy `message`)
//! - **Codex CLI** (`~/.codex/sessions/**/*.jsonl`)
//! - **Mistral Vibe** (`~/.vibe/logs/session/unified/<uuid>/`)
//!
//! Privacy invariant: only numeric token counts, timing, model/provider labels, and
//! session/message IDs are extracted. Prompt text and model outputs are never read or stored.

use crate::config::expand_tilde;
use crate::jsonl::parse_timestamp;
use crate::models::RequestRecord;
use rusqlite::{Connection, OpenFlags};
use serde_json::Value;
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentKind {
    Claude,
    OpenCode,
    Codex,
    Vibe,
}

impl AgentKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::OpenCode => "opencode",
            Self::Codex => "codex",
            Self::Vibe => "vibe",
        }
    }

    pub fn from_str_opt(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "claude" | "claude-code" => Some(Self::Claude),
            "opencode" => Some(Self::OpenCode),
            "codex" => Some(Self::Codex),
            "vibe" | "mistral-vibe" => Some(Self::Vibe),
            _ => None,
        }
    }

    pub fn default_path(&self) -> PathBuf {
        match self {
            Self::Claude => expand_tilde("~/.claude/projects"),
            Self::OpenCode => {
                if let Ok(xdg) = std::env::var("XDG_DATA_HOME") {
                    if !xdg.trim().is_empty() {
                        return expand_tilde(xdg.trim())
                            .join("opencode")
                            .join("opencode.db");
                    }
                }
                expand_tilde("~/.local/share/opencode/opencode.db")
            }
            Self::Codex => expand_tilde("~/.codex/sessions"),
            Self::Vibe => expand_tilde("~/.vibe/logs/session/unified"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct AgentScanReport {
    pub agent: String,
    pub path: PathBuf,
    pub scanned_records: usize,
    pub inserted_records: usize,
    pub error: Option<String>,
}

pub fn discover_installed_agents() -> Vec<(AgentKind, PathBuf)> {
    let mut found = Vec::new();
    for kind in [
        AgentKind::Claude,
        AgentKind::OpenCode,
        AgentKind::Codex,
        AgentKind::Vibe,
    ] {
        let p = kind.default_path();
        if p.exists() {
            found.push((kind, p));
        }
    }
    found
}

pub fn scan_agent(kind: AgentKind, path: &Path) -> Result<Vec<RequestRecord>, String> {
    match kind {
        AgentKind::Claude => scan_claude_dir(path),
        AgentKind::OpenCode => scan_opencode_db(path),
        AgentKind::Codex => scan_codex_dir(path),
        AgentKind::Vibe => scan_vibe_dir(path),
    }
}

fn collect_files_with_ext(root: &Path, ext: &str, out: &mut Vec<PathBuf>) {
    if root.is_file() {
        if root.extension().and_then(|s| s.to_str()) == Some(ext) {
            out.push(root.to_path_buf());
        }
        return;
    }
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            collect_files_with_ext(&p, ext, out);
        } else if p.extension().and_then(|s| s.to_str()) == Some(ext) {
            out.push(p);
        }
    }
}

fn val_i64(v: Option<&Value>) -> i64 {
    v.and_then(|x| x.as_i64().or_else(|| x.as_f64().map(|f| f.round() as i64)))
        .unwrap_or(0)
        .max(0)
}

/// Scan Claude Code `~/.claude/projects/**/*.jsonl`.
///
/// Deduplicates streaming duplicate snapshots per `message.id` (keeping the final/max-output record).
pub fn scan_claude_dir(root: &Path) -> Result<Vec<RequestRecord>, String> {
    if !root.exists() {
        return Ok(Vec::new());
    }
    let mut files = Vec::new();
    collect_files_with_ext(root, "jsonl", &mut files);
    files.sort();

    let mut by_msg_id: HashMap<String, RequestRecord> = HashMap::new();
    let mut unnamed: Vec<RequestRecord> = Vec::new();

    for fp in files {
        let Ok(fh) = File::open(&fp) else { continue };
        let fallback_session = fp
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
        let reader = BufReader::new(fh);
        for line in reader.lines().map_while(Result::ok) {
            let trimmed = line.trim();
            if trimmed.is_empty() || !trimmed.contains("\"assistant\"") {
                continue;
            }
            let Ok(obj) = serde_json::from_str::<Value>(trimmed) else {
                continue;
            };
            if obj.get("type").and_then(|v| v.as_str()) != Some("assistant") {
                continue;
            }
            let Some(msg) = obj.get("message").and_then(|v| v.as_object()) else {
                continue;
            };
            let Some(usage) = msg.get("usage").and_then(|v| v.as_object()) else {
                continue;
            };
            let Some(ts_val) = obj.get("timestamp") else {
                continue;
            };
            let Some(ts) = parse_timestamp(ts_val) else {
                continue;
            };

            let uncached_in = val_i64(usage.get("input_tokens"));
            let cache_create = val_i64(usage.get("cache_creation_input_tokens"));
            let cache_read = val_i64(usage.get("cache_read_input_tokens"));
            let total_in = uncached_in + cache_create + cache_read;
            let out = val_i64(usage.get("output_tokens"));
            if total_in == 0 && out == 0 {
                continue;
            }
            let reasoning = val_i64(usage.get("output_tokens_details").and_then(|d| {
                d.get("thinking_tokens")
                    .or_else(|| d.get("reasoning_tokens"))
            }));

            let model = msg
                .get("model")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("unknown")
                .to_string();
            let msg_id = msg
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let req_id = obj
                .get("requestId")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let uuid = obj
                .get("uuid")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let trace_id = if !msg_id.is_empty() {
                msg_id.clone()
            } else if !req_id.is_empty() {
                req_id
            } else {
                uuid
            };
            let session_key = obj
                .get("sessionId")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| fallback_session.clone());
            let finish = msg
                .get("stop_reason")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("stop")
                .to_string();

            let rec = RequestRecord {
                ts,
                source: "claude-native".to_string(),
                model,
                client: "claude".to_string(),
                engine: "anthropic".to_string(),
                via: "native".to_string(),
                status: 200,
                input_tokens: total_in,
                output_tokens: out,
                cached_tokens: cache_read,
                reasoning_tokens: reasoning.min(out),
                duration_ms: None,
                ttft_ms: None,
                ttfa_ms: None,
                decode_x10: None,
                finish,
                trace_id: trace_id.clone(),
                session_key,
                raw_ts: if !msg_id.is_empty() {
                    msg_id.clone()
                } else {
                    ts.to_string()
                },
            };

            if !msg_id.is_empty() {
                match by_msg_id.get(&msg_id) {
                    Some(prev) if prev.output_tokens > rec.output_tokens => {}
                    _ => {
                        by_msg_id.insert(msg_id, rec);
                    }
                }
            } else {
                unnamed.push(rec);
            }
        }
    }

    let mut out: Vec<RequestRecord> = by_msg_id.into_values().collect();
    out.extend(unnamed);
    out.sort_by_key(|r| r.ts);
    Ok(out)
}

/// Scan OpenCode SQLite DB (`~/.local/share/opencode/opencode.db`) strictly read-only.
///
/// Supports both modern `session_message` (`type = 'assistant'`) and legacy `message` tables.
pub fn scan_opencode_db(db_path: &Path) -> Result<Vec<RequestRecord>, String> {
    if !db_path.is_file() {
        return Ok(Vec::new());
    }
    let conn = Connection::open_with_flags(
        db_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| format!("failed opening OpenCode DB {}: {e}", db_path.display()))?;
    conn.pragma_update(None, "query_only", "ON").ok();
    conn.pragma_update(None, "busy_timeout", 3000).ok();

    let table_exists = |name: &str| -> bool {
        conn.query_row(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1",
            [name],
            |_| Ok(()),
        )
        .is_ok()
    };

    let sql = if table_exists("session_message") {
        "SELECT id, session_id, time_created, data FROM session_message WHERE type = 'assistant'"
    } else if table_exists("message") {
        "SELECT id, session_id, time_created, data FROM message WHERE json_extract(data, '$.role') = 'assistant'"
    } else {
        return Ok(Vec::new());
    };

    let mut stmt = conn
        .prepare(sql)
        .map_err(|e| format!("opencode query prepare failed: {e}"))?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, String>(3)?,
            ))
        })
        .map_err(|e| format!("opencode query failed: {e}"))?;

    let mut out = Vec::new();
    for item in rows.flatten() {
        let (msg_id, session_id, time_created_raw, data_str) = item;
        let Ok(d) = serde_json::from_str::<Value>(&data_str) else {
            continue;
        };
        let Some(tokens) = d.get("tokens").and_then(|v| v.as_object()) else {
            continue;
        };

        // Verified OpenCode schema: `tokens.input` is uncached input, `tokens.cache.read` is cached,
        // `tokens.reasoning` is stored alongside `tokens.output`.
        let uncached_in = val_i64(tokens.get("input"));
        let cache_obj = tokens.get("cache").and_then(|v| v.as_object());
        let cache_read = val_i64(cache_obj.and_then(|c| c.get("read")));
        let cache_write = val_i64(cache_obj.and_then(|c| c.get("write")));
        let total_in = uncached_in + cache_read + cache_write;
        let ans_out = val_i64(tokens.get("output"));
        let reasoning = val_i64(tokens.get("reasoning"));
        let total_out = ans_out + reasoning;
        if total_in == 0 && total_out == 0 {
            continue;
        }

        let model = d
            .get("model")
            .and_then(|m| m.get("id"))
            .or_else(|| d.get("modelID"))
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("unknown")
            .to_string();
        let engine = d
            .get("model")
            .and_then(|m| m.get("providerID"))
            .or_else(|| d.get("providerID"))
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("opencode")
            .to_string();
        let finish = d
            .get("finish")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("stop")
            .to_string();

        let time_obj = d.get("time").and_then(|v| v.as_object());
        let created_ms = time_obj
            .and_then(|t| t.get("created"))
            .and_then(|v| v.as_i64())
            .unwrap_or(time_created_raw);
        let first_tok_ms = time_obj
            .and_then(|t| t.get("firstToken"))
            .and_then(|v| v.as_i64());
        let completed_ms = time_obj
            .and_then(|t| t.get("completed"))
            .and_then(|v| v.as_i64());

        let ts = if created_ms > 1_000_000_000_000 {
            created_ms / 1000
        } else {
            created_ms
        };
        let ttft_ms = first_tok_ms
            .filter(|&ft| ft >= created_ms)
            .map(|ft| ft - created_ms);
        let duration_ms = completed_ms
            .filter(|&cm| cm >= created_ms)
            .map(|cm| cm - created_ms);

        let decode_x10 = match (completed_ms, first_tok_ms) {
            (Some(cm), Some(ft)) if cm > ft && total_out > 1 => {
                let gen_s = (cm - ft) as f64 / 1000.0;
                if gen_s > 0.01 {
                    Some(((total_out as f64 / gen_s) * 10.0).round() as i64)
                } else {
                    None
                }
            }
            _ => None,
        };

        out.push(RequestRecord {
            ts,
            source: "opencode-native".to_string(),
            model,
            client: "opencode".to_string(),
            engine,
            via: "native".to_string(),
            status: 200,
            input_tokens: total_in,
            output_tokens: total_out,
            cached_tokens: cache_read,
            reasoning_tokens: reasoning,
            duration_ms,
            ttft_ms,
            ttfa_ms: None,
            decode_x10,
            finish,
            trace_id: msg_id.clone(),
            session_key: session_id,
            raw_ts: msg_id,
        });
    }
    out.sort_by_key(|r| r.ts);
    Ok(out)
}

/// Scan Codex CLI `~/.codex/sessions/**/*.jsonl`.
pub fn scan_codex_dir(root: &Path) -> Result<Vec<RequestRecord>, String> {
    if !root.exists() {
        return Ok(Vec::new());
    }
    let mut files = Vec::new();
    collect_files_with_ext(root, "jsonl", &mut files);
    files.sort();

    let mut out = Vec::new();
    for fp in files {
        let Ok(fh) = File::open(&fp) else { continue };
        let mut session_id = fp
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("codex")
            .to_string();
        let mut current_model = "codex-unknown".to_string();
        let mut prev_totals: Option<(i64, i64, i64, i64)> = None;
        let mut turn_idx = 0usize;

        let reader = BufReader::new(fh);
        for line in reader.lines().map_while(Result::ok) {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Ok(obj) = serde_json::from_str::<Value>(trimmed) else {
                continue;
            };
            let ev_type = obj.get("type").and_then(|v| v.as_str()).unwrap_or("");
            if ev_type == "session_meta" || ev_type == "turn_context" {
                if let Some(pl) = obj.get("payload").and_then(|v| v.as_object()) {
                    if let Some(id) = pl.get("id").and_then(|v| v.as_str()) {
                        if !id.is_empty() {
                            session_id = id.to_string();
                        }
                    }
                    if let Some(m) = pl.get("model").and_then(|v| v.as_str()) {
                        if !m.is_empty() {
                            current_model = m.to_string();
                        }
                    }
                }
                continue;
            }
            if ev_type != "event_msg" {
                continue;
            }
            let Some(pl) = obj.get("payload").and_then(|v| v.as_object()) else {
                continue;
            };
            if pl.get("type").and_then(|v| v.as_str()) != Some("token_count") {
                continue;
            }
            let Some(info) = pl.get("info").and_then(|v| v.as_object()) else {
                continue;
            };
            let Some(ts) = obj.get("timestamp").and_then(parse_timestamp) else {
                continue;
            };

            let (inp, cached, out_tok, reas) = if let Some(last) =
                info.get("last_token_usage").and_then(|v| v.as_object())
            {
                (
                    val_i64(last.get("input_tokens")),
                    val_i64(last.get("cached_input_tokens")),
                    val_i64(last.get("output_tokens")),
                    val_i64(last.get("reasoning_output_tokens")),
                )
            } else if let Some(tot) = info.get("total_token_usage").and_then(|v| v.as_object()) {
                let cur = (
                    val_i64(tot.get("input_tokens")),
                    val_i64(tot.get("cached_input_tokens")),
                    val_i64(tot.get("output_tokens")),
                    val_i64(tot.get("reasoning_output_tokens")),
                );
                let delta = match prev_totals {
                    Some(p) => (
                        (cur.0 - p.0).max(0),
                        (cur.1 - p.1).max(0),
                        (cur.2 - p.2).max(0),
                        (cur.3 - p.3).max(0),
                    ),
                    None => cur,
                };
                prev_totals = Some(cur);
                delta
            } else {
                continue;
            };

            if inp == 0 && out_tok == 0 {
                continue;
            }
            turn_idx += 1;
            let trace_id = format!("{session_id}:t{turn_idx}");
            out.push(RequestRecord {
                ts,
                source: "codex-native".to_string(),
                model: current_model.clone(),
                client: "codex".to_string(),
                engine: "openai".to_string(),
                via: "native".to_string(),
                status: 200,
                input_tokens: inp,
                output_tokens: out_tok,
                cached_tokens: cached.min(inp),
                reasoning_tokens: reas.min(out_tok),
                duration_ms: None,
                ttft_ms: None,
                ttfa_ms: None,
                decode_x10: None,
                finish: "stop".to_string(),
                trace_id: trace_id.clone(),
                session_key: session_id.clone(),
                raw_ts: trace_id,
            });
        }
    }
    out.sort_by_key(|r| r.ts);
    Ok(out)
}

/// Scan Mistral Vibe unified sessions (`~/.vibe/logs/session/unified/<uuid>/`).
///
/// Reads `projection-state.json` (and journal `set_envelope` deltas when multiple turns exist)
/// strictly read-only without ever inspecting prompt/response text.
pub fn scan_vibe_dir(root: &Path) -> Result<Vec<RequestRecord>, String> {
    if !root.is_dir() {
        return Ok(Vec::new());
    }
    let Ok(entries) = fs::read_dir(root) else {
        return Ok(Vec::new());
    };
    let mut session_dirs: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    session_dirs.sort();

    let mut out = Vec::new();
    for sdir in session_dirs {
        let session_id = sdir
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("vibe")
            .to_string();

        // Find latest generation projection-state.json
        let gens_dir = sdir.join("generations");
        let latest_proj = fs::read_dir(&gens_dir)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .max()
            .map(|g| g.join("projection-state.json"))
            .filter(|p| p.is_file());

        let mut model = "unknown".to_string();
        let mut engine = "vibe".to_string();
        let mut fallback_usage: Option<(i64, i64, i64, i64)> = None; // (ts, in, cached, out)

        if let Some(ref proj_path) = latest_proj {
            if let Ok(text) = fs::read_to_string(proj_path) {
                if let Ok(obj) = serde_json::from_str::<Value>(&text) {
                    if let Some(comp) = obj
                        .get("session_api")
                        .and_then(|s| s.get("agent_config"))
                        .and_then(|c| c.get("completion"))
                    {
                        if let Some(m) = comp.get("model").and_then(|v| v.as_str()) {
                            if !m.is_empty() {
                                model = m.to_string();
                            }
                        }
                        if let Some(et) = comp.get("type").and_then(|v| v.as_str()) {
                            if !et.is_empty() {
                                engine = et.to_string();
                            }
                        }
                    }
                    if let Some(sess) = obj.get("snapshot").and_then(|s| s.get("session")) {
                        if let Some(tu) = sess.get("tokenUsage").and_then(|v| v.as_object()) {
                            let inp = val_i64(tu.get("inputTokens"));
                            let cached = val_i64(tu.get("cachedInputTokens"));
                            let out_tok = val_i64(tu.get("outputTokens"));
                            let ts = sess
                                .get("updatedAt")
                                .or_else(|| sess.get("createdAt"))
                                .and_then(parse_timestamp)
                                .unwrap_or(0);
                            if (inp > 0 || out_tok > 0) && ts > 0 {
                                fallback_usage = Some((ts, inp, cached, out_tok));
                            }
                        }
                    }
                }
            }
        }

        // Walk journal/*.jsonl for per-turn cumulative `tokenUsage` deltas inside `set_envelope`
        let mut jfiles = Vec::new();
        collect_files_with_ext(&sdir.join("journal"), "jsonl", &mut jfiles);
        jfiles.sort();

        let mut prev_in = 0i64;
        let mut prev_cached = 0i64;
        let mut prev_out = 0i64;
        let mut found_turns = 0usize;

        for jf in jfiles {
            let Ok(fh) = File::open(&jf) else { continue };
            let reader = BufReader::new(fh);
            for line in reader.lines().map_while(Result::ok) {
                if !line.contains("tokenUsage") {
                    continue;
                }
                let Ok(obj) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                let seq = obj.get("sequence").and_then(|v| v.as_i64()).unwrap_or(0);
                let Some(deltas) = obj
                    .get("payload")
                    .and_then(|p| p.get("delta"))
                    .and_then(|d| d.as_array())
                else {
                    continue;
                };
                for d in deltas {
                    if d.get("op").and_then(|v| v.as_str()) != Some("set_envelope") {
                        continue;
                    }
                    let Some(st) = d.get("state") else { continue };
                    let Some(sess) = st.get("session") else {
                        continue;
                    };
                    let Some(tu) = sess.get("tokenUsage").and_then(|v| v.as_object()) else {
                        continue;
                    };
                    let cur_in = val_i64(tu.get("inputTokens"));
                    let cur_cached = val_i64(tu.get("cachedInputTokens"));
                    let cur_out = val_i64(tu.get("outputTokens"));
                    let d_in = (cur_in - prev_in).max(0);
                    let d_cached = (cur_cached - prev_cached).max(0);
                    let d_out = (cur_out - prev_out).max(0);
                    if d_in == 0 && d_out == 0 {
                        continue;
                    }
                    prev_in = cur_in;
                    prev_cached = cur_cached;
                    prev_out = cur_out;

                    let ts = sess
                        .get("updatedAt")
                        .or_else(|| sess.get("createdAt"))
                        .and_then(parse_timestamp)
                        .unwrap_or(0);
                    if ts <= 0 {
                        continue;
                    }
                    let turn_id = st
                        .get("latestTurn")
                        .and_then(|t| t.get("id"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    let trace_id = if !turn_id.is_empty() {
                        format!("{turn_id}:s{seq}")
                    } else {
                        format!("{session_id}:s{seq}")
                    };
                    found_turns += 1;
                    out.push(RequestRecord {
                        ts,
                        source: "vibe-native".to_string(),
                        model: model.clone(),
                        client: "vibe".to_string(),
                        engine: engine.clone(),
                        via: "native".to_string(),
                        status: 200,
                        input_tokens: d_in,
                        output_tokens: d_out,
                        cached_tokens: d_cached.min(d_in),
                        reasoning_tokens: 0,
                        duration_ms: None,
                        ttft_ms: None,
                        ttfa_ms: None,
                        decode_x10: None,
                        finish: "stop".to_string(),
                        trace_id: trace_id.clone(),
                        session_key: session_id.clone(),
                        raw_ts: trace_id,
                    });
                }
            }
        }

        if found_turns == 0 {
            if let Some((ts, inp, cached, out_tok)) = fallback_usage {
                let trace_id = format!("{session_id}:summary");
                out.push(RequestRecord {
                    ts,
                    source: "vibe-native".to_string(),
                    model,
                    client: "vibe".to_string(),
                    engine,
                    via: "native".to_string(),
                    status: 200,
                    input_tokens: inp,
                    output_tokens: out_tok,
                    cached_tokens: cached.min(inp),
                    reasoning_tokens: 0,
                    duration_ms: None,
                    ttft_ms: None,
                    ttfa_ms: None,
                    decode_x10: None,
                    finish: "stop".to_string(),
                    trace_id: trace_id.clone(),
                    session_key: session_id,
                    raw_ts: trace_id,
                });
            }
        }
    }

    out.sort_by_key(|r| r.ts);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn scans_claude_code_with_streaming_dedup() {
        let dir = tempdir().unwrap();
        let proj = dir.path().join("-home-user-app");
        fs::create_dir_all(&proj).unwrap();
        let jl = proj.join("sess-1.jsonl");
        fs::write(
            &jl,
            concat!(
                "{\"type\":\"assistant\",\"timestamp\":\"2026-11-19T12:28:20Z\",\"sessionId\":\"s1\",\"message\":{\"id\":\"msg_1\",\"model\":\"claude-opus-4-6\",\"usage\":{\"input_tokens\":5,\"cache_creation_input_tokens\":1000,\"cache_read_input_tokens\":5000,\"output_tokens\":20}}}\n",
                "{\"type\":\"assistant\",\"timestamp\":\"2026-11-19T12:28:24Z\",\"sessionId\":\"s1\",\"message\":{\"id\":\"msg_1\",\"model\":\"claude-opus-4-6\",\"stop_reason\":\"tool_use\",\"usage\":{\"input_tokens\":5,\"cache_creation_input_tokens\":1000,\"cache_read_input_tokens\":5000,\"output_tokens\":191,\"output_tokens_details\":{\"thinking_tokens\":111}}}}\n"
            ),
        )
        .unwrap();

        let recs = scan_claude_dir(dir.path()).unwrap();
        assert_eq!(recs.len(), 1);
        assert_eq!(recs[0].input_tokens, 6005);
        assert_eq!(recs[0].cached_tokens, 5000);
        assert_eq!(recs[0].output_tokens, 191);
        assert_eq!(recs[0].reasoning_tokens, 111);
        assert_eq!(recs[0].session_key, "s1");
    }

    #[test]
    fn scans_opencode_session_message_db() {
        let dir = tempdir().unwrap();
        let db = dir.path().join("opencode.db");
        let conn = Connection::open(&db).unwrap();
        conn.execute_batch(
            "CREATE TABLE session_message (id TEXT PRIMARY KEY, session_id TEXT, type TEXT, seq INT, time_created INT, time_updated INT, data TEXT);
             INSERT INTO session_message VALUES (
                'msg_1', 'ses_1', 'assistant', 1, 1796989393197, 1796989403972,
                '{\"model\":{\"id\":\"qwen4-35b-a3b-nvfp4\",\"providerID\":\"gateway\"},\"finish\":\"tool-calls\",\"tokens\":{\"input\":4015,\"output\":86,\"reasoning\":95,\"cache\":{\"read\":16242,\"write\":0}},\"time\":{\"created\":1796989393197,\"firstToken\":1796989393612,\"completed\":1796989403972}}'
             );",
        )
        .unwrap();
        drop(conn);

        let recs = scan_opencode_db(&db).unwrap();
        assert_eq!(recs.len(), 1);
        assert_eq!(recs[0].model, "qwen4-35b-a3b-nvfp4");
        assert_eq!(recs[0].input_tokens, 20257);
        assert_eq!(recs[0].cached_tokens, 16242);
        assert_eq!(recs[0].output_tokens, 181);
        assert_eq!(recs[0].reasoning_tokens, 95);
        assert_eq!(recs[0].ttft_ms, Some(415));
        assert_eq!(recs[0].duration_ms, Some(10775));
        assert_eq!(recs[0].session_key, "ses_1");
    }

    #[test]
    fn scans_codex_and_vibe_sessions() {
        let dir = tempdir().unwrap();
        let codex_file = dir.path().join("rollout-1.jsonl");
        fs::write(
            &codex_file,
            concat!(
                "{\"type\":\"session_meta\",\"payload\":{\"id\":\"cx-1\",\"model\":\"gpt-5-codex\"}}\n",
                "{\"timestamp\":\"2026-12-20T11:00:00Z\",\"type\":\"event_msg\",\"payload\":{\"type\":\"token_count\",\"info\":{\"last_token_usage\":{\"input_tokens\":15000,\"cached_input_tokens\":14000,\"output_tokens\":150,\"reasoning_output_tokens\":30}}}}\n"
            ),
        )
        .unwrap();
        let cx = scan_codex_dir(dir.path()).unwrap();
        assert_eq!(cx.len(), 1);
        assert_eq!(cx[0].model, "gpt-5-codex");
        assert_eq!(cx[0].cached_tokens, 14000);
        assert_eq!(cx[0].reasoning_tokens, 30);

        let vibe_root = dir.path().join("vibe");
        let gen_dir = vibe_root
            .join("sess-v1")
            .join("generations")
            .join("0000000000000008");
        fs::create_dir_all(&gen_dir).unwrap();
        fs::write(
            gen_dir.join("projection-state.json"),
            r#"{"session_api":{"agent_config":{"completion":{"model":"mistral-5-nano-mxfp4","type":"gateway"}}},"snapshot":{"session":{"createdAt":1798021366000,"updatedAt":1798021366000,"tokenUsage":{"inputTokens":14107,"cachedInputTokens":12000,"outputTokens":21}}}}"#,
        )
        .unwrap();
        let vb = scan_vibe_dir(&vibe_root).unwrap();
        assert_eq!(vb.len(), 1);
        assert_eq!(vb[0].model, "mistral-5-nano-mxfp4");
        assert_eq!(vb[0].input_tokens, 14107);
        assert_eq!(vb[0].cached_tokens, 12000);
        assert_eq!(vb[0].session_key, "sess-v1");
    }
}
