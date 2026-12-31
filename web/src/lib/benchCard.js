// Pure client-side strict-CSP 1200x630 (2x HiDPI 2400x1260) Canvas + Path2D PNG stat card.
// Zero CDN, zero external images, zero middots. Uses loaded GHNT Display / system sans fallback.

import {
  engineDisplayName,
  fmtCtx,
  fmtGb,
  fmtMs,
  fmtPct,
  fmtTps,
  fmtTtfa,
  sanitizeInlineText,
} from './benchExport.js';
import { fmtDurMs } from './format.js';

const CARD_W = 1200;
const CARD_H = 630;
const DPR = 2;

const PALETTES = {
  dark: {
    bg: '#080c14',
    surface: '#101724',
    surface2: '#162032',
    surfaceAlt: '#1c283e',
    border: '#283852',
    divider: '#223149',
    fg: '#f2f7ff',
    fg2: '#cbd9eb',
    muted: '#93a9c4',
    accent: '#54b8ff',
    gen: '#3dd69d',
    read: '#54b8ff',
    cache: '#3fd3cc',
    cacheBg: 'rgba(63, 211, 204, 0.13)',
    warn: '#f0b84c',
    warnBg: 'rgba(240, 184, 76, 0.15)',
    grid: '#24334b',
  },
  light: {
    bg: '#eaf1f9',
    surface: '#ffffff',
    surface2: '#edf3fa',
    surfaceAlt: '#e1ebf7',
    border: '#c4d3e6',
    divider: '#d5e0ee',
    fg: '#0c1726',
    fg2: '#2a3d56',
    muted: '#50647d',
    accent: '#135cc4',
    gen: '#0c7752',
    read: '#135cc4',
    cache: '#0c6f78',
    cacheBg: 'rgba(12, 111, 120, 0.11)',
    warn: '#9c5b00',
    warnBg: 'rgba(156, 91, 0, 0.12)',
    grid: '#d3dfed',
  },
};

export function fmtDepthShort(tok) {
  if (tok == null || !Number.isFinite(tok)) return '';
  if (tok >= 1024 && tok % 1024 === 0) return `${tok / 1024}K`;
  if (tok >= 1000) {
    const k = tok / 1000;
    return `${Math.abs(k - Math.round(k)) < 0.05 ? Math.round(k) : k.toFixed(1)}K`;
  }
  return String(Math.round(tok));
}

function fmtDateUtc(ts) {
  if (!ts || !Number.isFinite(ts)) return '';
  return new Date(ts * 1000).toISOString().slice(0, 10);
}

function cleanCpuName(raw) {
  const s = sanitizeInlineText(raw);
  if (!s) return '';
  return s
    .replace(/\(R\)|\(TM\)|\(tm\)/gi, '')
    .replace(/\b\d+-Core\s+Processor\b/gi, '')
    .replace(/\bProcessor\b/gi, '')
    .replace(/\bCPU\b.*$/i, '')
    .replace(/\s+@\s+[\d.]+\s*[GM]Hz/gi, '')
    .replace(/\s{2,}/g, ' ')
    .trim();
}

function timingLabelShort(src) {
  switch (String(src || '').trim()) {
    case 'engine_native':
      return 'Engine native';
    case 'proxy_sse':
      return 'Proxy SSE';
    case 'proxy_log':
      return 'Proxy log';
    case 'demo_sim':
      return 'Demo';
    default:
      return 'Client SSE';
  }
}

function shortWarningLabel(code) {
  if (code === 'concurrent_traffic') return 'Concurrent load';
  if (code === 'thermal_throttle') return 'Thermal >=83°C';
  if (code === 'low_ram_headroom') return 'Low RAM';
  if (code === 'reasoning_budget') return 'Reasoning cap';
  return sanitizeInlineText(code);
}

function sampleTableRows(points, maxRows = 7) {
  if (points.length <= maxRows) return points;
  const warmOrParked = points.filter((p) => p.cold_vs_warm !== 'cold');
  const cold = points.filter((p) => p.cold_vs_warm === 'cold');
  const coldBudget = Math.max(2, maxRows - Math.min(warmOrParked.length, 2));
  const pickedCold = [];
  if (cold.length <= coldBudget) {
    pickedCold.push(...cold);
  } else {
    for (let i = 0; i < coldBudget; i++) {
      const idx = Math.round((i * (cold.length - 1)) / (coldBudget - 1));
      if (!pickedCold.includes(cold[idx])) pickedCold.push(cold[idx]);
    }
  }
  return [...pickedCold, ...warmOrParked.slice(0, maxRows - pickedCold.length)];
}

