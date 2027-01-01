//! Shared Reddit/GitHub Markdown formatter and privacy-clean `ghnt_bench_v1` portable JSON exporter.
//!
//! Formatting rules here MUST stay byte-for-byte identical with `web/src/lib/benchExport.js`.

use crate::bench::{BenchPoint, BenchRun, BenchRunDetail, BENCH_SCHEMA_VERSION};
use chrono::{TimeZone, Utc};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

/// Render a privacy-clean portable JSON object (`ghnt_bench_v1`) with zero hostnames,
/// IP addresses, URLs, filesystem paths, or prompt/completion text.
pub fn to_portable_json(detail: &BenchRunDetail) -> Value {
    let r = &detail.run;
    let hash = r
        .import_hash
        .clone()
        .unwrap_or_else(|| compute_import_hash(detail));
    json!({
        "schema_version": BENCH_SCHEMA_VERSION,
        "id": r.id,
        "import_hash": hash,
        "ts": r.ts,
        "status": r.status,
        "source": r.source,
        "timing_source": r.timing_source,
        "suite_id": r.suite_id,
        "suite_version": r.suite_version,
        "model": r.model,
        "quant": r.quant,
        "kv_quant": r.kv_quant,
        "flash_attn": r.flash_attn,
        "context_len": r.context_len,
        "engine": r.engine,
        "engine_version": r.engine_version,
        "speculative_mode": r.speculative_mode,
        "harness": r.harness,
        "hardware": {
            "fingerprint": r.hardware_fingerprint,
            "label": r.hardware_label,
            "gpus": r.gpus,
            "cpu_model": r.cpu_model,
            "ram_total_bytes": r.ram_total_bytes,
            "os_arch": r.os_arch,
        },
        "summary": {
            "pp_tps": r.pp_tps,
            "pp_stddev": r.pp_stddev,
            "tg_tps": r.tg_tps,
            "tg_stddev": r.tg_stddev,
            "ttft_ms": r.ttft_ms,
            "ttfa_ms": r.ttfa_ms,
            "cache_hit_pct": r.cache_hit_pct,
            "warm_ttft_ms": r.warm_ttft_ms,
            "peak_vram_bytes": r.peak_vram_bytes,
            "peak_ram_bytes": r.peak_ram_bytes,
            "peak_temp_c": r.peak_temp_c,
            "avg_power_w": r.avg_power_w,
            "tok_per_watt": r.tok_per_watt,
            "duration_ms": r.duration_ms,
        },
        "notes": sanitize_note(&r.notes),
        "tags": sanitize_tags(&r.tags),
        "extras": sanitize_extras(&r.extras),
        "points": detail
            .points
            .iter()
            .map(sanitize_point)
            .collect::<Vec<_>>(),
    })
}

