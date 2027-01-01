// Shared Reddit/GitHub Markdown formatter & portable `ghnt_bench_v1` JSON exporter.
// Formatting rules here MUST stay byte-for-byte identical with `crates/ghnt/src/bench/export.rs`.

export const BENCH_SCHEMA_VERSION = 'ghnt_bench_v1';

export function engineDisplayName(raw) {
  const s = String(raw || '').trim();
  switch (s.toLowerCase()) {
    case 'basalt':
    case 'strata':
      return 'Basalt';
    case 'ollama':
      return 'Ollama';
    case 'llamacpp':
    case 'llama.cpp':
    case 'llama':
      return 'llama.cpp';
    case 'ik_llama':
    case 'ik-llama':
    case 'ik_llama.cpp':
      return 'ik_llama.cpp';
    case 'vllm':
      return 'vLLM';
    case 'sglang':
      return 'SGLang';
    case 'lmstudio':
    case 'lm-studio':
      return 'LM Studio';
    case 'mlx':
    case 'mlx_lm':
    case 'mlx-lm':
      return 'mlx-lm';
    case 'koboldcpp':
    case 'kobold':
      return 'KoboldCpp';
    case 'tabbyapi':
    case 'tabby':
    case 'exllama':
    case 'exllamav2':
    case 'exllamav3':
      return 'TabbyAPI';
    case 'ktransformers':
    case 'ktransformer':
      return 'ktransformers';
    case '':
      return 'Unknown';
    default:
      return s;
  }
}

export function fmtCtx(ctx) {
  if (ctx == null || !Number.isFinite(ctx) || ctx <= 0) return '';
  if (ctx >= 1024) {
    return `${Math.round(ctx / 1024)}K ctx`;
  }
  return `${Math.round(ctx)} ctx`;
}

export function fmtCommaInt(n) {
  const num = Math.round(Number(n));
  const neg = num < 0;
  const s = String(Math.abs(num));
  let out = '';
  for (let i = 0; i < s.length; i++) {
    const rem = s.length - i;
    if (i > 0 && rem % 3 === 0) out += ',';
    out += s[i];
  }
  return neg ? `-${out}` : out;
}

export function fmtTps(val, stddev = null) {
  if (val == null || !Number.isFinite(val)) return '-';
  const main = val >= 1000 ? fmtCommaInt(Math.round(val)) : val.toFixed(1);
  if (stddev != null && Number.isFinite(stddev) && stddev >= 0.05) {
    return val >= 1000
      ? `${main} ± ${fmtCommaInt(Math.round(stddev))}`
      : `${main} ± ${stddev.toFixed(1)}`;
  }
  return main;
}

export function fmtMs(val) {
  if (val == null || !Number.isFinite(val) || val < 0) return '-';
  const ms = Math.round(val);
  if (ms < 1000) return `${ms} ms`;
  return `${(ms / 1000).toFixed(2)} s`;
}

export function fmtTtfa(val, truncated = false) {
  if (truncated) return '>budget';
  return fmtMs(val);
}

export function fmtPct(val) {
  if (val == null || !Number.isFinite(val)) return '-';
  return `${val.toFixed(1)}%`;
}

export function fmtGb(bytes) {
  if (bytes == null || !Number.isFinite(bytes) || bytes <= 0) return '-';
  return `${(bytes / 1073741824).toFixed(1)} GB`;
}

function fmtDateUtc(ts) {
  if (ts == null || !Number.isFinite(ts)) return '1970-01-01';
  const d = new Date(ts * 1000);
  const y = d.getUTCFullYear();
  const m = String(d.getUTCMonth() + 1).padStart(2, '0');
  const day = String(d.getUTCDate()).padStart(2, '0');
  return `${y}-${m}-${day}`;
}

const UNIX_SENSITIVE_PREFIXES = [
  '/home/',
  '/users/',
  '/root/',
  '/tmp/',
  '/var/',
  '/etc/',
  '/opt/',
  '/mnt/',
];