/** Build deterministic presentation data for the stat card (unit-testable without DOM Canvas). */
export function buildCardModel(detail) {
  const r = detail || {};
  const points = Array.isArray(r.points) ? r.points : [];
  const extras = r.extras && typeof r.extras === 'object' ? r.extras : {};

  // Stack & configuration chips (shown right under model name)
  const stack = [];
  if (r.quant) stack.push(String(r.quant).trim());
  if (r.kv_quant) stack.push(`${String(r.kv_quant).trim()} KV`);
  if (r.context_len) stack.push(fmtCtx(r.context_len));
  if (r.flash_attn != null) stack.push(r.flash_attn ? 'FA on' : 'FA off');
  if (r.speculative_mode) stack.push(sanitizeInlineText(r.speculative_mode));
  if (extras.reasoning_mode === 'no_think') stack.push('No-think');
  else if (extras.reasoning_mode === 'thinking') stack.push('Thinking');

  const warnings = Array.isArray(extras.validity_warnings)
    ? extras.validity_warnings.map(shortWarningLabel).filter(Boolean)
    : [];

  const engineStr = `${engineDisplayName(r.engine)}${r.engine_version ? ` ${String(r.engine_version).trim()}` : ''}`;
  const harnessStr = !r.harness || r.harness === 'none' ? 'Direct' : sanitizeInlineText(r.harness);
  const cpuShort = cleanCpuName(r.cpu_model);
  const ramTotalGb = r.ram_total_bytes > 0 ? Math.round(r.ram_total_bytes / 1073741824) : 0;
  const hwLabel = sanitizeInlineText(r.hardware_label) || 'Local machine';

  // Hardware parts for clean separated header line
  const hwParts = [`${engineStr} (${harnessStr})`, hwLabel];
  if (cpuShort && !hwLabel.toLowerCase().includes(cpuShort.toLowerCase())) {
    hwParts.push(cpuShort);
  }
  if (ramTotalGb > 0 && !hwLabel.includes('RAM')) {
    hwParts.push(`${ramTotalGb}GB RAM`);
  }
  if (r.os_arch) {
    hwParts.push(sanitizeInlineText(r.os_arch));
  }
  const hwStr = hwParts.slice(1).join(', ');

  // Cold & warm point analysis
  const coldDepths = points
    .filter((p) => p.cold_vs_warm === 'cold' && (p.tg_tps != null || p.pp_tps != null))
    .sort((a, b) => a.target_depth - b.target_depth);
  const warmPt = points.find((p) => p.cold_vs_warm === 'warm') || null;
  const parkedPt = points.find((p) => p.cold_vs_warm === 'parked') || null;

  const coldWithTg = coldDepths.filter((p) => p.tg_tps != null && Number.isFinite(p.tg_tps));
  const coldWithPp = coldDepths.filter((p) => p.pp_tps != null && Number.isFinite(p.pp_tps));
  const coldWithTtft = coldDepths.filter((p) => p.ttft_ms != null && Number.isFinite(p.ttft_ms));

  const peakTgPt = coldWithTg.length
    ? coldWithTg.reduce((best, p) => (p.tg_tps > best.tg_tps ? p : best), coldWithTg[0])
    : null;
  const minTgPt = coldWithTg.length
    ? coldWithTg.reduce((low, p) => (p.tg_tps < low.tg_tps ? p : low), coldWithTg[0])
    : null;
  const peakPpPt = coldWithPp.length
    ? coldWithPp.reduce((best, p) => (p.pp_tps > best.pp_tps ? p : best), coldWithPp[0])
    : null;
  const minTtftPt = coldWithTtft.length
    ? coldWithTtft.reduce((low, p) => (p.ttft_ms < low.ttft_ms ? p : low), coldWithTtft[0])
    : null;

  // Compute warm cache speedup against matching cold depth if available
  const warmTtft = r.warm_ttft_ms ?? warmPt?.ttft_ms ?? null;
  const cacheHit = r.cache_hit_pct ?? warmPt?.cache_hit_pct ?? null;
  let warmSpeedup = extras.agent_cache?.warm_speedup_x ?? null;
  if (warmSpeedup == null && warmTtft != null && warmTtft > 0) {
    const matchCold =
      (warmPt && coldWithTtft.find((p) => p.target_depth === warmPt.target_depth)) ||
      coldWithTtft[coldWithTtft.length - 1] ||
      null;
    const baseColdTtft = matchCold?.ttft_ms ?? r.ttft_ms ?? null;
    if (baseColdTtft != null && baseColdTtft > warmTtft) {
      warmSpeedup = Math.round((baseColdTtft / warmTtft) * 10) / 10;
    }
  }

  // Tile 1: Decode
  const decodeSub1 =
    peakTgPt && coldWithTg.length >= 2 && r.tg_tps != null && Math.abs(peakTgPt.tg_tps - r.tg_tps) >= 0.5
      ? `Peak ${fmtTps(peakTgPt.tg_tps)} at ${fmtDepthShort(peakTgPt.target_depth)}`
      : r.tg_stddev != null && r.tg_stddev >= 0.05
        ? `± ${r.tg_stddev.toFixed(1)} t/s`
        : '';
  const decodeSub2 =
    peakTgPt && coldWithTg.length >= 2 && r.tg_stddev != null && r.tg_stddev >= 0.05
      ? `± ${r.tg_stddev.toFixed(1)} t/s`
      : minTgPt && coldWithTg.length >= 2 && minTgPt !== peakTgPt
        ? `Min ${fmtTps(minTgPt.tg_tps)} at ${fmtDepthShort(minTgPt.target_depth)}`
        : '';

  // Tile 2: Prefill
  const ppLabel = extras.pp_tps_method === 'token_weighted_cold' ? 'Prefill (weighted)' : 'Prefill';
  const showPeakPp =
    peakPpPt && coldWithPp.length >= 2 && r.pp_tps != null && Math.abs(peakPpPt.pp_tps - r.pp_tps) >= 10;
  const ppSub1 = showPeakPp
    ? `Peak ${fmtTps(peakPpPt.pp_tps)} at ${fmtDepthShort(peakPpPt.target_depth)}`
    : r.pp_stddev != null && r.pp_stddev >= 0.05
      ? `± ${Math.round(r.pp_stddev)} t/s`
      : '';
  const ppSub2 =
    showPeakPp && r.pp_stddev != null && r.pp_stddev >= 0.05
      ? `± ${Math.round(r.pp_stddev)} t/s`
      : '';

  // Tile 3: Cold TTFT + First Answer
  const ttfaTrunc = Boolean(extras.ttfa_truncated);
  const showTtfa =
    ttfaTrunc || (r.ttfa_ms != null && (r.ttft_ms == null || Math.abs(r.ttfa_ms - r.ttft_ms) >= 50));
  const fastestColdTtft =
    minTtftPt && coldWithTtft.length >= 2 && r.ttft_ms != null && Math.abs(minTtftPt.ttft_ms - r.ttft_ms) >= 20
      ? `pp${minTtftPt.target_depth}: ${fmtMs(minTtftPt.ttft_ms)}`
      : minTtftPt && minTtftPt.target_depth > 0
        ? `At ${fmtDepthShort(minTtftPt.target_depth)} prompt`
        : '';
  const ttftSub1 = showTtfa ? `First ans ${fmtTtfa(r.ttfa_ms, ttfaTrunc)}` : fastestColdTtft;
  const ttftSub2 = showTtfa ? fastestColdTtft : '';

  // Tile 4: Warm Cache (when present) OR Depth Scaling retention (for cold sweeps)
  let tile4;
  if (cacheHit != null || warmTtft != null) {
    tile4 = {
      label: 'Warm Cache',
      value: cacheHit != null ? fmtPct(cacheHit) : fmtMs(warmTtft),
      sub: cacheHit != null && warmTtft != null ? `Warm TTFT ${fmtMs(warmTtft)}` : warmSpeedup >= 1.1 ? `${warmSpeedup.toFixed(1)}x faster` : '',
      sub2:
        cacheHit != null && warmTtft != null && warmSpeedup != null && warmSpeedup >= 1.1
          ? `${warmSpeedup.toFixed(1)}x faster vs cold`
          : parkedPt?.cache_hit_pct != null
            ? `Parked ${fmtPct(parkedPt.cache_hit_pct)}`
            : '',
      tone: 'cache',
    };
  } else if (coldWithTg.length >= 2 && coldWithTg[0].tg_tps > 0) {
    const first = coldWithTg[0];
    const last = coldWithTg[coldWithTg.length - 1];
    const retention = (last.tg_tps / first.tg_tps) * 100;
    tile4 = {
      label: 'Depth Scaling',
      value: `${retention.toFixed(0)}%`,
      sub: `${fmtDepthShort(first.target_depth)} to ${fmtDepthShort(last.target_depth)}`,
      sub2: `${fmtTps(first.tg_tps)} to ${fmtTps(last.tg_tps)} t/s`,
      tone: retention >= 80 ? 'gen' : 'fg',
    };
  } else {
    tile4 = {
      label: 'Duration',
      value: r.duration_ms ? fmtDurMs(r.duration_ms) : '—',
      sub: `${points.length} ${points.length === 1 ? 'point' : 'points'}`,
      sub2: timingLabelShort(r.timing_source),
      tone: 'fg',
    };
  }

  // Tile 5: Token Latency (ITL p50 / p95 / TPOT)
  const itl50 = extras.itl_p50_ms != null && Number.isFinite(extras.itl_p50_ms) ? extras.itl_p50_ms : null;
  const itl95 = extras.itl_p95_ms != null && Number.isFinite(extras.itl_p95_ms) ? extras.itl_p95_ms : null;
  const tpot = extras.tpot_ms != null && Number.isFinite(extras.tpot_ms) ? extras.tpot_ms : null;
  const derivedTpot = tpot ?? (r.tg_tps != null && r.tg_tps > 0 ? Math.round((1000 / r.tg_tps) * 10) / 10 : null);
  const tile5 = {
    label: 'Token Latency',
    value:
      itl50 != null
        ? `${itl50.toFixed(1)} ms`
        : derivedTpot != null
          ? `${derivedTpot.toFixed(1)} ms`
          : '—',
    sub:
      itl50 != null
        ? itl95 != null
          ? `p50 ITL, p95 ${itl95.toFixed(1)} ms`
          : 'p50 inter-token'
        : derivedTpot != null
          ? 'TPOT avg ms/tok'
          : '',
    sub2:
      itl50 != null && derivedTpot != null
        ? `TPOT ${derivedTpot.toFixed(1)} ms/tok`
        : r.duration_ms
          ? `Run ${fmtDurMs(r.duration_ms)}`
          : '',
    tone: 'fg',
  };

  // Tile 6: Memory, Power & Thermals
  const memParts = [];
  if (r.peak_ram_bytes != null && r.peak_ram_bytes > 0) memParts.push(`RAM ${fmtGb(r.peak_ram_bytes)}`);
  if (r.peak_temp_c != null) memParts.push(`${r.peak_temp_c}°C`);
  const pwrParts = [];
  if (r.avg_power_w != null && Number.isFinite(r.avg_power_w)) pwrParts.push(`${Math.round(r.avg_power_w)} W`);
  if (r.tok_per_watt != null && Number.isFinite(r.tok_per_watt)) pwrParts.push(`${r.tok_per_watt.toFixed(2)} tok/W`);
  const memLine = memParts.join(', ');
  const pwrLine = pwrParts.join(', ');
  const tile6 = {
    label: 'VRAM & Power',
    value: r.peak_vram_bytes != null ? fmtGb(r.peak_vram_bytes) : '—',
    sub: memLine || pwrLine,
    sub2: memLine ? pwrLine : '',
    tone: 'fg',
  };

  const tiles = [
    {
      label: 'Decode',
      value: r.tg_tps != null ? `${fmtTps(r.tg_tps)} t/s` : '—',
      sub: decodeSub1,
      sub2: decodeSub2,
      tone: 'gen',
    },
    {
      label: ppLabel,
      value: r.pp_tps != null ? `${fmtTps(r.pp_tps)} t/s` : '—',
      sub: ppSub1,
      sub2: ppSub2,
      tone: 'read',
    },
    {
      label: 'Cold TTFT',
      value: r.ttft_ms != null ? fmtMs(r.ttft_ms) : '—',
      sub: ttftSub1,
      sub2: ttftSub2,
      subTone: ttfaTrunc ? 'warn' : 'fg2',
      tone: 'fg',
    },
    tile4,
    tile5,
    tile6,
  ];

  // Extract cold depth series for the straight-line scaling charts, or all points for agent-cache
  const distinctDepths = new Set(coldDepths.map((p) => p.target_depth)).size;
  const isAgentCache = r.suite_id === 'agent-cache' && points.length >= 2;

  const chartPoints = isAgentCache
    ? points.map((p) => ({
        label: p.label.replace(/\s*\(.*\)/, ''),
        depth: p.target_depth,
        tg: p.tg_tps,
        pp: p.pp_tps,
        ttft: p.ttft_ms,
        cache: p.cache_hit_pct,
      }))
    : coldDepths.map((p) => ({
        label: fmtDepthShort(p.target_depth),
        depth: p.target_depth,
        tg: p.tg_tps,
        pp: p.pp_tps,
        ttft: p.ttft_ms,
        cache: p.cache_hit_pct,
      }));

  // Adaptive 5th column for the measured points table
  const hasCachePts = points.some(
    (p) => p.cold_vs_warm !== 'cold' || (p.cache_hit_pct != null && p.cache_hit_pct > 0.05)
  );
  const hasTtfaPts = points.some(
    (p) => Boolean(p.extras?.ttfa_truncated) || (p.ttfa_ms != null && (p.ttft_ms == null || Math.abs(p.ttfa_ms - p.ttft_ms) >= 50))
  );
  const hasTokWPts = points.some((p) => p.tok_per_watt != null);
  const extraCol = hasCachePts ? 'cache' : hasTtfaPts ? 'ttfa' : hasTokWPts ? 'tokW' : 'reps';
  const totalReps = points.reduce((s, p) => s + (Number(p.reps) || 1), 0);

  return {
    model: r.model || 'Unknown model',
    stack,
    warnings,
    engineStr,
    harnessStr,
    hwParts,
    hwStr,
    cpuShort,
    suiteLabel: `${r.suite_id || 'standard'} v${r.suite_version ?? 1}`,
    timingLabel: timingLabelShort(r.timing_source),
    dateUtc: fmtDateUtc(r.ts),
    durationLabel: r.duration_ms ? fmtDurMs(r.duration_ms) : '',
    notes: sanitizeInlineText(r.notes),
    tiles,
    isAgentCache,
    hasCurve: distinctDepths >= 2,
    chartPoints,
    points,
    tableRows: sampleTableRows(points, 7),
    extraCol,
    totalReps,
    agentCacheMeta: extras.agent_cache || null,
    warmSpeedup,
  };
}