pub fn compute_import_hash(detail: &BenchRunDetail) -> String {
    let r = &detail.run;
    let mut h = Sha256::new();
    h.update(
        format!(
            "{}|{}|{}|{}|{}|{}|{}|{}|{}|{}",
            r.schema_version,
            r.ts,
            r.suite_id,
            r.model,
            r.quant,
            r.kv_quant,
            r.engine,
            r.harness,
            r.hardware_fingerprint,
            detail.points.len()
        )
        .as_bytes(),
    );
    // Asymmetric KV value type lives in extras.metadata (issue #2); include it in the
    // dedup hash only when present so hashes of older runs remain unchanged.
    if let Some(kv_quant_v) = r
        .extras
        .get("metadata")
        .and_then(|m| m.get("kv_quant_v"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
    {
        h.update(format!("|kv_quant_v={kv_quant_v}").as_bytes());
    }
    for p in &detail.points {
        h.update(
            format!(
                "|{}:{}:{}:{:?}:{:?}",
                p.seq, p.prompt_depth, p.gen_tokens, p.pp_tps, p.tg_tps
            )
            .as_bytes(),
        );
    }
    hex::encode(&h.finalize()[..16])
}

/// Render mobile-safe Reddit / GitHub Flavored Markdown (<= 7 columns, zero middots,
/// zero hostnames or filesystem paths).
pub fn to_reddit_markdown(detail: &BenchRunDetail) -> String {
    let r = &detail.run;
    let mut stack_parts: Vec<String> = Vec::new();
    if !r.quant.trim().is_empty() {
        stack_parts.push(r.quant.trim().to_string());
    }
    if !r.kv_quant.trim().is_empty() {
        stack_parts.push(format!("{} KV", r.kv_quant.trim()));
    }
    if let Some(ctx) = r.context_len.filter(|&c| c > 0) {
        stack_parts.push(fmt_ctx(ctx));
    }
    if let Some(fa) = r.flash_attn {
        stack_parts.push(if fa { "FA on" } else { "FA off" }.to_string());
    }
    if !r.speculative_mode.trim().is_empty() {
        stack_parts.push(r.speculative_mode.trim().to_string());
    }

    let line1 = if stack_parts.is_empty() {
        format!("**{}**", r.model)
    } else {
        format!("**{}** ({})", r.model, stack_parts.join(", "))
    };

    let mut engine_str = engine_display_name(&r.engine);
    if !r.engine_version.trim().is_empty() {
        engine_str.push(' ');
        engine_str.push_str(r.engine_version.trim());
    }
    let harness_str = if r.harness.trim().is_empty() || r.harness == "none" {
        "Direct".to_string()
    } else {
        r.harness.trim().to_string()
    };

    let mut hw_str = if r.hardware_label.trim().is_empty() {
        "Unknown hardware".to_string()
    } else {
        r.hardware_label.trim().to_string()
    };
    if r.ram_total_bytes > 0 {
        let ram_gb = ((r.ram_total_bytes as f64) / (1024.0 * 1024.0 * 1024.0)).round() as i64;
        if ram_gb > 0 && !hw_str.contains("RAM") {
            hw_str.push_str(&format!(", {ram_gb}GB RAM"));
        }
    }

    let line2 = format!("**Engine:** {engine_str} ({harness_str}), **Hardware:** {hw_str}");

    let date_utc = Utc
        .timestamp_opt(r.ts, 0)
        .single()
        .map(|dt| dt.format("%Y-%m-%d").to_string())
        .unwrap_or_else(|| "1970-01-01".to_string());
    let reasoning_mode = r
        .extras
        .get("reasoning_mode")
        .and_then(|v| v.as_str())
        .unwrap_or("default");
    let mut line3 = format!(
        "**Suite:** {} v{}, **Date:** {} UTC",
        r.suite_id, r.suite_version, date_utc
    );
    if !reasoning_mode.is_empty() && reasoning_mode != "default" {
        line3.push_str(&format!(", **Reasoning:** {reasoning_mode}"));
    }

    // Decide optional columns strictly capped at <= 7 total columns:
    // Base 5: Depth, Prefill (t/s), Decode (t/s), TTFT, Peak VRAM
    let show_ttfa = detail.points.iter().any(|p| {
        point_ttfa_truncated(p)
            || match (p.ttft_ms, p.ttfa_ms) {
                (Some(t), Some(a)) => (a - t).abs() >= 50,
                (None, Some(_)) => true,
                _ => false,
            }
    });
    let show_cache = detail
        .points
        .iter()
        .any(|p| p.cold_vs_warm != "cold" || p.cache_hit_pct.is_some_and(|v| v > 0.05));
    let mut col_count = 5usize;
    let inc_ttfa = if show_ttfa && col_count < 7 {
        col_count += 1;
        true
    } else {
        false
    };
    let inc_cache = if show_cache && col_count < 7 {
        col_count += 1;
        true
    } else {
        false
    };
    let inc_tok_w = col_count < 7 && detail.points.iter().any(|p| p.tok_per_watt.is_some());

    let mut headers: Vec<&str> = vec!["Depth", "Prefill (t/s)", "Decode (t/s)", "TTFT"];
    let mut aligns: Vec<&str> = vec!["---", "---:", "---:", "---:"];
    if inc_ttfa {
        headers.push("First ans");
        aligns.push("---:");
    }
    if inc_cache {
        headers.push("Cache");
        aligns.push("---:");
    }
    if inc_tok_w {
        headers.push("Tok/W");
        aligns.push("---:");
    }
    headers.push("Peak VRAM");
    aligns.push("---:");

    let mut out = String::new();
    out.push_str(&line1);
    out.push('\n');
    out.push_str(&line2);
    out.push('\n');
    out.push_str(&line3);
    out.push('\n');
    if let Some(meta_line) = metadata_summary_line(r) {
        out.push_str(&meta_line);
        out.push('\n');
    }
    out.push_str("\n| ");
    out.push_str(&headers.join(" | "));
    out.push_str(" |\n| ");
    out.push_str(&aligns.join(" | "));
    out.push_str(" |\n");

    for p in &detail.points {
        // Concurrency: append c=N to the label only if not already present
        // (built-in concurrency points are labeled "c=2", "c=4", etc.).
        let conc = p
            .extras
            .get("concurrency")
            .and_then(|v| v.as_u64())
            .unwrap_or(1);
        let label = if conc > 1 && !p.label.contains(&format!("c={conc}")) {
            format!("{} (c={conc})", p.label)
        } else {
            p.label.clone()
        };
        let tg_val = if conc > 1 {
            p.extras
                .get("aggregate_tg_tps")
                .and_then(|v| v.as_f64())
                .or(p.tg_tps)
        } else {
            p.tg_tps
        };
        let mut cells: Vec<String> = vec![
            label,
            fmt_tps(p.pp_tps, p.pp_stddev),
            fmt_tps(tg_val, p.tg_stddev),
            fmt_ms(p.ttft_ms),
        ];
        if inc_ttfa {
            cells.push(fmt_ttfa(p.ttfa_ms, point_ttfa_truncated(p)));
        }
        if inc_cache {
            cells.push(fmt_pct(p.cache_hit_pct));
        }
        if inc_tok_w {
            cells.push(
                p.tok_per_watt
                    .map(|v| format!("{v:.2}"))
                    .unwrap_or_else(|| "-".to_string()),
            );
        }
        cells.push(fmt_gb(p.peak_vram_bytes));
        out.push_str("| ");
        out.push_str(&cells.join(" | "));
        out.push_str(" |\n");
    }

    let timing_label = match r.timing_source.as_str() {
        "client_sse" => "client SSE timing",
        "engine_native" => "engine native timing",
        "proxy_log" => "proxy timing",
        "proxy_sse" => "proxy SSE timing",
        "demo_sim" => "simulated demo run",
        other => other,
    };
    let clean_note = sanitize_note(&r.notes);
    let base_foot = if r.source == "harness_session_capture" {
        format!("Captured from real {harness_str} session with GHNT ({timing_label}).")
    } else if r.source == "harness_cli" {
        format!("Measured with GHNT CLI harness runner ({harness_str}, {timing_label}).")
    } else if r.source == "imported_json" {
        format!("Imported into GHNT ({timing_label}).")
    } else {
        format!("Measured with GHNT ({timing_label}, temp=0.2, seed=42).")
    };
    out.push('\n');
    if clean_note.is_empty() {
        out.push_str(&format!("*{base_foot}*"));
    } else {
        out.push_str(&format!("*{base_foot} Note: {clean_note}*"));
    }
    out
}

/// Compact metadata summary line for `to_reddit_markdown` (JS parity: `toRedditMarkdown`
/// in `web/src/lib/benchExport.js`). Returns `None` when no metadata is present, so
/// golden fixtures keep byte-identical output.
fn metadata_summary_line(r: &BenchRun) -> Option<String> {
    let obj = r.extras.get("metadata")?.as_object()?;
    // JS number formatting parity: integral floats print without a decimal point.
    let js_num = |v: f64| -> String {
        if v.fract() == 0.0 && v.abs() < 9.0e15 {
            format!("{}", v as i64)
        } else {
            format!("{v}")
        }
    };
    let fmt_params = |n: i64| -> String {
        if n >= 1_000_000_000 {
            let s = format!("{:.2}", n as f64 / 1e9);
            format!("{}B", s.trim_end_matches('0').trim_end_matches('.'))
        } else if n >= 1_000_000 {
            let s = format!("{:.1}", n as f64 / 1e6);
            format!("{}M", s.trim_end_matches('0').trim_end_matches('.'))
        } else {
            n.to_string()
        }
    };
    let get_s = |k: &str| {
        obj.get(k)
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
    };
    let get_i = |k: &str| obj.get(k).and_then(|v| v.as_i64());
    let get_f = |k: &str| obj.get(k).and_then(|v| v.as_f64());

    let mut parts: Vec<String> = Vec::new();
    if let Some(v) = get_s("backend") {
        parts.push(v.to_string());
    }
    if let Some(v) = get_s("driver_version") {
        parts.push(format!("driver {v}"));
    }
    if let Some(v) = get_s("kv_quant_v") {
        let k = if r.kv_quant.is_empty() {
            "?"
        } else {
            r.kv_quant.as_str()
        };
        parts.push(format!("KV {k}/{v}"));
    }
    if let Some(v) = get_s("split_mode") {
        parts.push(format!("split {v}"));
    }
    if let Some(v) = get_i("tensor_parallel") {
        parts.push(format!("TP{v}"));
    }
    if let Some(v) = get_i("pipeline_parallel") {
        parts.push(format!("PP{v}"));
    }
    if let Some(v) = get_i("n_batch") {
        parts.push(format!("n_batch {v}"));
    }
    if let Some(v) = get_i("n_ubatch") {
        parts.push(format!("n_ubatch {v}"));
    }
    if let Some(v) = get_i("n_gpu_layers") {
        parts.push(format!("{v} GPU layers"));
    }
    let experts = get_i("expert_slots");
    let expert_total = get_i("expert_total");
    if experts.is_some() || expert_total.is_some() {
        parts.push(format!(
            "experts {}/{}",
            experts
                .map(|v| v.to_string())
                .unwrap_or_else(|| "?".to_string()),
            expert_total
                .map(|v| v.to_string())
                .unwrap_or_else(|| "?".to_string())
        ));
    }
    if let Some(v) = get_i("ram_experts_mib") {
        parts.push(format!("CPU experts {v} MiB"));
    }
    if let Some(total) = get_i("params_total") {
        parts.push(match get_i("params_active") {
            Some(active) => format!("{} ({} active)", fmt_params(total), fmt_params(active)),
            None => fmt_params(total),
        });
    }
    if let Some(v) = get_i("model_size_bytes") {
        parts.push(fmt_gb(Some(v)));
        // Derive bits-per-weight (bpw) when both size and param count are known.
        if let Some(total) = get_i("params_total") {
            if total > 0 {
                let bpw = (v as f64 * 8.0) / total as f64;
                parts.push(format!("{bpw:.2} bpw"));
            }
        }
    }
    if let Some(vp) = obj.get("vram_parts").and_then(|v| v.as_object()) {
        // vram_parts values are stored in bytes; convert to MiB for display.
        const BYTES_PER_MIB: f64 = 1024.0 * 1024.0;
        let e = vp.get("experts").and_then(|v| v.as_i64()).unwrap_or(0);
        let k = vp.get("kv").and_then(|v| v.as_i64()).unwrap_or(0);
        let o = vp.get("other").and_then(|v| v.as_i64()).unwrap_or(0);
        let e_mib = (e as f64 / BYTES_PER_MIB).round() as i64;
        let k_mib = (k as f64 / BYTES_PER_MIB).round() as i64;
        let o_mib = (o as f64 / BYTES_PER_MIB).round() as i64;
        parts.push(format!("VRAM E{e_mib}/K{k_mib}/O{o_mib} MiB"));
    }
    if let Some(v) = get_f("power_limit_w") {
        parts.push(format!("cap {} W", js_num(v)));
    }
    if let Some(v) = get_i("sm_clock_mhz") {
        parts.push(format!("{v} MHz"));
    }
    let rx = get_f("pcie_rx_mb");
    let tx = get_f("pcie_tx_mb");
    if rx.is_some() || tx.is_some() {
        parts.push(format!(
            "PCIe {}/{} MB/s",
            rx.map(js_num).unwrap_or_else(|| "?".to_string()),
            tx.map(js_num).unwrap_or_else(|| "?".to_string())
        ));
    }
    if parts.is_empty() {
        return None;
    }
    Some(format!("**Meta:** {}", sanitize_note(&parts.join(", "))))
}

fn point_ttfa_truncated(p: &BenchPoint) -> bool {
    p.extras
        .get("ttfa_truncated")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

fn engine_display_name(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "basalt" | "strata" => "Basalt".to_string(),
        "ollama" => "Ollama".to_string(),
        "llamacpp" | "llama.cpp" | "llama" => "llama.cpp".to_string(),
        "ik_llama" | "ik-llama" | "ik_llama.cpp" => "ik_llama.cpp".to_string(),
        "vllm" => "vLLM".to_string(),
        "sglang" => "SGLang".to_string(),
        "lmstudio" | "lm-studio" => "LM Studio".to_string(),
        "mlx" | "mlx_lm" | "mlx-lm" => "mlx-lm".to_string(),
        "koboldcpp" | "kobold" => "KoboldCpp".to_string(),
        "tabbyapi" | "tabby" | "exllama" | "exllamav2" | "exllamav3" => "TabbyAPI".to_string(),
        "ktransformers" | "ktransformer" => "ktransformers".to_string(),
        "" => "Unknown".to_string(),
        _ => raw.trim().to_string(),
    }
}

pub fn fmt_ctx(ctx: i64) -> String {
    if ctx >= 1024 {
        let k = ((ctx as f64) / 1024.0).round() as i64;
        format!("{k}K ctx")
    } else {
        format!("{ctx} ctx")
    }
}

pub fn fmt_comma_int(n: i64) -> String {
    let neg = n < 0;
    let s = n.unsigned_abs().to_string();
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len() + s.len() / 3 + 1);
    if neg {
        out.push('-');
    }
    for (i, &b) in bytes.iter().enumerate() {
        let rem = bytes.len() - i;
        if i > 0 && rem.is_multiple_of(3) {
            out.push(',');
        }
        out.push(b as char);
    }
    out
}

pub fn fmt_tps(val: Option<f64>, stddev: Option<f64>) -> String {
    let Some(v) = val.filter(|x| x.is_finite()) else {
        return "-".to_string();
    };
    let main = if v >= 1000.0 {
        fmt_comma_int(v.round() as i64)
    } else {
        format!("{v:.1}")
    };
    match stddev.filter(|s| s.is_finite() && *s >= 0.05) {
        Some(s) if v >= 1000.0 => format!("{main} ± {}", fmt_comma_int(s.round() as i64)),
        Some(s) => format!("{main} ± {s:.1}"),
        None => main,
    }
}

pub fn fmt_ms(val: Option<i64>) -> String {
    let Some(ms) = val.filter(|&m| m >= 0) else {
        return "-".to_string();
    };
    if ms < 1000 {
        format!("{ms} ms")
    } else {
        format!("{:.2} s", ms as f64 / 1000.0)
    }
}

pub fn fmt_ttfa(val: Option<i64>, truncated: bool) -> String {
    if truncated {
        ">budget".to_string()
    } else {
        fmt_ms(val)
    }
}

pub fn fmt_pct(val: Option<f64>) -> String {
    match val.filter(|x| x.is_finite()) {
        Some(p) => format!("{p:.1}%"),
        None => "-".to_string(),
    }
}

pub fn fmt_gb(bytes: Option<i64>) -> String {
    match bytes.filter(|&b| b > 0) {
        Some(b) => format!("{:.1} GB", b as f64 / (1024.0 * 1024.0 * 1024.0)),
        None => "-".to_string(),
    }
}

fn looks_like_ipv4_or_hostport(raw: &str) -> bool {
    let base = raw.split_once('=').map(|(_, v)| v).unwrap_or(raw);
    let candidate = match base.rsplit_once(':') {
        Some((h, p)) if !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()) => h,
        _ => base,
    };
    let parts: Vec<&str> = candidate.split('.').collect();
    parts.len() == 4
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.parse::<u8>().is_ok())
}

