// Locale-aware formatting utilities (zero hardcoded locale/timezone assumptions).

export const collator = new Intl.Collator(undefined, { numeric: true, sensitivity: 'base' });

export function resolveTz(rawTz) {
  if (!rawTz || rawTz === 'auto') {
    try {
      return Intl.DateTimeFormat().resolvedOptions().timeZone || 'UTC';
    } catch {
      return 'UTC';
    }
  }
  return rawTz;
}

const fmtCache = new Map();
function getFmt(key, opts) {
  let f = fmtCache.get(key);
  if (!f) {
    try {
      f = new Intl.DateTimeFormat(undefined, opts);
    } catch {
      f = new Intl.DateTimeFormat('en-US', { ...opts, timeZone: 'UTC' });
    }
    fmtCache.set(key, f);
  }
  return f;
}

export function tzParts(ts, tz) {
  const f = getFmt(`parts:${tz}`, {
    timeZone: tz,
    year: 'numeric',
    month: '2-digit',
    day: '2-digit',
    hour: '2-digit',
    minute: '2-digit',
    second: '2-digit',
    weekday: 'short',
    hourCycle: 'h23',
  });
  const out = {};
  for (const p of f.formatToParts(new Date(ts * 1000))) {
    if (p.type !== 'literal') out[p.type] = p.value;
  }
  return {
    y: Number(out.year),
    mo: Number(out.month),
    d: Number(out.day),
    h: Number(out.hour) % 24,
    mi: Number(out.minute),
    s: Number(out.second),
    year: out.year,
    month: out.month,
    day: out.day,
    hour: String(Number(out.hour) % 24).padStart(2, '0'),
    minute: out.minute,
    second: out.second,
    weekday: out.weekday || '',
  };
}

export function tzShort(ts, tz) {
  try {
    const f = getFmt(`tzshort:${tz}`, { timeZone: tz, timeZoneName: 'short' });
    const part = f.formatToParts(new Date(ts * 1000)).find((p) => p.type === 'timeZoneName');
    if (part?.value) return part.value;
  } catch {
    // fallback below
  }
  return tz;
}

export function fmtDate(ts, tz) {
  if (ts == null || !Number.isFinite(ts)) return '—';
  return getFmt(`date:${tz}`, { timeZone: tz, year: 'numeric', month: 'short', day: '2-digit' }).format(new Date(ts * 1000));
}

export function fmtTime(ts, tz) {
  if (ts == null || !Number.isFinite(ts)) return '—';
  return getFmt(`time:${tz}`, {
    timeZone: tz,
    hour: '2-digit',
    minute: '2-digit',
    second: '2-digit',
    hourCycle: 'h23',
  }).format(new Date(ts * 1000));
}

export function fmtDateTime(ts, tz) {
  if (ts == null || !Number.isFinite(ts)) return '—';
  return getFmt(`dt:${tz}`, {
    timeZone: tz,
    month: 'short',
    day: '2-digit',
    hour: '2-digit',
    minute: '2-digit',
    second: '2-digit',
    hourCycle: 'h23',
  }).format(new Date(ts * 1000));
}

export function fmtAxisTime(ts, tz, spanS = 86400) {
  if (ts == null || !Number.isFinite(ts)) return '';
  if (spanS > 90 * 86400) {
    return getFmt(`ax-ym:${tz}`, { timeZone: tz, month: 'short', year: 'numeric' }).format(new Date(ts * 1000));
  }
  if (spanS > 3 * 86400) {
    return getFmt(`ax-md:${tz}`, { timeZone: tz, month: 'short', day: '2-digit' }).format(new Date(ts * 1000));
  }
  return getFmt(`ax-hm:${tz}`, {
    timeZone: tz,
    month: 'short',
    day: '2-digit',
    hour: '2-digit',
    minute: '2-digit',
    hourCycle: 'h23',
  }).format(new Date(ts * 1000));
}

export function fmtIsoLocal(ts, tz) {
  const p = tzParts(ts, tz);
  const asUtc = Date.UTC(p.y, p.mo - 1, p.d, p.h, p.mi, p.s);
  const off = Math.round((asUtc - Math.floor(ts) * 1000) / 60000);
  const sign = off >= 0 ? '+' : '-';
  const abs = Math.abs(off);
  const hh = String(Math.floor(abs / 60)).padStart(2, '0');
  const mm = String(abs % 60).padStart(2, '0');
  return `${p.year}-${p.month}-${p.day}T${p.hour}:${p.minute}:${p.second}${sign}${hh}:${mm}`;
}

export function fmtIsoString(iso, tz) {
  const ms = Date.parse(iso);
  if (!Number.isFinite(ms)) return String(iso || '');
  const ts = Math.floor(ms / 1000);
  return `${fmtDateTime(ts, tz)} ${tzShort(ts, tz)}`;
}

export function fmtNum(n) {
  if (n == null || Number.isNaN(n)) return '—';
  const abs = Math.abs(n);
  if (abs >= 1e9) return `${(n / 1e9).toFixed(2)}B`;
  if (abs >= 1e6) return `${(n / 1e6).toFixed(abs >= 1e7 ? 1 : 2)}M`;
  if (abs >= 1e3) return `${(n / 1e3).toFixed(abs >= 1e4 ? 1 : 2)}K`;
  return String(Math.round(n));
}

export function fmtExact(n) {
  if (n == null || Number.isNaN(n)) return '—';
  return Math.round(n).toLocaleString();
}