function drawRoundedRect(ctx, x, y, w, h, r) {
  ctx.beginPath();
  ctx.roundRect(x, y, w, h, r);
}

function drawGhntLogo(ctx, x, y, size) {
  const s = size / 64;
  ctx.save();
  ctx.translate(x, y);
  ctx.scale(s, s);
  const oct = new Path2D('M20.5 6H43.5L58 20.5V43.5L43.5 58H20.5L6 43.5V20.5Z');
  ctx.fillStyle = '#162136';
  ctx.fill(oct);
  ctx.strokeStyle = '#38a0ff';
  ctx.lineWidth = 3.4;
  ctx.stroke(oct);

  const facets = [
    ['M32 15L49 32L32 32Z', '#52b6ff'],
    ['M32 15L15 32L32 32Z', '#b8e0ff'],
    ['M15 32L32 49L32 32Z', '#2578f5'],
    ['M49 32L32 49L32 32Z', '#1749b5'],
  ];
  for (const [d, col] of facets) {
    ctx.fillStyle = col;
    ctx.fill(new Path2D(d));
  }
  ctx.restore();
}

function fitText(ctx, text, maxWidth) {
  let str = String(text || '');
  if (maxWidth <= 0) return '';
  if (ctx.measureText(str).width <= maxWidth) return str;
  while (str.length > 2 && ctx.measureText(`${str}…`).width > maxWidth) {
    str = str.slice(0, -1);
  }
  return `${str}…`;
}

