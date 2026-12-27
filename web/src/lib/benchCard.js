// Pure client-side strict-CSP 1200x630 (2x HiDPI 2400x1260) Canvas + Path2D PNG stat card.
// Zero CDN, zero web fonts, zero external images, zero middots.

import { engineDisplayName, fmtCtx, fmtGb, fmtMs, fmtPct, fmtTps, fmtTtfa } from './benchExport.js';

const CARD_W = 1200;
const CARD_H = 630;
const DPR = 2;

const PALETTES = {
  dark: {
    bg: '#0c0f16',
    surface: '#141923',
    surface2: '#1b2230',
    border: '#283244',
    fg: '#eef2f8',
    fg2: '#b6c2d4',
    muted: '#7c8aa0',
    accent: '#45a8ff',
    gen: '#3dd68c',
    read: '#52b6ff',
    cache: '#38c7bd',
    warn: '#eab308',
    grid: '#232c3d',
  },
  light: {
    bg: '#f5f7fa',
    surface: '#ffffff',
    surface2: '#edf1f7',
    border: '#d5dde8',
    fg: '#141923',
    fg2: '#3f4b5e',
    muted: '#647287',
    accent: '#1d64d8',
    gen: '#15803d',
    read: '#1d64d8',
    cache: '#0f766e',
    warn: '#b45309',
    grid: '#e2e8f0',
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

/** Build deterministic presentation data for the stat card (unit-testable without DOM Canvas). */
export function buildCardModel(detail) {
  const r = detail || {};
  const points = Array.isArray(r.points) ? r.points : [];

  const stack = [];
  if (r.quant) stack.push(r.quant);
  if (r.kv_quant) stack.push(`${r.kv_quant} KV`);
  if (r.context_len) stack.push(fmtCtx(r.context_len));
  if (r.flash_attn != null) stack.push(r.flash_attn ? 'FA on' : 'FA off');

  const engineStr = `${engineDisplayName(r.engine)}${r.engine_version ? ` ${r.engine_version}` : ''}`;
  const harnessStr = !r.harness || r.harness === 'none' ? 'Direct' : r.harness;
  let hwStr = r.hardware_label || 'Local machine';
  if (r.ram_total_bytes > 0 && !hwStr.includes('RAM')) {
    const ramGb = Math.round(r.ram_total_bytes / 1073741824);
    if (ramGb > 0) hwStr += `, ${ramGb}GB RAM`;
  }

  const tiles = [
    {
      label: 'Decode',
      value: r.tg_tps != null ? `${fmtTps(r.tg_tps)} t/s` : '—',
      sub: r.tg_stddev != null && r.tg_stddev >= 0.05 ? `± ${r.tg_stddev.toFixed(1)} t/s` : '',
      tone: 'gen',
    },
    {
      label: 'Prefill',
      value: r.pp_tps != null ? `${fmtTps(r.pp_tps)} t/s` : '—',
      sub: r.pp_stddev != null && r.pp_stddev >= 0.05 ? `± ${Math.round(r.pp_stddev)} t/s` : '',
      tone: 'read',
    },
    {
      label: 'TTFT',
      value: r.ttft_ms != null ? fmtMs(r.ttft_ms) : '—',
      sub:
        r.extras?.ttfa_truncated || (r.ttfa_ms != null && (r.ttft_ms == null || Math.abs(r.ttfa_ms - r.ttft_ms) >= 50))
          ? `First ans ${fmtTtfa(r.ttfa_ms, Boolean(r.extras?.ttfa_truncated))}`
          : '',
      tone: 'fg',
    },
    {
      label: 'Peak VRAM',
      value: r.peak_vram_bytes != null ? fmtGb(r.peak_vram_bytes) : '—',
      sub:
        r.tok_per_watt != null
          ? `${r.tok_per_watt.toFixed(2)} tok/W`
          : r.cache_hit_pct != null
            ? `${fmtPct(r.cache_hit_pct)} cache`
            : '',
      tone: 'fg',
    },
  ];

  // Extract cold depth series for the straight-line scaling chart, or all points for agent-cache
  const coldDepths = points
    .filter((p) => p.cold_vs_warm === 'cold' && p.tg_tps != null)
    .sort((a, b) => a.target_depth - b.target_depth);
  const distinctDepths = new Set(coldDepths.map((p) => p.target_depth)).size;
  const isAgentCache = r.suite_id === 'agent-cache' && points.length >= 2;

  const chartPoints = isAgentCache
    ? points.map((p) => ({
        label: p.label.replace(/\s*\(.*\)/, ''),
        depth: p.target_depth,
        tg: p.tg_tps,
        ttft: p.ttft_ms,
        cache: p.cache_hit_pct,
      }))
    : coldDepths.map((p) => ({
        label: fmtDepthShort(p.target_depth),
        depth: p.target_depth,
        tg: p.tg_tps,
        ttft: p.ttft_ms,
        cache: p.cache_hit_pct,
      }));

  return {
    model: r.model || 'Unknown model',
    stack,
    engineStr,
    harnessStr,
    hwStr,
    suiteLabel: `${r.suite_id || 'standard'} v${r.suite_version ?? 1}`,
    dateUtc: fmtDateUtc(r.ts),
    tiles,
    isAgentCache,
    hasCurve: distinctDepths >= 2,
    chartPoints,
    points,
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
  if (ctx.measureText(str).width <= maxWidth) return str;
  while (str.length > 3 && ctx.measureText(`${str}…`).width > maxWidth) {
    str = str.slice(0, -1);
  }
  return `${str}…`;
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

  const sans = '-apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif';
  const mono = 'ui-monospace, SFMono-Regular, Menlo, Consolas, monospace';

  // Background & single outer frame (flat, zero gradients, zero glow)
  ctx.fillStyle = p.bg;
  ctx.fillRect(0, 0, CARD_W, CARD_H);

  drawRoundedRect(ctx, 24, 24, CARD_W - 48, CARD_H - 48, 12);
  ctx.fillStyle = p.surface;
  ctx.fill();
  ctx.strokeStyle = p.border;
  ctx.lineWidth = 1.5;
  ctx.stroke();

  // Header row: Logo + Brand on right, Model + stack on left
  const padX = 56;
  ctx.fillStyle = p.fg;
  ctx.font = `700 32px ${sans}`;
  ctx.textBaseline = 'top';
  ctx.fillText(fitText(ctx, m.model, 820), padX, 54);

  // Stack qualifiers line
  let yCursor = 98;
  if (m.stack.length > 0) {
    ctx.font = `500 16px ${sans}`;
    ctx.fillStyle = p.fg2;
    ctx.fillText(fitText(ctx, m.stack.join('   '), 820), padX, yCursor);
    yCursor += 28;
  }

  // Engine + Hardware line
  ctx.font = `500 15px ${sans}`;
  ctx.fillStyle = p.muted;
  ctx.fillText(
    fitText(ctx, `${m.engineStr} (${m.harnessStr})   ${m.hwStr}`, 860),
    padX,
    yCursor
  );

  // Top-right GHNT mark + wordmark + suite label (right-aligned to CARD_W - padX)
  const rightEdge = CARD_W - padX;
  ctx.font = `700 22px ${sans}`;
  const brandW = ctx.measureText('GHNT').width;
  const markSize = 32;
  const markGap = 10;
  drawGhntLogo(ctx, rightEdge - brandW - markGap - markSize, 52, markSize);
  ctx.fillStyle = p.fg;
  ctx.fillText('GHNT', rightEdge - brandW, 57);
  ctx.fillStyle = p.muted;
  ctx.font = `500 13px ${mono}`;
  const suiteW = ctx.measureText(m.suiteLabel).width;
  ctx.fillText(m.suiteLabel, rightEdge - suiteW, 94);

  // 4 flat tonal KPI tiles (zero nested borders)
  const tileY = 166;
  const tileH = 108;
  const gap = 16;
  const tileW = (CARD_W - padX * 2 - gap * 3) / 4;
  m.tiles.forEach((t, idx) => {
    const tx = padX + idx * (tileW + gap);
    drawRoundedRect(ctx, tx, tileY, tileW, tileH, 8);
    ctx.fillStyle = p.surface2;
    ctx.fill();

    ctx.fillStyle = p.muted;
    ctx.font = `500 14px ${sans}`;
    ctx.fillText(t.label, tx + 18, tileY + 16);

    ctx.fillStyle = t.tone === 'gen' ? p.gen : t.tone === 'read' ? p.read : p.fg;
    ctx.font = `700 30px ${sans}`;
    ctx.fillText(fitText(ctx, t.value, tileW - 36), tx + 18, tileY + 42);

    if (t.sub) {
      ctx.fillStyle = p.muted;
      ctx.font = `500 13px ${sans}`;
      ctx.fillText(fitText(ctx, t.sub, tileW - 36), tx + 18, tileY + 80);
    }
  });

  // Lower band: either straight-line depth curve or agent-cache TTFT bars or compact table
  const boxY = 298;
  const boxH = 248;
  const boxW = CARD_W - padX * 2;
  drawRoundedRect(ctx, padX, boxY, boxW, boxH, 8);
  ctx.fillStyle = p.surface2;
  ctx.fill();

  if (m.isAgentCache) {
    drawAgentCacheBars(ctx, m, padX, boxY, boxW, boxH, p, sans);
  } else if (m.hasCurve && m.chartPoints.length >= 2) {
    drawDepthCurve(ctx, m, padX, boxY, boxW, boxH, p, sans);
  } else {
    drawMiniPointsTable(ctx, m, padX, boxY, boxW, p, sans);
  }

  // Footer
  ctx.fillStyle = p.muted;
  ctx.font = `500 13px ${sans}`;
  ctx.textBaseline = 'bottom';
  const footLeft =
    detail.source === 'harness_session_capture'
      ? `Captured from real ${m.harnessStr} session with GHNT`
      : 'Measured with GHNT (temp 0.2, seed 42)';
  ctx.fillText(footLeft, padX, CARD_H - 42);

  const dateText = m.dateUtc ? `${m.dateUtc} UTC` : '';
  if (dateText) {
    const tw = ctx.measureText(dateText).width;
    ctx.fillText(dateText, CARD_W - padX - tw, CARD_H - 42);
  }

  ctx.restore();
}

function drawDepthCurve(ctx, m, x, y, w, h, p, sans) {
  ctx.fillStyle = p.fg2;
  ctx.font = `600 14px ${sans}`;
  ctx.textBaseline = 'top';
  ctx.fillText('Decode throughput across prompt depth (t/s)', x + 20, y + 16);

  const pts = m.chartPoints;
  const vals = pts.map((pt) => pt.tg).filter((v) => v != null && Number.isFinite(v));
  const maxY = Math.max(...vals, 1) * 1.15;

  const plotL = x + 72;
  const plotR = x + w - 36;
  const plotT = y + 52;
  const plotB = y + h - 42;
  const plotW = plotR - plotL;
  const plotH = plotB - plotT;

  // Horizontal gridlines
  ctx.strokeStyle = p.grid;
  ctx.lineWidth = 1;
  ctx.fillStyle = p.muted;
  ctx.font = `500 12px ${sans}`;
  for (let i = 0; i <= 3; i++) {
    const frac = i / 3;
    const gy = Math.round(plotB - frac * plotH) + 0.5;
    ctx.beginPath();
    ctx.moveTo(plotL, gy);
    ctx.lineTo(plotR, gy);
    ctx.stroke();
    const label = fmtTps(maxY * frac);
    const lw = ctx.measureText(label).width;
    ctx.fillText(label, plotL - lw - 10, gy - 7);
  }

  // Straight line connecting points (never curved) + square markers
  const coords = pts.map((pt, idx) => {
    const px = pts.length === 1 ? plotL + plotW / 2 : plotL + (idx / (pts.length - 1)) * plotW;
    const py = plotB - ((pt.tg || 0) / maxY) * plotH;
    return { px, py, pt };
  });

  ctx.strokeStyle = p.gen;
  ctx.lineWidth = 2.5;
  ctx.beginPath();
  coords.forEach((c, i) => {
    if (i === 0) ctx.moveTo(c.px, c.py);
    else ctx.lineTo(c.px, c.py);
  });
  ctx.stroke();

  for (const c of coords) {
    // Square point marker
    ctx.fillStyle = p.gen;
    ctx.fillRect(Math.round(c.px - 4), Math.round(c.py - 4), 8, 8);

    // Value label above point
    const vLbl = `${fmtTps(c.pt.tg)}`;
    ctx.fillStyle = p.fg;
    ctx.font = `600 12px ${sans}`;
    const vw = ctx.measureText(vLbl).width;
    ctx.fillText(vLbl, Math.max(plotL, Math.min(plotR - vw, c.px - vw / 2)), c.py - 22);

    // X label below axis
    ctx.fillStyle = p.muted;
    ctx.font = `500 12px ${sans}`;
    const xw = ctx.measureText(c.pt.label).width;
    ctx.fillText(c.pt.label, Math.max(plotL, Math.min(plotR - xw, c.px - xw / 2)), plotB + 12);
  }
}

function drawAgentCacheBars(ctx, m, x, y, w, h, p, sans) {
  ctx.fillStyle = p.fg2;
  ctx.font = `600 14px ${sans}`;
  ctx.textBaseline = 'top';
  ctx.fillText('Agent prefix cache latency (TTFT — lower is faster)', x + 20, y + 16);

  const pts = m.chartPoints;
  const maxTtft = Math.max(...pts.map((pt) => pt.ttft || 0), 100);
  const rowH = 48;
  const startY = y + 58;
  const barX = x + 170;
  const maxBarW = w - 330;

  pts.forEach((pt, idx) => {
    const ry = startY + idx * (rowH + 10);
    ctx.fillStyle = p.fg;
    ctx.font = `600 14px ${sans}`;
    ctx.fillText(pt.label, x + 22, ry + 12);

    const bw = Math.max(10, Math.round(((pt.ttft || 0) / maxTtft) * maxBarW));
    const col = idx === 0 ? p.read : idx === 1 ? p.gen : p.cache;
    drawRoundedRect(ctx, barX, ry + 8, bw, 24, 4);
    ctx.fillStyle = col;
    ctx.fill();

    const meta =
      pt.cache != null && idx > 0
        ? `${fmtMs(pt.ttft)}  (${fmtPct(pt.cache)} hit)`
        : fmtMs(pt.ttft);
    ctx.fillStyle = p.fg2;
    ctx.font = `600 13px ${sans}`;
    ctx.fillText(meta, barX + bw + 14, ry + 13);
  });
}

function drawMiniPointsTable(ctx, m, x, y, w, p, sans) {
  ctx.fillStyle = p.fg2;
  ctx.font = `600 14px ${sans}`;
  ctx.textBaseline = 'top';
  ctx.fillText('Measured points', x + 20, y + 16);

  const cols = [
    { label: 'Depth', dx: 20 },
    { label: 'Prefill', dx: 260 },
    { label: 'Decode', dx: 460 },
    { label: 'TTFT', dx: 660 },
    { label: 'VRAM', dx: w - 120 },
  ];
  ctx.fillStyle = p.muted;
  ctx.font = `600 13px ${sans}`;
  for (const c of cols) ctx.fillText(c.label, x + c.dx, y + 50);

  const rows = m.points.slice(0, 4);
  rows.forEach((pt, idx) => {
    const ry = y + 84 + idx * 36;
    ctx.fillStyle = p.fg;
    ctx.font = `500 14px ${sans}`;
    ctx.fillText(pt.label || '', x + cols[0].dx, ry);
    ctx.fillStyle = p.read;
    ctx.fillText(`${fmtTps(pt.pp_tps)} t/s`, x + cols[1].dx, ry);
    ctx.fillStyle = p.gen;
    ctx.font = `600 14px ${sans}`;
    ctx.fillText(`${fmtTps(pt.tg_tps)} t/s`, x + cols[2].dx, ry);
    ctx.fillStyle = p.fg;
    ctx.font = `500 14px ${sans}`;
    ctx.fillText(fmtMs(pt.ttft_ms), x + cols[3].dx, ry);
    ctx.fillStyle = p.fg2;
    ctx.fillText(fmtGb(pt.peak_vram_bytes), x + cols[4].dx, ry);
  });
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
