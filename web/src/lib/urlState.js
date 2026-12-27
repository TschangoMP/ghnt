// URL hash state serialization so reloads & shared links preserve views, tabs, filters, and queries.

const VALID_VIEWS = new Set(['overview', 'trends', 'explore', 'logs', 'sessions', 'cache', 'compare', 'bench', 'reliability']);
const VALID_RANGES = new Set(['1h', '24h', '7d', '14d', '30d', '90d', '1y', 'all']);
const VALID_CLS = new Set(['all', 'interactive', 'non-interactive']);
const VALID_STATUS = new Set(['all', 'ok', 'err', 'issues', 'truncated']);
const VALID_LOGS_TABS = new Set(['generations', 'sessions', 'failures']);
const VALID_BENCH_TABS = new Set(['best', 'history']);
const VALID_BENCH_METRICS = new Set([
  'tg_tps', 'pp_tps', 'ttft_ms', 'ttfa_ms', 'tok_per_watt', 'cache_hit_pct', 'peak_vram_bytes',
]);
const VALID_METRICS = new Set([
  'tokens', 'cloud', 'reqs', 'fresh', 'cached', 'output', 'reasoning',
  'decode', 'ttft', 'cache_pct', 'errors',
]);
const VALID_DIMS = new Set(['model', 'client', 'engine', 'class', 'finish', 'session', 'issue']);
const VALID_ROLLUPS = new Set(['auto', '5m', 'hour', 'day', 'week', 'month']);
const VALID_RANKS = new Set(['sum', 'avg', 'max', 'current']);
const VALID_TOP = new Set([0, 5, 10, 15]);
const VALID_TRENDS_METRICS = new Set(['tokens', 'cloud', 'reqs', 'fresh']);

export function parseHashState(hashStr) {
  const raw = (hashStr || '').replace(/^#/, '');
  if (!raw) return {};
  const params = new URLSearchParams(raw);
  const out = {};

  const view = params.get('view');
  if (view && VALID_VIEWS.has(view)) out.view = view;

  const tab = params.get('tab');
  if (view === 'bench') {
    if (tab && VALID_BENCH_TABS.has(tab)) out.btab = tab;
  } else if (tab && VALID_LOGS_TABS.has(tab)) {
    out.tab = tab;
  }

  const range = params.get('range');
  if (range && VALID_RANGES.has(range)) out.range = range;

  const cls = params.get('cls');
  if (cls && VALID_CLS.has(cls)) out.cls = cls;

  const status = params.get('status');
  if (status && VALID_STATUS.has(status)) out.status = status;

  const model = params.get('model');
  if (model != null) out.model = model;

  const client = params.get('client');
  if (client != null) out.client = client;

  const engine = params.get('engine');
  if (engine != null) out.engine = engine;

  const session = params.get('session');
  if (session != null) out.session = session;

  const since = Number(params.get('since'));
  const until = Number(params.get('until'));
  if (Number.isFinite(since) && Number.isFinite(until) && until > since && since > 0) {
    out.since = Math.floor(since);
    out.until = Math.floor(until);
  }

  const metric = params.get('metric');
  if (metric && VALID_METRICS.has(metric)) out.metric = metric;

  const group = params.get('group');
  if (group && VALID_DIMS.has(group)) out.group = group;

  const sub = params.get('sub');
  if (sub && VALID_DIMS.has(sub)) out.sub = sub;

  const rollup = params.get('rollup');
  if (rollup && VALID_ROLLUPS.has(rollup)) out.rollup = rollup;

  const topRaw = params.get('top');
  if (topRaw != null && VALID_TOP.has(Number(topRaw))) out.top = Number(topRaw);

  const rank = params.get('rank');
  if (rank && VALID_RANKS.has(rank)) out.rank = rank;

  const tmetric = params.get('tmetric');
  if (tmetric && VALID_TRENDS_METRICS.has(tmetric)) out.tmetric = tmetric;

  const bsuite = params.get('bsuite');
  if (bsuite) out.bsuite = bsuite;

  const bmetric = params.get('bmetric');
  if (bmetric && VALID_BENCH_METRICS.has(bmetric)) out.bmetric = bmetric;

  const bhw = params.get('bhw');
  if (bhw != null) out.bhw = bhw;

  const bengine = params.get('bengine');
  if (bengine != null) out.bengine = bengine;

  const bdepthRaw = params.get('bdepth');
  if (bdepthRaw != null && bdepthRaw !== '') {
    const d = Number(bdepthRaw);
    if (Number.isInteger(d) && d > 0) out.bdepth = d;
  }

  const brun = params.get('brun');
  if (brun) out.brun = brun;

  const bcmp = params.get('bcmp');
  if (bcmp) {
    const ids = bcmp
      .split(',')
      .map((s) => s.trim())
      .filter(Boolean)
      .slice(0, 4);
    if (ids.length) out.bcmp = ids;
  }

  if (params.get('bimp') === '1') out.bimp = true;

  return out;
}

export function serializeHashState(st) {
  const params = new URLSearchParams();
  if (st.view && st.view !== 'overview') params.set('view', st.view);
  if (st.view === 'bench') {
    if (st.btab && st.btab !== 'best') params.set('tab', st.btab);
    if (st.bsuite && st.bsuite !== 'standard') params.set('bsuite', st.bsuite);
    if (st.bmetric && st.bmetric !== 'tg_tps') params.set('bmetric', st.bmetric);
    if (st.bhw) params.set('bhw', st.bhw);
    if (st.bengine) params.set('bengine', st.bengine);
    if (st.bdepth != null && st.bdepth > 0) params.set('bdepth', String(st.bdepth));
    if (st.brun) params.set('brun', st.brun);
    if (Array.isArray(st.bcmp) && st.bcmp.length > 0) {
      params.set('bcmp', st.bcmp.slice(0, 4).join(','));
    }
    if (st.bimp) params.set('bimp', '1');
    const s = params.toString();
    return s ? `#${s}` : '';
  }

  if (st.tab && st.tab !== 'generations' && st.view === 'logs') params.set('tab', st.tab);
  if (st.range && st.range !== '24h') params.set('range', st.range);
  if (st.cls && st.cls !== 'all') params.set('cls', st.cls);
  if (st.model) params.set('model', st.model);
  if (st.client) params.set('client', st.client);
  if (st.engine) params.set('engine', st.engine);
  if (st.status && st.status !== 'all') params.set('status', st.status);
  if (st.session) params.set('session', st.session);
  if (st.since != null && st.until != null) {
    params.set('since', String(Math.floor(st.since)));
    params.set('until', String(Math.floor(st.until)));
  }
  if (st.view === 'explore') {
    if (st.metric && st.metric !== 'tokens') params.set('metric', st.metric);
    if (st.group && st.group !== 'model') params.set('group', st.group);
    if (st.sub) params.set('sub', st.sub);
    if (st.rollup && st.rollup !== 'auto') params.set('rollup', st.rollup);
    if (st.top != null && st.top !== 10) params.set('top', String(st.top));
    if (st.rank && st.rank !== 'sum') params.set('rank', st.rank);
  }
  if (st.view === 'trends' && st.tmetric && st.tmetric !== 'tokens') {
    params.set('tmetric', st.tmetric);
  }
  const s = params.toString();
  return s ? `#${s}` : '';
}