function drawChip(ctx, x, y, text, { bg, fg, font, h = 23, px = 9, r = 4 }) {
  ctx.font = font;
  const tw = ctx.measureText(text).width;
  const w = Math.ceil(tw + px * 2);
  drawRoundedRect(ctx, x, y, w, h, r);
  ctx.fillStyle = bg;
  ctx.fill();
  ctx.fillStyle = fg;
  ctx.textBaseline = 'middle';
  ctx.textAlign = 'left';
  ctx.fillText(text, x + px, y + h / 2 + 0.5);
  return w;
}

function niceBounds(vals, { anchorZero = false } = {}) {
  const valid = vals.filter((v) => v != null && Number.isFinite(v));
  if (!valid.length) return { lo: 0, hi: 100 };
  const minV = Math.min(...valid);
  const maxV = Math.max(...valid);
  if (maxV <= 0) return { lo: 0, hi: 1 };

  const spread = maxV - minV;
  const pad = Math.max(spread * 0.28, maxV * 0.05);
  let rawLo = anchorZero ? 0 : Math.max(0, minV - pad);
  let rawHi = maxV + pad;
  if (rawHi <= rawLo) {
    rawLo = 0;
    rawHi = maxV * 1.2;
  }
  const span = rawHi - rawLo;
  const rawStep = span / 2;
  const mag = 10 ** Math.floor(Math.log10(Math.max(rawStep, 1e-6)));
  const norm = rawStep / mag;
  const step =
    norm <= 1 ? 1 * mag : norm <= 1.5 ? 1.5 * mag : norm <= 2 ? 2 * mag : norm <= 2.5 ? 2.5 * mag : norm <= 5 ? 5 * mag : 10 * mag;
  const lo = anchorZero ? 0 : Math.max(0, Math.floor(rawLo / step) * step);
  const hi = Math.ceil(rawHi / step) * step;
  return hi > lo ? { lo, hi } : { lo: 0, hi: Math.ceil((maxV * 1.2) / step) * step };
}