fn looks_like_sensitive_token(tok: &str) -> bool {
    let core = tok.trim_matches(|c: char| {
        matches!(
            c,
            '(' | ')' | '[' | ']' | '{' | '}' | '<' | '>' | '"' | '\'' | ',' | ';' | '.'
        )
    });
    if core.is_empty() {
        return false;
    }
    let low = core.to_ascii_lowercase();
    if low.contains("://") {
        return true;
    }
    // Check both the full token and the value side of `k=v` pairs.
    let val = low.split_once('=').map(|(_, v)| v).unwrap_or(&low);
    const UNIX_PREFIXES: &[&str] = &[
        "/home/", "/users/", "/root/", "/tmp/", "/var/", "/etc/", "/opt/", "/mnt/",
    ];
    if UNIX_PREFIXES
        .iter()
        .any(|p| low.starts_with(p) || val.starts_with(p))
    {
        return true;
    }
    let raw_val = core.split_once('=').map(|(_, v)| v).unwrap_or(core);
    let bytes = raw_val.as_bytes();
    if bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
    {
        return true;
    }
    if looks_like_ipv4_or_hostport(core) {
        return true;
    }
    // Bracketed IPv6 literal such as `[::1]` or `[fe80::1]:8080`.
    let raw_trimmed = tok.trim_matches(|c: char| matches!(c, '(' | ')' | '"' | '\'' | ',' | ';'));
    if raw_trimmed.starts_with('[') && raw_trimmed.contains(':') && raw_trimmed.contains(']') {
        return true;
    }
    // Embedded userinfo `user:pass@host`.
    if let Some((before, after)) = core.split_once('@') {
        if !before.is_empty() && before.contains(':') && !after.is_empty() {
            return true;
        }
    }
    false
}