const SENSITIVE_KEY_SEGMENTS = new Set([
  'ip',
  'ipaddr',
  'dir',
  'auth',
  'token',
  'header',
  'headers',
  'prompt',
  'completion',
  'message',
  'messages',
  'content',
]);

function looksLikeIpv4OrHostport(raw) {
  const eqIdx = raw.indexOf('=');
  const base = eqIdx >= 0 ? raw.slice(eqIdx + 1) : raw;
  const colonIdx = base.lastIndexOf(':');
  const candidate =
    colonIdx > 0 && /^\d+$/.test(base.slice(colonIdx + 1)) ? base.slice(0, colonIdx) : base;
  const parts = candidate.split('.');
  if (parts.length !== 4) return false;
  return parts.every((p) => /^\d{1,3}$/.test(p) && Number(p) <= 255);
}

function looksLikeSensitiveToken(tok) {
  const core = tok.replace(/^[()[\]{}<>"',;.]+|[()[\]{}<>"',;.]+$/g, '');
  if (!core) return false;
  const low = core.toLowerCase();
  if (low.includes('://')) return true;
  const eqIdx = low.indexOf('=');
  const val = eqIdx >= 0 ? low.slice(eqIdx + 1) : low;
  if (UNIX_SENSITIVE_PREFIXES.some((p) => low.startsWith(p) || val.startsWith(p))) {
    return true;
  }
  const rawVal = eqIdx >= 0 ? core.slice(eqIdx + 1) : core;
  if (rawVal.length >= 3 && /^[A-Za-z]:[\\/]/.test(rawVal)) {
    return true;
  }
  if (looksLikeIpv4OrHostport(core)) return true;
  const rawTrimmed = tok.replace(/^[()"',;]+|[()"',;]+$/g, '');
  if (rawTrimmed.startsWith('[') && rawTrimmed.includes(':') && rawTrimmed.includes(']')) {
    return true;
  }
  const atIdx = core.indexOf('@');
  if (atIdx > 0 && atIdx < core.length - 1 && core.slice(0, atIdx).includes(':')) {
    return true;
  }
  return false;
}

export function sanitizeInlineText(raw) {
  const kept = [];
  for (const tok of String(raw || '').trim().split(/\s+/)) {
    if (!tok || looksLikeSensitiveToken(tok)) continue;
    kept.push(tok);
  }
  // eslint-disable-next-line no-control-regex
  return kept.join(' ').replace(/[\x00-\x1f\x7f·]/g, '').trim();
}

function sanitizeNote(raw) {
  const stripped = String(raw || '').replace(/[\r\n*|]/g, ' ');
  return sanitizeInlineText(stripped);
}

function sanitizeTags(tags) {
  if (!Array.isArray(tags)) return [];
  return tags.map((t) => sanitizeInlineText(t)).filter(Boolean);
}

function isSensitiveExtrasKey(key) {
  const low = String(key || '').toLowerCase();
  if (
    low.includes('url') ||
    low.includes('host') ||
    low.includes('path') ||
    low.includes('key') ||
    low.includes('secret') ||
    low.includes('password') ||
    low.includes('passwd') ||
    low.includes('credential') ||
    low.includes('cookie')
  ) {
    return true;
  }
  return low.split(/[_.-]/).some((seg) => SENSITIVE_KEY_SEGMENTS.has(seg));
}

function sanitizeExtrasValue(val, depth) {
  if (depth >= 4) return undefined;
  if (val === null || typeof val === 'boolean') return val;
  if (typeof val === 'number') return Number.isFinite(val) ? val : undefined;
  if (typeof val === 'string') return sanitizeInlineText(val);
  if (Array.isArray(val)) {
    const out = [];
    for (const item of val) {
      const clean = sanitizeExtrasValue(item, depth + 1);
      if (clean !== undefined) out.push(clean);
    }
    return out;
  }
  if (typeof val === 'object') {
    const out = {};
    for (const [k, v] of Object.entries(val)) {
      if (isSensitiveExtrasKey(k)) continue;
      const clean = sanitizeExtrasValue(v, depth + 1);
      if (clean !== undefined) out[k] = clean;
    }
    return out;
  }
  return undefined;
}

function sanitizeExtras(extras) {
  if (!extras || typeof extras !== 'object' || Array.isArray(extras)) return {};
  return sanitizeExtrasValue(extras, 0) || {};
}

function sanitizePoint(p) {
  if (!p || typeof p !== 'object') return p;
  return {
    ...p,
    extras: sanitizeExtras(p.extras),
  };
}

function pointTtfaTruncated(p) {
  return Boolean(p?.extras?.ttfa_truncated);
}

export function toPortableJson(detail) {
  const r = detail || {};
  const points = Array.isArray(r.points) ? r.points : [];
  return {
    schema_version: BENCH_SCHEMA_VERSION,
    id: r.id || '',
    import_hash: r.import_hash || null,
    ts: r.ts || 0,
    status: r.status || 'completed',
    source: r.source || 'synthetic_runner',
    timing_source: r.timing_source || 'client_sse',
    suite_id: r.suite_id || 'standard',
    suite_version: r.suite_version ?? 1,
    model: r.model || '',
    quant: r.quant || '',
    kv_quant: r.kv_quant || '',
    flash_attn: r.flash_attn ?? null,
    context_len: r.context_len ?? null,
    engine: r.engine || '',
    engine_version: r.engine_version || '',
    speculative_mode: r.speculative_mode || '',
    harness: r.harness || 'none',
    hardware: {
      fingerprint: r.hardware_fingerprint || '',
      label: r.hardware_label || '',
      gpus: Array.isArray(r.gpus) ? r.gpus : [],
      cpu_model: r.cpu_model || '',
      ram_total_bytes: r.ram_total_bytes || 0,
      os_arch: r.os_arch || '',
    },
    summary: {
      pp_tps: r.pp_tps ?? null,
      pp_stddev: r.pp_stddev ?? null,
      tg_tps: r.tg_tps ?? null,
      tg_stddev: r.tg_stddev ?? null,
      ttft_ms: r.ttft_ms ?? null,
      ttfa_ms: r.ttfa_ms ?? null,
      cache_hit_pct: r.cache_hit_pct ?? null,
      warm_ttft_ms: r.warm_ttft_ms ?? null,
      peak_vram_bytes: r.peak_vram_bytes ?? null,
      peak_ram_bytes: r.peak_ram_bytes ?? null,
      peak_temp_c: r.peak_temp_c ?? null,
      avg_power_w: r.avg_power_w ?? null,
      tok_per_watt: r.tok_per_watt ?? null,
      duration_ms: r.duration_ms ?? null,
    },
    notes: sanitizeNote(r.notes),
    tags: sanitizeTags(r.tags),
    extras: sanitizeExtras(r.extras),
    points: points.map(sanitizePoint),
  };
}

export function toRedditMarkdown(detail) {
  const r = detail || {};
  const points = Array.isArray(r.points) ? r.points : [];

  const stackParts = [];
  if (r.quant && String(r.quant).trim()) stackParts.push(String(r.quant).trim());
  if (r.kv_quant && String(r.kv_quant).trim()) stackParts.push(`${String(r.kv_quant).trim()} KV`);
  if (r.context_len != null && r.context_len > 0) stackParts.push(fmtCtx(r.context_len));
  if (r.flash_attn != null) stackParts.push(r.flash_attn ? 'FA on' : 'FA off');
  if (r.speculative_mode && String(r.speculative_mode).trim()) {
    stackParts.push(String(r.speculative_mode).trim());
  }

  const line1 = stackParts.length
    ? `**${r.model}** (${stackParts.join(', ')})`
    : `**${r.model}**`;

  let engineStr = engineDisplayName(r.engine);
  if (r.engine_version && String(r.engine_version).trim()) {
    engineStr += ` ${String(r.engine_version).trim()}`;
  }
  const harnessStr = !r.harness || !String(r.harness).trim() || r.harness === 'none'
    ? 'Direct'
    : String(r.harness).trim();

  let hwStr = r.hardware_label && String(r.hardware_label).trim()
    ? String(r.hardware_label).trim()
    : 'Unknown hardware';
  if (r.ram_total_bytes != null && r.ram_total_bytes > 0) {
    const ramGb = Math.round(r.ram_total_bytes / 1073741824);
    if (ramGb > 0 && !hwStr.includes('RAM')) {
      hwStr += `, ${ramGb}GB RAM`;
    }
  }

  const line2 = `**Engine:** ${engineStr} (${harnessStr}), **Hardware:** ${hwStr}`;

  const dateUtc = fmtDateUtc(r.ts);
  const reasoningMode = String(r.extras?.reasoning_mode || 'default');
  let line3 = `**Suite:** ${r.suite_id} v${r.suite_version ?? 1}, **Date:** ${dateUtc} UTC`;
  if (reasoningMode && reasoningMode !== 'default') {
    line3 += `, **Reasoning:** ${reasoningMode}`;
  }

  const showTtfa = points.some((p) => {
    if (pointTtfaTruncated(p)) return true;
    if (p.ttft_ms != null && p.ttfa_ms != null) return Math.abs(p.ttfa_ms - p.ttft_ms) >= 50;
    return p.ttft_ms == null && p.ttfa_ms != null;
  });
  const showCache = points.some(
    (p) => p.cold_vs_warm !== 'cold' || (p.cache_hit_pct != null && p.cache_hit_pct > 0.05)
  );

  let colCount = 5;
  const incTtfa = showTtfa && colCount < 7;
  if (incTtfa) colCount += 1;
  const incCache = showCache && colCount < 7;
  if (incCache) colCount += 1;
  const incTokW = colCount < 7 && points.some((p) => p.tok_per_watt != null);

  const headers = ['Depth', 'Prefill (t/s)', 'Decode (t/s)', 'TTFT'];
  const aligns = ['---', '---:', '---:', '---:'];
  if (incTtfa) {
    headers.push('First ans');
    aligns.push('---:');
  }
  if (incCache) {
    headers.push('Cache');
    aligns.push('---:');
  }
  if (incTokW) {
    headers.push('Tok/W');
    aligns.push('---:');
  }
  headers.push('Peak VRAM');
  aligns.push('---:');

  // Issue #2: compact metadata summary (backend, driver, asymmetric KV, parallelism,
  // batching, model footprint, power envelope) when extras.metadata is present.
  // Golden fixtures carry no metadata, so their output is unchanged.
  const metaLine = (() => {
    const m = r.extras?.metadata;
    if (!m || typeof m !== 'object') return '';
    const parts = [];
    const fmtParams = (n) =>
      n >= 1e9 ? `${+(n / 1e9).toFixed(2)}B` : n >= 1e6 ? `${+(n / 1e6).toFixed(1)}M` : String(n);
    if (m.backend) parts.push(String(m.backend));
    if (m.driver_version) parts.push(`driver ${m.driver_version}`);
    if (m.kv_quant_v) parts.push(`KV ${r.kv_quant || '?'}/${m.kv_quant_v}`);
    if (m.split_mode) parts.push(`split ${m.split_mode}`);
    if (m.tensor_parallel != null) parts.push(`TP${m.tensor_parallel}`);
    if (m.pipeline_parallel != null) parts.push(`PP${m.pipeline_parallel}`);
    if (m.n_batch != null) parts.push(`n_batch ${m.n_batch}`);
    if (m.n_ubatch != null) parts.push(`n_ubatch ${m.n_ubatch}`);
    if (m.n_gpu_layers != null) parts.push(`${m.n_gpu_layers} GPU layers`);
    if (m.expert_slots != null || m.expert_total != null) {
      parts.push(`experts ${m.expert_slots ?? '?'}/${m.expert_total ?? '?'}`);
    }
    if (m.ram_experts_mib != null) parts.push(`CPU experts ${m.ram_experts_mib} MiB`);
    if (m.params_total != null) {
      parts.push(
        m.params_active != null
          ? `${fmtParams(m.params_total)} (${fmtParams(m.params_active)} active)`
          : fmtParams(m.params_total)
      );
    }
    if (m.model_size_bytes != null) {
      parts.push(fmtGb(m.model_size_bytes));
      // Derive bits-per-weight (bpw) when both size and param count are known.
      if (m.params_total != null && m.params_total > 0) {
        const bpw = (m.model_size_bytes * 8) / m.params_total;
        parts.push(`${bpw.toFixed(2)} bpw`);
      }
    }
    if (m.vram_parts) {
      // vram_parts values are stored in bytes; convert to MiB for display.
      const toMib = (n) => Math.round((Number(n) || 0) / 1048576);
      parts.push(
        `VRAM E${toMib(m.vram_parts.experts)}/K${toMib(m.vram_parts.kv)}/O${toMib(m.vram_parts.other)} MiB`
      );
    }
    if (m.power_limit_w != null) parts.push(`cap ${m.power_limit_w} W`);
    if (m.sm_clock_mhz != null) parts.push(`${m.sm_clock_mhz} MHz`);
    if (m.pcie_rx_mb != null || m.pcie_tx_mb != null) {
      parts.push(`PCIe ${m.pcie_rx_mb ?? '?'}/${m.pcie_tx_mb ?? '?'} MB/s`);
    }
    return parts.length ? `**Meta:** ${sanitizeNote(parts.join(', '))}` : '';
  })();

  const lines = [line1, line2, line3];
  if (metaLine) lines.push(metaLine);
  lines.push(
    '',
    `| ${headers.join(' | ')} |`,
    `| ${aligns.join(' | ')} |`,
  );

  for (const p of points) {
    // Concurrency: append c=N to the label only if not already present
    // (built-in concurrency points are labeled "c=2", "c=4", etc.).
    const conc = p.extras?.concurrency ?? 1;
    const label =
      conc > 1 && !String(p.label).includes(`c=${conc}`) ? `${p.label} (c=${conc})` : p.label;
    const tgVal =
      conc > 1 && p.extras?.aggregate_tg_tps != null
        ? p.extras.aggregate_tg_tps
        : p.tg_tps;
    const cells = [
      label,
      fmtTps(p.pp_tps, p.pp_stddev),
      fmtTps(tgVal, p.tg_stddev),
      fmtMs(p.ttft_ms),
    ];
    if (incTtfa) cells.push(fmtTtfa(p.ttfa_ms, pointTtfaTruncated(p)));
    if (incCache) cells.push(fmtPct(p.cache_hit_pct));
    if (incTokW) cells.push(p.tok_per_watt != null ? p.tok_per_watt.toFixed(2) : '-');
    cells.push(fmtGb(p.peak_vram_bytes));
    lines.push(`| ${cells.join(' | ')} |`);
  }

  const timingMap = {
    client_sse: 'client SSE timing',
    engine_native: 'engine native timing',
    proxy_log: 'proxy timing',
    proxy_sse: 'proxy SSE timing',
    demo_sim: 'simulated demo run',
  };
  const timingLabel = timingMap[r.timing_source] || String(r.timing_source || 'client SSE timing');
  const cleanNote = sanitizeNote(r.notes);
  const baseFoot =
    r.source === 'harness_session_capture'
      ? `Captured from real ${harnessStr} session with GHNT (${timingLabel}).`
      : r.source === 'harness_cli'
        ? `Measured with GHNT CLI harness runner (${harnessStr}, ${timingLabel}).`
        : r.source === 'imported_json'
          ? `Imported into GHNT (${timingLabel}).`
          : `Measured with GHNT (${timingLabel}, temp=0.2, seed=42).`;
  lines.push('');
  lines.push(cleanNote ? `*${baseFoot} Note: ${cleanNote}*` : `*${baseFoot}*`);

  return lines.join('\n');
}

/**
 * Build a Markdown comparison table for multiple benchmark runs.
 * Each run becomes a column; metrics become rows.
 */
export function toComparisonMarkdown(details) {
  const runs = (Array.isArray(details) ? details : []).filter((d) => d && d.model);
  if (runs.length < 2) return '';

  // Table cells must not contain pipes or line breaks; sanitize like toRedditMarkdown.
  const cell = (raw) => sanitizeInlineText(String(raw ?? '').replace(/[|\r\n]/g, ' '));

  const multiHw =
    new Set(runs.map((r) => r.hardware_fingerprint || r.hardware_label).filter(Boolean)).size > 1 ||
    runs.some((r) => r.source === 'imported_json');

  // Build column headers: "Model (quant) — engine"
  const headers = runs.map((r) => {
    const tag = r.quant ? `${cell(r.model)} (${cell(r.quant)})` : cell(r.model);
    const suffix = multiHw && r.hardware_label ? cell(r.hardware_label) : engineDisplayName(r.engine);
    return `${tag} — ${suffix}`;
  });

  // Collect which optional rows to show
  const anyHasCache = runs.some((r) => r.cache_hit_pct != null);
  const anyHasTemp = runs.some((r) => r.peak_temp_c != null);
  const anyHasTokW = runs.some((r) => r.tok_per_watt != null);
  const anyHasTtfa = runs.some((r) => r.ttfa_ms != null);
  const anyHasBackend = runs.some(
    (r) => r.extras?.metadata?.backend != null && String(r.extras.metadata.backend).trim() !== ''
  );

  // Helper: read a string field from extras.metadata.
  const metaStr = (r, key) => {
    const v = r.extras?.metadata?.[key];
    return v != null ? String(v) : null;
  };

  const rows = [
    ['Engine', (r) => engineDisplayName(r.engine) + (r.engine_version ? ` ${cell(r.engine_version)}` : '')],
    ['Quant', (r) => cell(r.quant) || '-'],
    [
      'KV cache',
      (r) => {
        const kvV = metaStr(r, 'kv_quant_v');
        if (kvV && kvV.trim() !== '') {
          const kvBase = r.kv_quant ? cell(r.kv_quant) : '?';
          return cell(`${kvBase}/${kvV}`) || '-';
        }
        return cell(r.kv_quant) || '-';
      },
    ],
  ];
  if (anyHasBackend) {
    rows.push(['Backend', (r) => {
      const b = metaStr(r, 'backend');
      return b ? cell(b) : '-';
    }]);
  }
  rows.push(
    ['Decode (t/s)', (r) => fmtTps(r.tg_tps)],
    ['Prefill (t/s)', (r) => fmtTps(r.pp_tps)],
    ['TTFT', (r) => fmtMs(r.ttft_ms)],
  );
  if (anyHasTtfa) {
    rows.push(['First answer', (r) => fmtMs(r.ttfa_ms)]);
  }
  rows.push(['Peak VRAM', (r) => fmtGb(r.peak_vram_bytes)]);
  if (anyHasTokW) {
    rows.push(['tok/W', (r) => (r.tok_per_watt != null ? r.tok_per_watt.toFixed(2) : '-')]);
  }
  if (anyHasCache) {
    rows.push(['Cache hit', (r) => fmtPct(r.cache_hit_pct)]);
  } else if (anyHasTemp) {
    rows.push(['Peak temp', (r) => (r.peak_temp_c != null ? `${r.peak_temp_c}°C` : '-')]);
  }
  if (multiHw) {
    rows.push(['Hardware', (r) => cell(r.hardware_label) || '-']);
  }
  rows.push(['Suite', (r) => cell(r.suite_id) || '-']);

  const lines = ['## Benchmark Comparison', ''];
  lines.push(`| Metric | ${headers.join(' | ')} |`);
  lines.push(`| --- | ${headers.map(() => '---').join(' | ')} |`);
  for (const [label, getter] of rows) {
    const cells = runs.map((r) => getter(r));
    lines.push(`| ${label} | ${cells.join(' | ')} |`);
  }
  lines.push('');
  lines.push(`*Compared ${runs.length} runs with GHNT.*`);

  return lines.join('\n');
}