export function renderBenchCard(canvas, detail, { theme = 'dark' } = {}) {
  if (!canvas || !detail) return;
  const p = PALETTES[theme === 'light' ? 'light' : 'dark'];
  const m = buildCardModel(detail);

  canvas.width = CARD_W * DPR;
  canvas.height = CARD_H * DPR;
  const ctx = canvas.getContext('2d');
  if (!ctx) return;

  ctx.save();
  ctx.scale(DPR, DPR);

  const sans = '"GHNT Display", -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif';
  const mono = 'ui-monospace, SFMono-Regular, Menlo, Consolas, monospace';

  // Background & single crisp outer frame
  ctx.fillStyle = p.bg;
  ctx.fillRect(0, 0, CARD_W, CARD_H);

  drawRoundedRect(ctx, 18, 18, CARD_W - 36, CARD_H - 36, 12);
  ctx.fillStyle = p.surface;
  ctx.fill();
  ctx.strokeStyle = p.border;
  ctx.lineWidth = 1.5;
  ctx.stroke();

  const padX = 40;
  const rightEdge = CARD_W - padX;
  const innerW = CARD_W - padX * 2;

  // ---- Band 1: Header ----
  // Top-right brand mark + suite/timing chips + date/duration
  ctx.textBaseline = 'top';
  ctx.textAlign = 'left';
  ctx.font = `700 22px ${sans}`;
  const brandW = ctx.measureText('GHNT').width;
  const markSize = 30;
  const markGap = 9;
  drawGhntLogo(ctx, rightEdge - brandW - markGap - markSize, 38, markSize);
  ctx.fillStyle = p.fg;
  ctx.fillText('GHNT', rightEdge - brandW, 42);

  // Suite + timing chips right-aligned
  const chipFont = `600 12.5px ${sans}`;
  ctx.font = chipFont;
  const timingW = Math.ceil(ctx.measureText(m.timingLabel).width + 16);
  const suiteW = Math.ceil(ctx.measureText(m.suiteLabel).width + 16);
  drawChip(ctx, rightEdge - timingW, 76, m.timingLabel, {
    bg: p.surface2,
    fg: p.muted,
    font: chipFont,
    h: 22,
    px: 8,
  });
  drawChip(ctx, rightEdge - timingW - 6 - suiteW, 76, m.suiteLabel, {
    bg: p.surfaceAlt,
    fg: p.fg2,
    font: chipFont,
    h: 22,
    px: 8,
  });

  // Date + duration right-aligned
  const metaRight = [m.dateUtc ? `${m.dateUtc} UTC` : '', m.durationLabel].filter(Boolean).join('   ');
  if (metaRight) {
    ctx.font = `500 13px ${mono}`;
    ctx.fillStyle = p.muted;
    ctx.textAlign = 'right';
    ctx.textBaseline = 'top';
    ctx.fillText(metaRight, rightEdge, 106);
    ctx.textAlign = 'left';
  }

  // Left: Model title
  ctx.fillStyle = p.fg;
  ctx.font = `700 31px ${sans}`;
  ctx.textBaseline = 'top';
  ctx.fillText(fitText(ctx, m.model, 820), padX, 36);

  // Left: Stack chips + warning chips
  let chipX = padX;
  const maxChipRight = rightEdge - timingW - suiteW - 28;
  for (const tag of m.stack) {
    ctx.font = `600 13px ${sans}`;
    const estW = Math.ceil(ctx.measureText(tag).width + 18);
    if (chipX + estW > maxChipRight) break;
    chipX += drawChip(ctx, chipX, 75, tag, {
      bg: p.surfaceAlt,
      fg: p.fg2,
      font: `600 13px ${sans}`,
      h: 23,
      px: 9,
    }) + 7;
  }
  for (const w of m.warnings.slice(0, 2)) {
    ctx.font = `600 12.5px ${sans}`;
    const estW = Math.ceil(ctx.measureText(w).width + 18);
    if (chipX + estW > maxChipRight) break;
    chipX += drawChip(ctx, chipX, 75, w, {
      bg: p.warnBg,
      fg: p.warn,
      font: `600 12.5px ${sans}`,
      h: 23,
      px: 9,
    }) + 7;
  }

  // Left: Engine + Hardware spec strip with subtle vertical hairline separators (no middots)
  const specY = 107;
  let specX = padX;
  const specMaxRight = rightEdge - (metaRight ? 230 : 20);
  ctx.font = `500 14px ${sans}`;
  ctx.textBaseline = 'top';
  m.hwParts.forEach((part, idx) => {
    const avail = specMaxRight - specX;
    if (avail < 48) return;
    if (idx > 0) {
      ctx.fillStyle = p.border;
      ctx.fillRect(Math.round(specX) + 7, specY + 2, 1, 13);
      specX += 16;
    }
    const txt = fitText(ctx, part, specMaxRight - specX);
    ctx.fillStyle = idx === 0 ? p.fg2 : p.muted;
    ctx.fillText(txt, specX, specY);
    specX += ctx.measureText(txt).width;
  });

  // ---- Band 2: 6 Compact High-Signal KPI Tiles ----
  const tileY = 140;
  const tileH = 108;
  const tileGap = 12;
  const tileW = (innerW - tileGap * (m.tiles.length - 1)) / m.tiles.length;

  m.tiles.forEach((t, idx) => {
    const tx = padX + idx * (tileW + tileGap);
    drawRoundedRect(ctx, tx, tileY, tileW, tileH, 8);
    ctx.fillStyle = p.surface2;
    ctx.fill();

    const textMax = tileW - 26;
    ctx.textBaseline = 'top';
    ctx.textAlign = 'left';

    ctx.fillStyle = p.muted;
    ctx.font = `600 12.5px ${sans}`;
    ctx.fillText(fitText(ctx, t.label, textMax), tx + 13, tileY + 12);

    ctx.fillStyle =
      t.tone === 'gen'
        ? p.gen
        : t.tone === 'read'
          ? p.read
          : t.tone === 'cache'
            ? p.cache
            : p.fg;
    ctx.font = `700 24px ${sans}`;
    ctx.fillText(fitText(ctx, t.value, textMax), tx + 13, tileY + 34);

    if (t.sub) {
      ctx.fillStyle = t.subTone === 'warn' ? p.warn : p.fg2;
      ctx.font = `600 12.5px ${sans}`;
      ctx.fillText(fitText(ctx, t.sub, textMax), tx + 13, tileY + 67);
    }

    if (t.sub2) {
      ctx.fillStyle = p.muted;
      ctx.font = `500 12px ${sans}`;
      ctx.fillText(fitText(ctx, t.sub2, textMax), tx + 13, tileY + 86);
    }
  });

  // ---- Band 3: Split Panel (Per-Depth Table + Scaling Visual) ----
  const splitY = 262;
  const splitH = 294;
  const splitGap = 14;
  const leftW = 638;
  const rightW = innerW - leftW - splitGap;
  const rightX = padX + leftW + splitGap;

  // Left panel: Measured points table
  drawRoundedRect(ctx, padX, splitY, leftW, splitH, 8);
  ctx.fillStyle = p.surface2;
  ctx.fill();
  drawPointsTable(ctx, m, padX, splitY, leftW, splitH, p, sans);

  // Right panel: Scaling charts / Agent cache bars / Telemetry
  drawRoundedRect(ctx, rightX, splitY, rightW, splitH, 8);
  ctx.fillStyle = p.surface2;
  ctx.fill();

  if (m.isAgentCache) {
    drawAgentCachePanel(ctx, m, rightX, splitY, rightW, splitH, p, sans);
  } else if (m.hasCurve && m.chartPoints.length >= 2) {
    drawDualScalingPanel(ctx, m, rightX, splitY, rightW, splitH, p, sans);
  } else {
    drawTelemetryPanel(ctx, detail, m, rightX, splitY, rightW, splitH, p, sans);
  }

  // ---- Band 4: Footer ----
  ctx.fillStyle = p.muted;
  ctx.font = `500 13px ${sans}`;
  ctx.textBaseline = 'bottom';
  ctx.textAlign = 'left';

  const baseFoot =
    detail.source === 'harness_session_capture'
      ? `Captured from real ${m.harnessStr} session with GHNT`
      : detail.source === 'harness_cli'
        ? `Measured with GHNT CLI harness (${m.harnessStr})`
        : detail.source === 'imported_json'
          ? `Imported benchmark into GHNT (${m.timingLabel})`
          : `Measured with GHNT (${m.timingLabel}, temp 0.2, seed 42)`;
  const footLeft = m.notes ? `${baseFoot}   Note: ${m.notes}` : baseFoot;
  ctx.fillText(fitText(ctx, footLeft, innerW - 220), padX, CARD_H - 34);

  const footRight = detail.id
    ? `ghnt_bench_v1   ${String(detail.id).slice(0, 8)}`
    : 'ghnt_bench_v1';
  ctx.font = `500 12.5px ${mono}`;
  ctx.textAlign = 'right';
  ctx.fillText(footRight, rightEdge, CARD_H - 34);

  ctx.restore();
}