/// Strip URLs, filesystem paths, IPv4/IPv6 host literals, userinfo, control chars, and middots
/// from free-form text strings before exporting or returning them over HTTP/MCP.
pub fn sanitize_inline_text(raw: &str) -> String {
    let mut kept: Vec<&str> = Vec::new();
    for tok in raw.split_whitespace() {
        if looks_like_sensitive_token(tok) {
            continue;
        }
        kept.push(tok);
    }
    kept.join(" ")
        .chars()
        .filter(|c| !c.is_control() && *c != '·')
        .collect::<String>()
        .trim()
        .to_string()
}

pub fn sanitize_note(raw: &str) -> String {
    let stripped = raw.replace(['\r', '\n', '*', '|'], " ");
    sanitize_inline_text(&stripped)
}

pub fn sanitize_tags(tags: &[String]) -> Vec<String> {
    tags.iter()
        .map(|t| sanitize_inline_text(t))
        .filter(|t| !t.is_empty())
        .collect()
}

fn is_sensitive_extras_key(key: &str) -> bool {
    let low = key.to_ascii_lowercase();
    if low.contains("url")
        || low.contains("host")
        || low.contains("path")
        || low.contains("key")
        || low.contains("secret")
        || low.contains("password")
        || low.contains("passwd")
        || low.contains("credential")
        || low.contains("cookie")
    {
        return true;
    }
    low.split(['_', '-', '.']).any(|seg| {
        matches!(
            seg,
            "ip" | "ipaddr"
                | "dir"
                | "auth"
                | "token"
                | "header"
                | "headers"
                | "prompt"
                | "completion"
                | "message"
                | "messages"
                | "content"
        )
    })
}