export function fmtPct(num, den, digits = 1) {
  if (den == null || den <= 0 || num == null) return '—';
  const raw = (num / den) * 100;
  if (num < den && raw >= 99.95) return '99.9%';
  return `${raw.toFixed(digits)}%`;
}

export function fmtRatePct(rate, digits = 1) {
  if (rate == null || !Number.isFinite(rate)) return '—';
  return `${(rate * 100).toFixed(digits)}%`;
}

export function costSymbol(cost) {
  if (cost?.currency_symbol) return String(cost.currency_symbol);
  if (cost?.currency === 'EUR') return '€';
  if (cost?.fx_per_usd == null && cost?.eur_per_usd != null) return '€';
  return '$';
}

export function costFx(cost) {
  if (cost?.fx_per_usd != null) return Number(cost.fx_per_usd);
  if (cost?.eur_per_usd != null) return Number(cost.eur_per_usd);
  return 1.0;
}

export function fmtMoney(v, cost) {
  if (v == null || !Number.isFinite(v)) return '—';
  const sym = costSymbol(cost);
  const abs = Math.abs(v);
  const sign = v < 0 ? '-' : '';
  return `${sign}${sym}${abs > 0 && abs < 1 ? abs.toFixed(3) : abs.toFixed(2)}`;
}

export function fmtLat(sec) {
  if (sec == null || !Number.isFinite(sec)) return '—';
  if (sec < 1) return `${Math.round(sec * 1000)}ms`;
  return sec < 10 ? `${sec.toFixed(2)}s` : `${sec.toFixed(1)}s`;
}

export function fmtDurMs(ms) {
  if (!ms || ms <= 0) return '0s';
  const s = Math.round(ms / 1000);
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const r = s % 60;
  if (h > 0) return `${h}h ${m}m`;
  if (m > 0) return `${m}m ${r}s`;
  return `${r}s`;
}

export function fmtBytesGiB(bytes) {
  if (bytes == null || !Number.isFinite(bytes)) return '—';
  return `${(bytes / 1073741824).toFixed(1)}G`;
}

export function fmtUptime(startedTs, nowTs = Math.floor(Date.now() / 1000)) {
  if (!startedTs || !Number.isFinite(startedTs)) return '';
  const sec = Math.max(0, nowTs - startedTs);
  const d = Math.floor(sec / 86400);
  const h = Math.floor((sec % 86400) / 3600);
  const m = Math.floor((sec % 3600) / 60);
  if (d > 0) return `${d}d ${h}h`;
  if (h > 0) return `${h}h ${m}m`;
  return `${m}m`;
}

export function cloudPriceTooltip(model, cost) {
  const m = cost?.mappings?.[model];
  if (!m) return 'Unmapped (no cloud reference price configured)';
  const fmtRate = (v) => {
    if (v == null || !Number.isFinite(v)) return '—';
    const s = v < 0.01 ? v.toFixed(5) : v < 0.1 ? v.toFixed(4) : v.toFixed(3);
    return `$${s.replace(/0+$/, '').replace(/\.$/, '')}`;
  };
  const cNote = m.cached_fallback ? ' (same as in)' : '';
  const ref = m.reference || m.openrouter || model;
  return `${ref} (${fmtRate(m.in)} in, ${fmtRate(m.cached)} cached${cNote}, ${fmtRate(m.out)} out per 1M USD)`;
}

export const openRouterTooltip = cloudPriceTooltip;

const HARNESS_META = {
  vibe: { code: 'VB', name: 'Mistral Vibe', desc: 'Terminal coding agent for Mistral models' },
  opencode: { code: 'OC', name: 'OpenCode', desc: 'Open-source terminal coding agent' },
  hermes: { code: 'HM', name: 'Hermes Agent', desc: 'Self-improving autonomous coding agent' },
  claude: { code: 'CC', name: 'Claude Code', desc: 'Anthropic CLI coding agent' },
  codex: { code: 'CX', name: 'Codex CLI', desc: 'OpenAI terminal coding agent' },
  pi: { code: 'PI', name: 'pi', desc: 'Minimalist extensible coding agent' },
  cursor: { code: 'CR', name: 'Cursor', desc: 'AI-first code editor' },
  cline: { code: 'CL', name: 'Cline', desc: 'Autonomous IDE coding assistant' },
  aider: { code: 'AD', name: 'Aider', desc: 'Git-native AI pair programmer' },
  eval: { code: 'EV', name: 'Eval Harness', desc: 'Automated benchmark & quality suite' },
  batch: { code: 'BT', name: 'Batch Worker', desc: 'Non-interactive background job' },
  proxy: { code: 'PX', name: 'Proxy Client', desc: 'OpenAI-compatible HTTP client' },
};

export function harnessMeta(client) {
  const key = String(client || 'unknown').toLowerCase();
  if (HARNESS_META[key]) return HARNESS_META[key];
  const clean = String(client || 'Unknown');
  const code = clean.replace(/[^a-zA-Z0-9]/g, '').slice(0, 2).toUpperCase() || '?';
  return { code, name: clean, desc: 'Local or proxy client' };
}

export function fmtCompactMoney(v, cost) {
  if (v == null || !Number.isFinite(v)) return '—';
  const sym = costSymbol(cost);
  const abs = Math.abs(v);
  const sign = v < 0 ? '-' : '';
  if (abs === 0) return `${sym}0`;
  if (abs < 0.01) return `${sign}${sym}${abs.toFixed(4)}`;
  if (abs < 1) return `${sign}${sym}${abs.toFixed(3)}`;
  if (abs < 100) return `${sign}${sym}${abs.toFixed(2)}`;
  return `${sign}${sym}${abs.toFixed(1)}`;
}