function drawPointsTable(ctx, m, x, y, w, h, p, sans) {
  ctx.textBaseline = 'top';
  ctx.textAlign = 'left';

  ctx.fillStyle = p.fg;
  ctx.font = `600 14.5px ${sans}`;
  ctx.fillText('Measured points', x + 16, y + 14);

  const ptsCount = m.points.length;
  const shown = m.tableRows.length;
  const metaTxt =
    shown < ptsCount
      ? `${shown} of ${ptsCount} points   ${m.totalReps} reps`
      : `${ptsCount} ${ptsCount === 1 ? 'point' : 'points'}   ${m.totalReps} reps`;
  ctx.fillStyle = p.muted;
  ctx.font = `500 12.5px ${sans}`;
  ctx.textAlign = 'right';
  ctx.fillText(metaTxt, x + w - 16, y + 16);

  const extraHdr =
    m.extraCol === 'cache'
      ? 'Cache'
      : m.extraCol === 'ttfa'
        ? 'First ans'
        : m.extraCol === 'tokW'
          ? 'Tok/W'
          : 'Reps';

  const colX = {
    depth: x + 16,
    pp: x + 266,
    tg: x + 368,
    ttft: x + 452,
    extra: x + 544,
    vram: x + w - 16,
  };

  // Header row
  const hdrY = y + 44;
  ctx.fillStyle = p.muted;
  ctx.font = `600 12.5px ${sans}`;
  ctx.textAlign = 'left';
  ctx.fillText('Depth', colX.depth, hdrY);
  ctx.textAlign = 'right';
  ctx.fillText('Prefill (t/s)', colX.pp, hdrY);
  ctx.fillText('Decode (t/s)', colX.tg, hdrY);
  ctx.fillText('TTFT', colX.ttft, hdrY);
  ctx.fillText(extraHdr, colX.extra, hdrY);
  ctx.fillText('VRAM', colX.vram, hdrY);

  ctx.strokeStyle = p.divider;
  ctx.lineWidth = 1;
  ctx.beginPath();
  ctx.moveTo(x + 14, y + 64.5);
  ctx.lineTo(x + w - 14, y + 64.5);
  ctx.stroke();

  const rows = m.tableRows;
  if (!rows.length) {
    ctx.fillStyle = p.muted;
    ctx.font = `500 13.5px ${sans}`;
    ctx.textAlign = 'left';
    ctx.fillText('No per-depth measurements recorded.', x + 16, y + 84);
    return;
  }

  const availH = h - 78;
  const rowH = Math.min(46, Math.floor(availH / Math.max(rows.length, 1)));
  const fontSz = rowH >= 38 ? 14 : 13;
  const startY = y + 70;

  rows.forEach((pt, idx) => {
    const ry = startY + idx * rowH;
    const isWarm = pt.cold_vs_warm !== 'cold';

    if (isWarm) {
      drawRoundedRect(ctx, x + 10, ry + 1, w - 20, rowH - 3, 5);
      ctx.fillStyle = p.cacheBg;
      ctx.fill();
    } else if (idx % 2 === 1) {
      drawRoundedRect(ctx, x + 10, ry + 1, w - 20, rowH - 3, 5);
      ctx.fillStyle = p.surfaceAlt;
      ctx.fill();
    }

    const midY = ry + rowH / 2;
    ctx.textBaseline = 'middle';

    ctx.textAlign = 'left';
    ctx.fillStyle = isWarm ? p.cache : p.fg;
    ctx.font = `${isWarm ? '600' : '500'} ${fontSz}px ${sans}`;
    ctx.fillText(fitText(ctx, pt.label || fmtDepthShort(pt.target_depth), 148), colX.depth, midY);

    ctx.textAlign = 'right';
    ctx.fillStyle = p.read;
    ctx.font = `600 ${fontSz}px ${sans}`;
    ctx.fillText(pt.pp_tps != null ? fmtTps(pt.pp_tps) : '—', colX.pp, midY);

    ctx.fillStyle = p.gen;
    ctx.font = `700 ${fontSz}px ${sans}`;
    ctx.fillText(pt.tg_tps != null ? fmtTps(pt.tg_tps) : '—', colX.tg, midY);

    ctx.fillStyle = p.fg;
    ctx.font = `500 ${fontSz}px ${sans}`;
    ctx.fillText(pt.ttft_ms != null ? fmtMs(pt.ttft_ms) : '—', colX.ttft, midY);

    // Extra adaptive column
    const trunc = Boolean(pt.extras?.ttfa_truncated);
    if (m.extraCol === 'cache') {
      const hasHit = pt.cache_hit_pct != null && (isWarm || pt.cache_hit_pct > 0.05);
      ctx.fillStyle = hasHit ? p.cache : p.muted;
      ctx.font = `${hasHit ? '600' : '500'} ${fontSz}px ${sans}`;
      ctx.fillText(pt.cache_hit_pct != null ? fmtPct(pt.cache_hit_pct) : '—', colX.extra, midY);
    } else if (m.extraCol === 'ttfa') {
      ctx.fillStyle = trunc ? p.warn : p.fg2;
      ctx.font = `500 ${fontSz}px ${sans}`;
      ctx.fillText(trunc || pt.ttfa_ms != null ? fmtTtfa(pt.ttfa_ms, trunc) : '—', colX.extra, midY);
    } else if (m.extraCol === 'tokW') {
      ctx.fillStyle = p.fg2;
      ctx.font = `500 ${fontSz}px ${sans}`;
      ctx.fillText(pt.tok_per_watt != null ? pt.tok_per_watt.toFixed(2) : '—', colX.extra, midY);
    } else {
      ctx.fillStyle = p.muted;
      ctx.font = `500 ${fontSz}px ${sans}`;
      ctx.fillText(pt.reps != null ? String(pt.reps) : '—', colX.extra, midY);
    }

    ctx.fillStyle = p.fg2;
    ctx.font = `500 ${fontSz}px ${sans}`;
    ctx.fillText(pt.peak_vram_bytes != null ? fmtGb(pt.peak_vram_bytes) : '—', colX.vram, midY);
  });
}