fn sanitize_extras_value(val: &Value, depth: usize) -> Option<Value> {
    if depth >= 4 {
        return None;
    }
    match val {
        Value::Null | Value::Bool(_) => Some(val.clone()),
        Value::Number(n) => {
            if n.as_f64().is_some_and(f64::is_finite) {
                Some(val.clone())
            } else {
                None
            }
        }
        Value::String(s) => Some(Value::String(sanitize_inline_text(s))),
        Value::Array(arr) => Some(Value::Array(
            arr.iter()
                .filter_map(|item| sanitize_extras_value(item, depth + 1))
                .collect(),
        )),
        Value::Object(obj) => {
            let mut out = serde_json::Map::new();
            for (k, v) in obj {
                if is_sensitive_extras_key(k) {
                    continue;
                }
                if let Some(clean_v) = sanitize_extras_value(v, depth + 1) {
                    out.insert(k.clone(), clean_v);
                }
            }
            Some(Value::Object(out))
        }
    }
}

pub fn sanitize_extras(v: &Value) -> Value {
    match v {
        Value::Object(_) => sanitize_extras_value(v, 0).unwrap_or_else(|| json!({})),
        _ => json!({}),
    }
}

pub fn sanitize_point(p: &BenchPoint) -> BenchPoint {
    let mut clean = p.clone();
    clean.extras = sanitize_extras(&p.extras);
    clean
}

/// Return a privacy-sanitized copy of a `BenchRun` for HTTP/MCP responses and offline HTML export
/// (strips `session_key`, redacts URLs/IPs/paths in `notes`, `tags`, and `extras`).
pub fn sanitize_bench_run(r: &BenchRun) -> BenchRun {
    let mut clean = r.clone();
    clean.session_key = String::new();
    clean.notes = sanitize_note(&r.notes);
    clean.tags = sanitize_tags(&r.tags);
    clean.extras = sanitize_extras(&r.extras);
    clean
}

/// Return a privacy-sanitized copy of a `BenchRunDetail` (run + every point's extras).
pub fn sanitize_bench_detail(d: &BenchRunDetail) -> BenchRunDetail {
    BenchRunDetail {
        run: sanitize_bench_run(&d.run),
        points: d.points.iter().map(sanitize_point).collect(),
    }
}

/// Render a Markdown comparison table for multiple runs — one column per run.
/// JS parity: `toComparisonMarkdown` in `web/src/lib/benchExport.js`.
pub fn to_comparison_markdown(details: &[BenchRunDetail]) -> String {
    let runs: Vec<&BenchRunDetail> = details.iter().filter(|d| !d.run.model.is_empty()).collect();
    if runs.len() < 2 {
        return String::new();
    }

    // Table cells must not contain pipes or line breaks; sanitize like to_reddit_markdown.
    fn cell(raw: &str) -> String {
        sanitize_inline_text(&raw.replace(['|', '\r', '\n'], " "))
    }
    fn cell_or_dash(raw: &str) -> String {
        let c = cell(raw);
        if c.is_empty() {
            "-".to_string()
        } else {
            c
        }
    }

    let multi_hw = {
        let mut seen = std::collections::HashSet::new();
        for d in &runs {
            let key = if !d.run.hardware_fingerprint.is_empty() {
                d.run.hardware_fingerprint.clone()
            } else {
                d.run.hardware_label.clone()
            };
            if !key.is_empty() {
                seen.insert(key);
            }
        }
        seen.len() > 1 || runs.iter().any(|d| d.run.source == "imported_json")
    };

    let headers: Vec<String> = runs
        .iter()
        .map(|d| {
            let r = &d.run;
            let tag = if !r.quant.is_empty() {
                format!("{} ({})", cell(&r.model), cell(&r.quant))
            } else {
                cell(&r.model)
            };
            let suffix = if multi_hw && !r.hardware_label.is_empty() {
                cell(&r.hardware_label)
            } else {
                engine_display_name(&r.engine)
            };
            format!("{tag} — {suffix}")
        })
        .collect();

    let any_has_cache = runs.iter().any(|d| d.run.cache_hit_pct.is_some());
    let any_has_temp = runs.iter().any(|d| d.run.peak_temp_c.is_some());
    let any_has_tok_w = runs.iter().any(|d| d.run.tok_per_watt.is_some());
    let any_has_ttfa = runs.iter().any(|d| d.run.ttfa_ms.is_some());
    let any_has_backend = runs.iter().any(|d| {
        d.run
            .extras
            .get("metadata")
            .and_then(|m| m.get("backend"))
            .and_then(|v| v.as_str())
            .is_some()
    });

    // Helper: read a string field from extras.metadata.
    let meta_str = |d: &BenchRunDetail, key: &str| -> Option<String> {
        d.run
            .extras
            .get("metadata")
            .and_then(|m| m.get(key))
            .and_then(|v| v.as_str())
            .map(str::to_string)
    };

    let mut rows: Vec<(&str, Vec<String>)> = vec![
        (
            "Engine",
            runs.iter()
                .map(|d| {
                    let r = &d.run;
                    let mut s = engine_display_name(&r.engine);
                    if !r.engine_version.is_empty() {
                        s.push(' ');
                        s.push_str(&cell(&r.engine_version));
                    }
                    s
                })
                .collect(),
        ),
        (
            "Quant",
            runs.iter().map(|d| cell_or_dash(&d.run.quant)).collect(),
        ),
        (
            "KV cache",
            runs.iter()
                .map(|d| {
                    let kv = cell_or_dash(&d.run.kv_quant);
                    match meta_str(d, "kv_quant_v") {
                        Some(kv_v) if !kv_v.is_empty() => {
                            let kv_base = if d.run.kv_quant.is_empty() {
                                "?".to_string()
                            } else {
                                cell(&d.run.kv_quant)
                            };
                            cell_or_dash(&format!("{kv_base}/{kv_v}"))
                        }
                        _ => kv,
                    }
                })
                .collect(),
        ),
    ];
    if any_has_backend {
        rows.push((
            "Backend",
            runs.iter()
                .map(|d| {
                    meta_str(d, "backend")
                        .map(|b| cell(&b))
                        .unwrap_or_else(|| "-".to_string())
                })
                .collect(),
        ));
    }
    rows.extend([
        (
            "Decode (t/s)",
            runs.iter().map(|d| fmt_tps(d.run.tg_tps, None)).collect(),
        ),
        (
            "Prefill (t/s)",
            runs.iter().map(|d| fmt_tps(d.run.pp_tps, None)).collect(),
        ),
        ("TTFT", runs.iter().map(|d| fmt_ms(d.run.ttft_ms)).collect()),
    ]);
    if any_has_ttfa {
        rows.push((
            "First answer",
            runs.iter().map(|d| fmt_ms(d.run.ttfa_ms)).collect(),
        ));
    }
    rows.push((
        "Peak VRAM",
        runs.iter().map(|d| fmt_gb(d.run.peak_vram_bytes)).collect(),
    ));
    if any_has_tok_w {
        rows.push((
            "tok/W",
            runs.iter()
                .map(|d| match d.run.tok_per_watt {
                    Some(w) if w.is_finite() => format!("{w:.2}"),
                    _ => "-".to_string(),
                })
                .collect(),
        ));
    }
    if any_has_cache {
        rows.push((
            "Cache hit",
            runs.iter().map(|d| fmt_pct(d.run.cache_hit_pct)).collect(),
        ));
    } else if any_has_temp {
        rows.push((
            "Peak temp",
            runs.iter()
                .map(|d| match d.run.peak_temp_c {
                    Some(t) => format!("{t}°C"),
                    None => "-".to_string(),
                })
                .collect(),
        ));
    }
    if multi_hw {
        rows.push((
            "Hardware",
            runs.iter()
                .map(|d| cell_or_dash(&d.run.hardware_label))
                .collect(),
        ));
    }
    rows.push((
        "Suite",
        runs.iter().map(|d| cell_or_dash(&d.run.suite_id)).collect(),
    ));

    let mut lines = vec!["## Benchmark Comparison".to_string(), String::new()];
    lines.push(format!("| Metric | {} |", headers.join(" | ")));
    lines.push(format!(
        "| --- | {} |",
        headers
            .iter()
            .map(|_| "---")
            .collect::<Vec<_>>()
            .join(" | ")
    ));
    for (label, cells) in rows {
        lines.push(format!("| {label} | {} |", cells.join(" | ")));
    }
    lines.push(String::new());
    lines.push(format!("*Compared {} runs with GHNT.*", runs.len()));
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bench::BenchGpuInfo;

    /// Golden fixture shared verbatim with `web/test/bench.test.js` to enforce Rust <-> JS parity.
    pub fn golden_fixture_detail() -> BenchRunDetail {
        BenchRunDetail {
            run: BenchRun {
                id: "golden-run-001".to_string(),
                schema_version: BENCH_SCHEMA_VERSION.to_string(),
                ts: 1798286400, // 2026-12-26 12:00:00 UTC
                status: "completed".to_string(),
                source: "synthetic_runner".to_string(),
                timing_source: "client_sse".to_string(),
                suite_id: "standard".to_string(),
                suite_version: 1,
                import_hash: None,
                model: "mistral-5-nano-mxfp4".to_string(),
                quant: "MXFP4".to_string(),
                kv_quant: "fp8".to_string(),
                flash_attn: Some(true),
                context_len: Some(262_144),
                engine: "basalt".to_string(),
                engine_version: "0.10.0".to_string(),
                speculative_mode: String::new(),
                harness: "none".to_string(),
                session_key: String::new(),
                hardware_fingerprint: "a1b2c3d4e5f60708".to_string(),
                hardware_label: "RTX 5080 16GB".to_string(),
                gpus: vec![BenchGpuInfo {
                    name: "NVIDIA GeForce RTX 5080".to_string(),
                    vram_bytes: Some(16 * 1024 * 1024 * 1024),
                }],
                cpu_model: "AMD Ryzen 9 9950X".to_string(),
                ram_total_bytes: 64 * 1024 * 1024 * 1024,
                os_arch: "linux-x86_64".to_string(),
                pp_tps: Some(2380.0),
                pp_stddev: Some(45.0),
                tg_tps: Some(89.6),
                tg_stddev: Some(1.2),
                ttft_ms: Some(412),
                ttfa_ms: Some(1840),
                cache_hit_pct: Some(96.4),
                warm_ttft_ms: Some(145),
                peak_vram_bytes: Some(15_891_378_995), // 14.8 GB
                peak_ram_bytes: Some(48 * 1024 * 1024 * 1024),
                peak_temp_c: Some(62),
                avg_power_w: Some(218.0),
                tok_per_watt: Some(0.41),
                duration_ms: Some(68_200),
                notes: "stock clocks".to_string(),
                tags: vec![],
                extras: json!({ "reasoning_mode": "default" }),
            },
            points: vec![
                BenchPoint {
                    seq: 0,
                    label: "pp512".to_string(),
                    target_depth: 512,
                    prompt_depth: 518,
                    gen_tokens: 256,
                    cold_vs_warm: "cold".to_string(),
                    reps: 3,
                    pp_tps: Some(2640.0),
                    pp_stddev: Some(38.0),
                    tg_tps: Some(92.4),
                    tg_stddev: Some(0.8),
                    ttft_ms: Some(196),
                    ttfa_ms: Some(1420),
                    cache_hit_pct: Some(0.0),
                    peak_vram_bytes: Some(15_891_378_995),
                    avg_power_w: Some(215.0),
                    tok_per_watt: Some(0.43),
                    duration_ms: Some(9_200),
                    finish: "stop".to_string(),
                    extras: json!({ "ttfa_truncated": false }),
                },
                BenchPoint {
                    seq: 1,
                    label: "pp8192 (warm)".to_string(),
                    target_depth: 8192,
                    prompt_depth: 8204,
                    gen_tokens: 256,
                    cold_vs_warm: "warm".to_string(),
                    reps: 1,
                    pp_tps: Some(3120.0),
                    pp_stddev: None,
                    tg_tps: Some(86.8),
                    tg_stddev: None,
                    ttft_ms: Some(145),
                    ttfa_ms: None,
                    cache_hit_pct: Some(96.4),
                    peak_vram_bytes: Some(15_891_378_995),
                    avg_power_w: Some(220.0),
                    tok_per_watt: Some(0.39),
                    duration_ms: Some(3_100),
                    finish: "length".to_string(),
                    extras: json!({ "ttfa_truncated": true }),
                },
            ],
        }
    }

    #[test]
    fn golden_reddit_markdown_matches_contract() {
        let md = to_reddit_markdown(&golden_fixture_detail());
        let expected = "\
**mistral-5-nano-mxfp4** (MXFP4, fp8 KV, 256K ctx, FA on)
**Engine:** Basalt 0.10.0 (Direct), **Hardware:** RTX 5080 16GB, 64GB RAM
**Suite:** standard v1, **Date:** 2026-12-26 UTC

| Depth | Prefill (t/s) | Decode (t/s) | TTFT | First ans | Cache | Peak VRAM |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| pp512 | 2,640 ± 38 | 92.4 ± 0.8 | 196 ms | 1.42 s | 0.0% | 14.8 GB |
| pp8192 (warm) | 3,120 | 86.8 | 145 ms | >budget | 96.4% | 14.8 GB |

*Measured with GHNT (client SSE timing, temp=0.2, seed=42). Note: stock clocks*";
        assert_eq!(md, expected);
        assert!(
            !md.contains('·'),
            "Reddit markdown must never contain middots"
        );
        // Verify <= 7 columns
        let header_line = md.lines().find(|l| l.starts_with("| Depth")).unwrap();
        let cols = header_line.matches('|').count() - 1;
        assert!(cols <= 7, "expected <= 7 columns, got {cols}");
    }

    #[test]
    fn portable_json_strips_sensitive_extras() {
        let mut d = golden_fixture_detail();
        d.run.session_key = "private-sess-999".to_string();
        d.run.notes =
            "tested on http://192.168.1.50:8081/v1 from /home/alice/models and C:\\Users\\bob\\m.gguf"
                .to_string();
        d.run.tags = vec![
            "stock".to_string(),
            "http://10.0.0.5:8080".to_string(),
            "/home/alice/tag".to_string(),
        ];
        d.run.extras = json!({
            "reasoning_mode": "no_think",
            "total_input_tokens": 4096,
            "target_url": "http://127.0.0.1:8081",
            "db_path": "/home/secret/ghnt.db",
            "client_ip": "192.168.1.50",
            "auth_token": "tok-abc",
            "error": "pp512 rep 1 failed: error sending request for url (http://192.168.1.50:8081/v1/chat/completions): tcp connect error (192.168.1.50:8081)",
            "skipped_points": [
                { "label": "pp32768", "reason": "context overflow on http://10.0.0.9:8081 /var/log/x" }
            ],
            "nested": {
                "api_key": "sk-secret",
                "info": "ok from 192.168.1.9"
            }
        });
        d.points[0].extras = json!({
            "ttfa_truncated": false,
            "target_host": "internal.lan",
            "detail": "from https://user:pass@lan.box:8081/v1"
        });
        let j = to_portable_json(&d);
        let text = j.to_string();
        assert!(!text.contains("127.0.0.1"));
        assert!(!text.contains("192.168.1.50"));
        assert!(!text.contains("192.168.1.9"));
        assert!(!text.contains("10.0.0.5"));
        assert!(!text.contains("10.0.0.9"));
        assert!(!text.contains("/home/secret"));
        assert!(!text.contains("/home/alice"));
        assert!(!text.contains("C:\\\\Users"));
        assert!(!text.contains("internal.lan"));
        assert!(!text.contains("user:pass@lan.box"));
        assert!(!text.contains("sk-secret"));
        assert!(!text.contains("tok-abc"));
        assert!(!text.contains("private-sess-999"));
        assert_eq!(j["schema_version"], BENCH_SCHEMA_VERSION);
        assert_eq!(j["extras"]["reasoning_mode"], "no_think");
        assert_eq!(j["extras"]["total_input_tokens"], 4096);
        assert_eq!(j["extras"]["skipped_points"][0]["label"], "pp32768");
        assert_eq!(j["tags"], json!(["stock"]));

        let md = to_reddit_markdown(&d);
        assert!(!md.contains("192.168.1.50"));
        assert!(!md.contains("/home/alice"));
        assert!(!md.contains("C:\\Users"));

        let clean = sanitize_bench_detail(&d);
        assert!(clean.run.session_key.is_empty());
        assert!(!clean.run.notes.contains("192.168.1.50"));
        assert!(!clean.points[0].extras.to_string().contains("internal.lan"));
    }

    /// Parity fixture shared verbatim with `web/test/bench.test.js`
    /// (`toComparisonMarkdown builds a comparison table for multiple runs`).
    #[test]
    fn reddit_markdown_metadata_line_matches_js_parity() {
        let mut d = golden_fixture_detail();
        d.run.extras["metadata"] = json!({
            "backend": "CUDA",
            "driver_version": "550.54.14",
            "kv_quant_v": "q4_0",
            "tensor_parallel": 2,
            "pipeline_parallel": 1,
            "n_batch": 512,
            "params_total": 35_000_000_000i64,
            "params_active": 3_000_000_000i64,
            "model_size_bytes": 20_000_000_000i64,
            "power_limit_w": 360.0,
            "sm_clock_mhz": 2640,
        });
        let md = to_reddit_markdown(&d);
        // Shared verbatim with `toRedditMarkdown renders the metadata summary line`
        // in `web/test/bench.test.js`.
        let expected = "**Meta:** CUDA, driver 550.54.14, KV fp8/q4_0, TP2, PP1, n_batch 512, 35B (3B active), 18.6 GB, 4.57 bpw, cap 360 W, 2640 MHz";
        assert!(md.contains(expected), "missing meta line:\n{md}");
        // Runs without metadata keep byte-identical golden output.
        let plain = to_reddit_markdown(&golden_fixture_detail());
        assert!(!plain.contains("**Meta:**"));
    }

    #[test]
    fn comparison_markdown_matches_js_parity_fixture() {
        let mut a = golden_fixture_detail();
        a.run.id = "a".to_string();
        a.run.model = "model-a".to_string();
        a.run.quant = "Q4_K_M".to_string();
        a.run.engine = "llamacpp".to_string();
        a.run.engine_version = String::new();
        a.run.tg_tps = Some(45.2);
        a.run.pp_tps = Some(1200.0);
        a.run.ttft_ms = Some(450);
        a.run.ttfa_ms = None;
        a.run.peak_vram_bytes = Some(24 * 1024 * 1024 * 1024);
        a.run.tok_per_watt = Some(0.21);
        a.run.cache_hit_pct = None;
        a.run.peak_temp_c = None;
        a.run.hardware_fingerprint = "fp-a".to_string();
        a.run.hardware_label = "GPU A".to_string();

        let mut b = golden_fixture_detail();
        b.run.id = "b".to_string();
        b.run.model = "model-b".to_string();
        b.run.quant = "Q8_0".to_string();
        b.run.engine = "ollama".to_string();
        b.run.engine_version = String::new();
        b.run.tg_tps = Some(32.1);
        b.run.pp_tps = Some(850.0);
        b.run.ttft_ms = Some(620);
        b.run.ttfa_ms = None;
        b.run.peak_vram_bytes = Some(18 * 1024 * 1024 * 1024);
        b.run.tok_per_watt = Some(0.15);
        b.run.cache_hit_pct = None;
        b.run.peak_temp_c = None;
        b.run.hardware_fingerprint = "fp-b".to_string();
        b.run.hardware_label = "GPU B".to_string();

        let md = to_comparison_markdown(&[a, b]);
        let expected = "## Benchmark Comparison\n\
                        \n\
                        | Metric | model-a (Q4_K_M) — GPU A | model-b (Q8_0) — GPU B |\n\
                        | --- | --- | --- |\n\
                        | Engine | llama.cpp | Ollama |\n\
                        | Quant | Q4_K_M | Q8_0 |\n\
                        | KV cache | fp8 | fp8 |\n\
                        | Decode (t/s) | 45.2 | 32.1 |\n\
                        | Prefill (t/s) | 1,200 | 850.0 |\n\
                        | TTFT | 450 ms | 620 ms |\n\
                        | Peak VRAM | 24.0 GB | 18.0 GB |\n\
                        | tok/W | 0.21 | 0.15 |\n\
                        | Hardware | GPU A | GPU B |\n\
                        | Suite | standard | standard |\n\
                        \n\
                        *Compared 2 runs with GHNT.*";
        assert_eq!(md, expected);

        assert_eq!(to_comparison_markdown(&[]), "");
        assert_eq!(to_comparison_markdown(&[golden_fixture_detail()]), "");
    }

    #[test]
    fn comparison_markdown_sanitizes_table_cells() {
        let mut a = golden_fixture_detail();
        a.run.model = "ev|il\nmodel".to_string();
        a.run.quant = String::new();
        a.run.ttfa_ms = None;
        a.run.cache_hit_pct = None;
        a.run.peak_temp_c = None;
        let mut b = golden_fixture_detail();
        b.run.model = "other".to_string();
        b.run.ttfa_ms = None;
        b.run.cache_hit_pct = None;
        b.run.peak_temp_c = None;
        let md = to_comparison_markdown(&[a, b]);
        // Pipes and line breaks never reach the table structure.
        assert!(!md.contains("ev|il"));
        assert!(md.contains("ev il model"));
        let table_lines: Vec<&str> = md.lines().filter(|l| l.starts_with('|')).collect();
        // Two run columns + label = 3 cells per row -> exactly 4 pipe characters.
        for line in &table_lines {
            assert_eq!(line.matches('|').count(), 4, "row malformed: {line}");
        }
    }
}