function drawMiniLineChart(ctx, { pts, values, title, unit, color, x, y, w, h, showXLabels, p, sans, fmtVal }) {
  ctx.textBaseline = 'top';
  ctx.textAlign = 'left';
  ctx.fillStyle = p.fg2;
  ctx.font = `600 13.5px ${sans}`;
  ctx.fillText(title, x + 16, y + 10);

  if (unit) {
    ctx.fillStyle = p.muted;
    ctx.font = `500 12px ${sans}`;
    ctx.textAlign = 'right';
    ctx.fillText(unit, x + w - 16, y + 11);
  }

  const { lo, hi } = niceBounds(values, { anchorZero: false });
  const plotL = x + 64;
  const plotR = x + w - 26;
  const plotT = y + 36;
  const plotB = y + h - (showXLabels ? 26 : 12);
  const plotW = plotR - plotL;
  const plotH = Math.max(24, plotB - plotT);

  // 3 horizontal gridlines (bottom, middle, top)
  ctx.strokeStyle = p.grid;
  ctx.lineWidth = 1;
  ctx.fillStyle = p.muted;
  ctx.font = `500 12px ${sans}`;
  ctx.textAlign = 'right';
  ctx.textBaseline = 'middle';
  for (let i = 0; i <= 2; i++) {
    const frac = i / 2;
    const gy = Math.round(plotB - frac * plotH) + 0.5;
    ctx.beginPath();
    ctx.moveTo(plotL, gy);
    ctx.lineTo(plotR, gy);
    ctx.stroke();
    const tickVal = lo + frac * (hi - lo);
    ctx.fillText(fmtVal(tickVal), plotL - 8, gy);
  }

  // Straight line segments + square markers (never curved)
  const coords = pts
    .map((pt, idx) => {
      const v = values[idx];
      if (v == null || !Number.isFinite(v)) return null;
      const px = pts.length === 1 ? plotL + plotW / 2 : plotL + (idx / (pts.length - 1)) * plotW;
      const py = plotB - ((v - lo) / (hi - lo)) * plotH;
      return { px, py, v, label: pt.label };
    })
    .filter(Boolean);

  if (coords.length >= 2) {
    ctx.strokeStyle = color;
    ctx.lineWidth = 2.5;
    ctx.beginPath();
    coords.forEach((c, i) => {
      if (i === 0) ctx.moveTo(c.px, c.py);
      else ctx.lineTo(c.px, c.py);
    });
    ctx.stroke();
  }

  for (const c of coords) {
    ctx.fillStyle = color;
    ctx.fillRect(Math.round(c.px - 4), Math.round(c.py - 4), 8, 8);

    const lbl = fmtVal(c.v);
    ctx.fillStyle = p.fg;
    ctx.font = `600 12.5px ${sans}`;
    ctx.textAlign = 'center';
    ctx.textBaseline = 'bottom';
    const vw = ctx.measureText(lbl).width;
    const lx = Math.max(plotL + vw / 2, Math.min(plotR - vw / 2, c.px));
    const ly = c.py - 8 < plotT + 4 ? c.py + 20 : c.py - 7;
    ctx.fillText(lbl, lx, ly);
  }

  if (showXLabels) {
    ctx.fillStyle = p.muted;
    ctx.font = `600 12px ${sans}`;
    ctx.textAlign = 'center';
    ctx.textBaseline = 'top';
    pts.forEach((pt, idx) => {
      const px = pts.length === 1 ? plotL + plotW / 2 : plotL + (idx / (pts.length - 1)) * plotW;
      const xw = ctx.measureText(pt.label).width;
      const lx = Math.max(plotL + xw / 2, Math.min(plotR - xw / 2, px));
      ctx.fillText(pt.label, lx, plotB + 7);
    });
  }
}

function drawDualScalingPanel(ctx, m, x, y, w, h, p, sans) {
  const pts = m.chartPoints;
  const tgVals = pts.map((pt) => pt.tg);
  const ppVals = pts.map((pt) => pt.pp);
  const ttftVals = pts.map((pt) => pt.ttft);
  const hasPp = ppVals.some((v) => v != null && Number.isFinite(v));

  const topH = Math.floor(h / 2) - 4;
  drawMiniLineChart(ctx, {
    pts,
    values: tgVals,
    title: 'Decode scaling',
    unit: 't/s',
    color: p.gen,
    x,
    y,
    w,
    h: topH,
    showXLabels: false,
    p,
    sans,
    fmtVal: (v) => fmtTps(v),
  });

  // Divider between Decode and Prefill/TTFT mini-plots
  const divY = Math.round(y + topH + 3) + 0.5;
  ctx.strokeStyle = p.divider;
  ctx.lineWidth = 1;
  ctx.beginPath();
  ctx.moveTo(x + 14, divY);
  ctx.lineTo(x + w - 14, divY);
  ctx.stroke();

  const botY = y + topH + 6;
  const botH = h - topH - 6;
  if (hasPp) {
    drawMiniLineChart(ctx, {
      pts,
      values: ppVals,
      title: 'Prefill scaling',
      unit: 't/s',
      color: p.read,
      x,
      y: botY,
      w,
      h: botH,
      showXLabels: true,
      p,
      sans,
      fmtVal: (v) => fmtTps(v),
    });
  } else {
    drawMiniLineChart(ctx, {
      pts,
      values: ttftVals,
      title: 'Cold TTFT scaling',
      unit: 'latency',
      color: p.warn,
      x,
      y: botY,
      w,
      h: botH,
      showXLabels: true,
      p,
      sans,
      fmtVal: (v) => fmtMs(v),
    });
  }
}

function drawAgentCachePanel(ctx, m, x, y, w, h, p, sans) {
  ctx.textBaseline = 'top';
  ctx.textAlign = 'left';
  ctx.fillStyle = p.fg;
  ctx.font = `600 14.5px ${sans}`;
  ctx.fillText('Prefix cache latency (TTFT)', x + 16, y + 14);

  if (m.warmSpeedup != null && m.warmSpeedup >= 1.1) {
    const badge = `${m.warmSpeedup.toFixed(1)}x warm speedup`;
    ctx.font = `600 12.5px ${sans}`;
    const bw = Math.ceil(ctx.measureText(badge).width + 16);
    drawChip(ctx, x + w - 16 - bw, 12 + y, badge, {
      bg: p.cacheBg,
      fg: p.cache,
      font: `600 12.5px ${sans}`,
      h: 22,
      px: 8,
    });
  }

  const pts = m.chartPoints;
  const maxTtft = Math.max(...pts.map((pt) => pt.ttft || 0), 100);
  const startY = y + 54;
  const rowGap = 18;
  const barWMax = w - 32;

  pts.forEach((pt, idx) => {
    const ry = startY + idx * (52 + rowGap);
    if (ry + 52 > y + h - 34) return;

    ctx.textBaseline = 'top';
    ctx.textAlign = 'left';
    ctx.fillStyle = p.fg;
    ctx.font = `600 13.5px ${sans}`;
    ctx.fillText(pt.label, x + 16, ry);

    const meta =
      pt.cache != null && idx > 0
        ? `${fmtMs(pt.ttft)}  (${fmtPct(pt.cache)} hit)`
        : fmtMs(pt.ttft);
    ctx.textAlign = 'right';
    ctx.fillStyle = idx === 0 ? p.fg2 : p.cache;
    ctx.font = `600 13px ${sans}`;
    ctx.fillText(meta, x + w - 16, ry);

    // Track
    drawRoundedRect(ctx, x + 16, ry + 24, barWMax, 18, 4);
    ctx.fillStyle = p.surfaceAlt;
    ctx.fill();

    // Fill
    const bw = Math.max(8, Math.round(((pt.ttft || 0) / maxTtft) * barWMax));
    const col = idx === 0 ? p.read : idx === 1 ? p.gen : p.cache;
    drawRoundedRect(ctx, x + 16, ry + 24, bw, 18, 4);
    ctx.fillStyle = col;
    ctx.fill();
  });

  if (m.agentCacheMeta) {
    const evicted = Boolean(m.agentCacheMeta.kv_evicted);
    const status = evicted
      ? 'Parked KV evicted after side turn'
      : m.agentCacheMeta.parked_cache_hit_pct != null
        ? `Parked KV retained (${fmtPct(m.agentCacheMeta.parked_cache_hit_pct)} hit)`
        : 'Parked KV retained';
    ctx.textBaseline = 'bottom';
    ctx.textAlign = 'left';
    ctx.fillStyle = evicted ? p.warn : p.gen;
    ctx.font = `600 13px ${sans}`;
    ctx.fillText(status, x + 16, y + h - 14);
  }
}

function drawTelemetryPanel(ctx, detail, m, x, y, w, h, p, sans) {
  ctx.textBaseline = 'top';
  ctx.textAlign = 'left';
  ctx.fillStyle = p.fg;
  ctx.font = `600 14.5px ${sans}`;
  ctx.fillText('Hardware & run telemetry', x + 16, y + 14);

  const items = [
    ['Engine', `${m.engineStr} (${m.harnessStr})`],
    ['GPU', sanitizeInlineText(detail.hardware_label) || '—'],
    ['CPU', m.cpuShort || '—'],
    [
      'Memory',
      [
        detail.peak_vram_bytes ? `${fmtGb(detail.peak_vram_bytes)} VRAM` : '',
        detail.peak_ram_bytes ? `${fmtGb(detail.peak_ram_bytes)} RAM` : '',
      ]
        .filter(Boolean)
        .join('   ') || '—',
    ],
    [
      'Power & temp',
      [
        detail.avg_power_w != null ? `${Math.round(detail.avg_power_w)} W` : '',
        detail.peak_temp_c != null ? `${detail.peak_temp_c}°C` : '',
        detail.tok_per_watt != null ? `${detail.tok_per_watt.toFixed(2)} tok/W` : '',
      ]
        .filter(Boolean)
        .join('   ') || '—',
    ],
    ['Timing', m.timingLabel],
  ];

  let ry = y + 50;
  for (const [k, v] of items) {
    if (ry + 34 > y + h - 10) break;
    ctx.fillStyle = p.muted;
    ctx.font = `500 12.5px ${sans}`;
    ctx.textAlign = 'left';
    ctx.fillText(k, x + 16, ry);
    ctx.fillStyle = p.fg2;
    ctx.font = `600 13.5px ${sans}`;
    ctx.textAlign = 'right';
    ctx.fillText(fitText(ctx, v, w - 130), x + w - 16, ry - 1);
    ry += 38;
  }
}

export function downloadBenchCardPng(detail, { theme = 'dark' } = {}) {
  const canvas = document.createElement('canvas');
  renderBenchCard(canvas, detail, { theme });
  const slug = String(detail?.model || 'bench').replace(/[^a-zA-Z0-9._-]+/g, '-');
  const day = fmtDateUtc(detail?.ts) || 'run';
  const trigger = (url, revoke) => {
    const a = document.createElement('a');
    a.href = url;
    a.download = `ghnt-bench-${slug}-${day}-${theme}.png`;
    document.body.appendChild(a);
    a.click();
    a.remove();
    if (revoke) setTimeout(() => URL.revokeObjectURL(url), 1000);
  };
  if (canvas.toBlob) {
    canvas.toBlob((blob) => {
      if (!blob) return;
      trigger(URL.createObjectURL(blob), true);
    }, 'image/png');
  } else {
    trigger(canvas.toDataURL('image/png'), false);
  }
}
