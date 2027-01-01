// Svelte 5 Runes reactive observability store:
// - Decodes interned snapshot/delta records once
// - Defaults to `All models` with explicit opt-in "Follow live model" pill (persisted in localStorage)
// - Bidirectional URL hash state sync (#view=...&range=...&since=...&until=...)
// - Lock-free SSE `/events` client with version-gap auto-resync + `/health` diagnostics poller
// - Local threshold alerts persisted in localStorage

import { createBenchStore } from './benchStore.svelte.js';
import { resolveTz } from './format.js';
import {
  buildBuckets,
  buildCacheDiagnostics,
  buildCsv,
  buildHeatmap,
  buildMatrix,
  buildModelComparison,
  buildReliabilityReport,
  buildSparklines,
  computeRollingRecent,
  decodeRecord,
  DEFAULT_INTERACTIVE,
  evaluateAlerts,
  filterBase,
  groupSessions,
  isSyntheticTraffic,
  rangeBounds,
  summarize,
} from './metrics.js';
import { normalizeEngineKind } from './runtime.js';
import { applyTheme, readStoredTheme, watchThemeStorage } from './theme.js';
import { parseHashState, serializeHashState } from './urlState.js';

const FOLLOW_KEY = 'ghnt-follow-live-model';
const HIDE_NOISE_KEY = 'ghnt-hide-noise';
const ALERTS_KEY = 'ghnt-alert-thresholds';

const DEFAULT_THRESHOLDS = {
  maxGpuTemp: 82,
  minCachePct: 0,
  maxBudget: 0,
  maxTruncPct: 10,
};

function readBoolStorage(key, fallback) {
  try {
    const v = localStorage.getItem(key);
    if (v === 'true') return true;
    if (v === 'false') return false;
  } catch {
    // ignore
  }
  return fallback;
}

function readThresholds() {
  try {
    const raw = localStorage.getItem(ALERTS_KEY);
    if (raw) {
      const parsed = JSON.parse(raw);
      return {
        maxGpuTemp: Number(parsed.maxGpuTemp) || 0,
        minCachePct: Number(parsed.minCachePct) || 0,
        maxBudget: Number(parsed.maxBudget) || 0,
        maxTruncPct: Number(parsed.maxTruncPct) || 0,
      };
    }
  } catch {
    // ignore
  }
  return { ...DEFAULT_THRESHOLDS };
}

export function createGhntStore(initialPayload) {
  const init = initialPayload || {
    live: false,
    demo: false,
    tz: 'auto',
    models: [],
    clients: [],
    engines: [],
    vias: [],
    finishes: [],
    records: [],
    cost: { currency: 'USD', currency_symbol: '$', fx_per_usd: 1.0, mappings: {} },
  };

  let interactiveSet = new Set(init.interactive_clients || DEFAULT_INTERACTIVE);
  const hashInit = typeof window !== 'undefined' ? parseHashState(window.location.hash) : {};

  // Core reactive state
  let payloadMeta = $state({
    live: Boolean(init.live),
    demo: Boolean(init.demo),
    proxy_url: init.proxy_url || null,
    version: init.version ?? 0,
    generated_at: init.generated_at || '',
    tz: resolveTz(init.tz),
    db_path: init.db_path || '',
    db_total_records: init.db_total_records ?? (init.records?.length || 0),
    loaded_since: init.loaded_since ?? null,
    skipped_lines: init.skipped_lines ?? 0,
    sources: init.sources || [],
    max_ts: init.max_ts ?? null,
    cost: init.cost || { currency: 'USD', currency_symbol: '$', fx_per_usd: 1.0, mappings: {} },
    custom_icons: init.custom_icons || {},
    dicts: {
      models: init.models || [],
      clients: init.clients || [],
      engines: init.engines || [],
      vias: init.vias || [],
      finishes: init.finishes || [],
    },
  });

  const initialRecords = (init.records || []).map((r) => decodeRecord(r, init, interactiveSet));
  let allRecords = $state(initialRecords);
  let refTs = $state(
    init.live
      ? Math.max(Math.floor(Date.now() / 1000), init.max_ts || 0)
      : init.max_ts || Math.floor(Date.now() / 1000)
  );
  let runtime = $state(init.live_runtime || null);
  let recent = $state(init.recent || computeRollingRecent(initialRecords, Math.floor(Date.now() / 1000)));
  let health = $state(null);
  let dismissedHealthSig = $state('');
  let dismissedAlerts = $state({});

  // UI navigation & filters (default: All models, 24h)
  let view = $state(hashInit.view || 'overview');
  let range = $state(hashInit.range || '24h');
  let customSince = $state(hashInit.since ?? null);
  let customUntil = $state(hashInit.until ?? null);
  let cls = $state(hashInit.cls || 'all');
  let model = $state(hashInit.model || '');
  let client = $state(hashInit.client || '');
  let engine = $state(hashInit.engine || '');
  let status = $state(hashInit.status || 'all');
  let sessionFilter = $state(hashInit.session || '');

  // Explicit opt-in model follow (default FALSE so users see all models unless toggled)
  let followLiveModel = $state(
    hashInit.model ? false : readBoolStorage(FOLLOW_KEY, false)
  );

  // Persisted noise hiding (none/unknown/python harnesses, none/unknown models)
  let hideNoise = $state(readBoolStorage(HIDE_NOISE_KEY, false));

  // Live stream state
  let livePaused = $state(false);
  let sseState = $state(init.live ? 'live' : 'static');
  let livePendingRefresh = $state(false);
  let flashKeys = $state(new Set());
  let selectedActiveModelIdx = $state(0);

  // Theme & dialogs & alerts
  let theme = $state(typeof document !== 'undefined' ? applyTheme(readStoredTheme(), false) : 'dark');
  let selectedRecord = $state(null);
  let shortcutsOpen = $state(false);
  let pricingOpen = $state(false);
  let pricingFocusModel = $state('');
  let pricingState = $state({
    loading: false,
    syncing: false,
    saving: false,
    error: '',
    statusMsg: '',
    data: null,
  });
  let statusTimer = null;
  let thresholds = $state(readThresholds());
  let compareIds = $state([]);
  let srAnnouncement = $state('');

  // Overview / Explore / Trends sub-controls
  let heroMode = $state('tok-model');
  let bucketMode = $state('auto');
  let perfMode = $state('decode');
  let hmapMode = $state('tokens');
  let logsSubTab = $state(hashInit.tab || (hashInit.view === 'sessions' ? 'sessions' : 'generations'));
  let exploreOpts = $state({
    metric: hashInit.metric || 'tokens',
    groupBy: hashInit.group || 'model',
    subgroupBy: hashInit.sub || '',
    rollup: hashInit.rollup || 'auto',
    topN: hashInit.top ?? 10,
    rankBy: hashInit.rank || 'sum',
  });
  let trendsMetric = $state(hashInit.tmetric || 'tokens');
  let filtersOpen = $state(false);
  let sidebarCollapsed = $state(false);

  const bench = createBenchStore({
    live: Boolean(init.live),
    initialRuns: init.bench_runs || [],
    hashInit,
    onStateChange: syncHash,
    announce,
  });

  function announce(msg) {
    srAnnouncement = '';
    if (typeof requestAnimationFrame === 'function') {
      requestAnimationFrame(() => {
        srAnnouncement = msg;
      });
    } else {
      srAnnouncement = msg;
    }
  }

  function detectLiveModel() {
    const active = runtime?.active_models || [];
    if (!active.length) return '';
    const idx = Math.min(Math.max(0, selectedActiveModelIdx), active.length - 1);
    const picked = active[idx] || active.find((m) => m?.router === 'strata' && m.model) || active.find((m) => m?.model);
    return picked?.model ? String(picked.model) : '';
  }

  function syncHash() {
    if (typeof window === 'undefined') return;
    const next = serializeHashState({
      view,
      tab: logsSubTab,
      btab: bench.tab,
      bsuite: bench.suiteId,
      bmetric: bench.metric,
      bhw: bench.hardware,
      bengine: bench.engine,
      bdepth: bench.depth,
      brun: bench.selectedRunId,
      bcmp: bench.compareIds,
      bimp: bench.includeImported,
      range,
      cls,
      model,
      client,
      engine,
      status,
      session: sessionFilter,
      since: customSince,
      until: customUntil,
      metric: exploreOpts.metric,
      group: exploreOpts.groupBy,
      sub: exploreOpts.subgroupBy,
      rollup: exploreOpts.rollup,
      top: exploreOpts.topN,
      rank: exploreOpts.rankBy,
      tmetric: trendsMetric,
    });
    if (window.location.hash !== next) {
      const base = `${window.location.pathname}${window.location.search}`;
      window.history.replaceState(null, '', `${base}${next}`);
    }
  }

  // Derived option sets
  const modelOptions = $derived.by(() => {
    const s = new Set(payloadMeta.dicts.models);
    for (const r of allRecords) s.add(r.model);
    for (const am of runtime?.active_models || []) {
      if (am?.model) s.add(am.model);
    }
    return Array.from(s).filter(Boolean).sort();
  });

  const clientOptions = $derived.by(() => {
    const s = new Set(payloadMeta.dicts.clients);
    for (const r of allRecords) s.add(r.client);
    return Array.from(s).filter(Boolean).sort();
  });

  const engineOptions = $derived.by(() => {
    const s = new Set(payloadMeta.dicts.engines);
    for (const r of allRecords) s.add(r.engine);
    for (const am of runtime?.active_models || []) {
      if (am?.engine) s.add(normalizeEngineKind(am.engine));
    }
    for (const info of Object.values(runtime?.adapters || {})) {
      if (info?.up && info?.kind) s.add(normalizeEngineKind(info.kind));
    }
    return Array.from(s).filter(Boolean).sort();
  });

  const unmappedModels = $derived.by(() => {
    const mappings = payloadMeta.cost?.mappings || {};
    return modelOptions.filter((m) => !mappings[m]);
  });

  // Derived window + filtered slices
  const bounds = $derived(rangeBounds(range, refTs, customSince, customUntil));
  const baseRows = $derived(
    filterBase(allRecords, { cls, model, client, engine, status, session: sessionFilter, hideNoise })
  );
  const currentRows = $derived(
    baseRows.filter((r) => r.ts >= bounds.start && r.ts <= bounds.end)
  );
  const unmappedInWindow = $derived.by(() => {
    const mappings = payloadMeta.cost?.mappings || {};
    const seen = new Set();
    for (const r of currentRows) {
      if (r.model && !mappings[r.model]) seen.add(r.model);
    }
    return Array.from(seen).sort();
  });
  const previousRows = $derived(
    bounds.secs != null
      ? baseRows.filter((r) => r.ts >= bounds.prevStart && r.ts < bounds.prevEnd)
      : null
  );

  // Derived analytics
  const summary = $derived(summarize(currentRows, payloadMeta.cost));
  const prevSummary = $derived(previousRows ? summarize(previousRows, payloadMeta.cost) : null);
  const interactiveSummary = $derived.by(() => {
    if (cls !== 'all') return null;
    const filtered = currentRows.filter((r) => !isSyntheticTraffic(r));
    return filtered.length > 0 && filtered.length < currentRows.length
      ? summarize(filtered, payloadMeta.cost)
      : null;
  });
  const buckets = $derived(buildBuckets(currentRows, bounds, bucketMode, range, payloadMeta.tz, payloadMeta.cost));
  const sparklines = $derived(buildSparklines(buckets.list));
  const matrix = $derived(buildMatrix(currentRows, payloadMeta.cost));
  const heatmap = $derived(buildHeatmap(currentRows, payloadMeta.tz));

  // Flagship view derivations (lazy-friendly: Svelte 5 only recomputes when read!)
  const sessions = $derived(groupSessions(currentRows, payloadMeta.cost));
  const cacheDiagnostics = $derived(buildCacheDiagnostics(currentRows, payloadMeta.cost));
  const comparison = $derived(buildModelComparison(currentRows, compareIds, payloadMeta.cost));
  const reliability = $derived(buildReliabilityReport(currentRows));

  // Alerts & health diagnostics (avoid tripping truncation alerts on synthetic bench/eval runs)
  const alertSummary = $derived(interactiveSummary || summary);
  const activeAlerts = $derived(
    evaluateAlerts(alertSummary, runtime, thresholds).filter((a) => !dismissedAlerts[a.id])
  );
  const reliabilityIssueCount = $derived(alertSummary.totalIssues);

  const healthDegraded = $derived.by(() => {
    if (!health) return null;
    const msgs = [];
    if (health.last_ingest_error) msgs.push(`Ingest: ${health.last_ingest_error}`);
    if (health.last_probe_error) msgs.push(`Probe: ${health.last_probe_error}`);
    for (const [name, ad] of Object.entries(health.adapters || {})) {
      if (ad?.error) msgs.push(`${name}: ${ad.error}`);
    }
    if (!msgs.length) return null;
    const sig = msgs.join('|');
    if (sig === dismissedHealthSig) return null;
    return { sig, msgs, ingestCount: health.ingest_error_count || 0, probeCount: health.probe_error_count || 0 };
  });

  // Actions
  function replaceFromPayload(p) {
    interactiveSet = new Set(p.interactive_clients || DEFAULT_INTERACTIVE);
    payloadMeta = {
      live: Boolean(p.live),
      demo: Boolean(p.demo),
      proxy_url: p.proxy_url || null,
      version: p.version ?? 0,
      generated_at: p.generated_at || '',
      tz: resolveTz(p.tz),
      db_path: p.db_path || '',
      db_total_records: p.db_total_records ?? (p.records?.length || 0),
      loaded_since: p.loaded_since ?? null,
      skipped_lines: p.skipped_lines ?? 0,
      sources: p.sources || [],
      max_ts: p.max_ts ?? null,
      cost: p.cost || payloadMeta.cost,
      custom_icons: p.custom_icons || payloadMeta.custom_icons || {},
      dicts: {
        models: p.models || [],
        clients: p.clients || [],
        engines: p.engines || [],
        vias: p.vias || [],
        finishes: p.finishes || [],
      },
    };
    allRecords = (p.records || []).map((r) => decodeRecord(r, p, interactiveSet));
    refTs = payloadMeta.live
      ? Math.max(Math.floor(Date.now() / 1000), p.max_ts || 0)
      : p.max_ts || Math.floor(Date.now() / 1000);
    if (p.live_runtime) runtime = p.live_runtime;
    recent = p.recent || computeRollingRecent(allRecords, Math.floor(Date.now() / 1000));
  }

  async function fetchFullSync(qRange = null) {
    if (!payloadMeta.live) return;
    const url = qRange ? `/api/usage?range=${encodeURIComponent(qRange)}` : '/api/usage';
    try {
      const resp = await fetch(url, { cache: 'no-store' });
      if (resp.ok) {
        const p = await resp.json();
        livePendingRefresh = false;
        replaceFromPayload(p);
      }
    } catch {
      // retry on next SSE/timer cycle
    }
  }

  function fetchRangeIfNeeded(nextRange) {
    if (!payloadMeta.live || payloadMeta.loaded_since == null) return;
    const b = rangeBounds(nextRange, refTs);
    if (!b.secs || b.prevStart < payloadMeta.loaded_since) {
      fetchFullSync(b.secs ? nextRange : 'all');
    }
  }

  function setView(next) {
    view = next;
    syncHash();
  }

  function setRange(next) {
    range = next;
    customSince = null;
    customUntil = null;
    fetchRangeIfNeeded(next);
    syncHash();
  }

  function setBrushRange(sinceTs, untilTs) {
    if (!Number.isFinite(sinceTs) || !Number.isFinite(untilTs) || untilTs <= sinceTs) return;
    customSince = Math.floor(sinceTs);
    customUntil = Math.floor(untilTs);
    syncHash();
    announce('Zoomed time range');
  }

  function clearBrushRange() {
    customSince = null;
    customUntil = null;
    syncHash();
  }

  function setModel(next, disableFollow = true) {
    if (disableFollow && followLiveModel) {
      followLiveModel = false;
      try { localStorage.setItem(FOLLOW_KEY, 'false'); } catch {}
    }
    model = next;
    syncHash();
  }

  function toggleFollowLiveModel() {
    followLiveModel = !followLiveModel;
    try { localStorage.setItem(FOLLOW_KEY, String(followLiveModel)); } catch {}
    if (followLiveModel) {
      const lm = detectLiveModel();
      if (lm) model = lm;
    } else {
      model = '';
    }
    syncHash();
    announce(followLiveModel ? 'Following live active model' : 'Showing all models');
  }

  function setClient(next) {
    client = next;
    syncHash();
  }

  function toggleHideNoise() {
    hideNoise = !hideNoise;
    try { localStorage.setItem(HIDE_NOISE_KEY, String(hideNoise)); } catch {}
    announce(hideNoise ? 'Hiding none/unknown/python noise' : 'Showing all traffic');
  }

  function setEngine(next) {
    engine = next;
    syncHash();
  }

  function setCls(next) {
    cls = next;
    syncHash();
  }

  function setStatus(next) {
    status = next;
    syncHash();
  }

  function setSessionFilter(next) {
    sessionFilter = next;
    syncHash();
  }

  function openSession(sessionId) {
    sessionFilter = sessionId;
    logsSubTab = 'sessions';
    view = 'logs';
    selectedRecord = null;
    syncHash();
  }

  function openExplore(preset = {}) {
    exploreOpts = { ...exploreOpts, ...preset };
    view = 'explore';
    syncHash();
  }

  function openLogs(sub = 'generations') {
    logsSubTab = sub;
    view = 'logs';
    syncHash();
  }

  function filterPair(m, c, e = '') {
    if (followLiveModel) {
      followLiveModel = false;
      try { localStorage.setItem(FOLLOW_KEY, 'false'); } catch {}
    }
    model = m || '';
    client = c || '';
    if (e) engine = e;
    selectedRecord = null;
    syncHash();
  }

  function resetFilters() {
    range = '24h';
    customSince = null;
    customUntil = null;
    cls = 'all';
    model = followLiveModel ? detectLiveModel() : '';
    client = '';
    engine = '';
    status = 'all';
    sessionFilter = '';
    syncHash();
    announce('Reset all filters to defaults');
  }

  function setThemeMode(mode) {
    theme = applyTheme(mode, true);
  }

  function togglePause() {
    if (!payloadMeta.live) return;
    livePaused = !livePaused;
    if (livePaused) {
      sseState = 'paused';
      announce('Live stream paused');
    } else {
      sseState = 'live';
      if (livePendingRefresh) fetchFullSync();
      announce('Live stream resumed');
    }
  }

  function updateThresholds(next) {
    thresholds = { ...thresholds, ...next };
    dismissedAlerts = {};
    try { localStorage.setItem(ALERTS_KEY, JSON.stringify(thresholds)); } catch {}
  }

  function dismissAlert(id) {
    dismissedAlerts = { ...dismissedAlerts, [id]: true };
  }

  function dismissHealthBanner() {
    if (healthDegraded) dismissedHealthSig = healthDegraded.sig;
  }

  function setPricingStatus(msg) {
    pricingState.statusMsg = msg;
    clearTimeout(statusTimer);
    if (msg) {
      statusTimer = setTimeout(() => {
        if (pricingState.statusMsg === msg) pricingState.statusMsg = '';
      }, 5000);
    }
  }

  function applyPricingPayload(data) {
    if (!data) return;
    pricingState.data = data;
    if (data.cost) {
      payloadMeta = {
        ...payloadMeta,
        version: data.version ?? payloadMeta.version,
        cost: data.cost,
      };
    }
  }

  async function loadPricing() {
    if (!payloadMeta.live) return null;
    pricingState.loading = true;
    pricingState.error = '';
    try {
      const resp = await fetch('/api/prices', { cache: 'no-store' });
      const data = await resp.json().catch(() => ({}));
      if (!resp.ok) {
        pricingState.error = data.error || `Failed loading prices (HTTP ${resp.status})`;
        return null;
      }
      applyPricingPayload(data);
      return data;
    } catch {
      pricingState.error = 'Could not reach server to load prices';
      return null;
    } finally {
      pricingState.loading = false;
    }
  }

  async function syncPrices(source = '') {
    if (!payloadMeta.live || pricingState.syncing) return { ok: false };
    pricingState.syncing = true;
    pricingState.error = '';
    const chosen = source || pricingState.data?.synced?.source || 'models.dev';
    try {
      const resp = await fetch('/api/prices/sync', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ source: chosen }),
      });
      const data = await resp.json().catch(() => ({}));
      if (!resp.ok) {
        const err = data.error || `Price update failed (HTTP ${resp.status})`;
        pricingState.error = err;
        announce(err);
        return { ok: false, error: err };
      }
      applyPricingPayload(data);
      const count = data.synced?.entries;
      const msg = count
        ? `Updated ${count.toLocaleString()} prices from ${data.synced.source}`
        : `Updated prices from ${chosen}`;
      setPricingStatus(msg);
      announce(msg);
      return { ok: true, data };
    } catch {
      const err = 'Could not update reference prices';
      pricingState.error = err;
      announce(err);
      return { ok: false, error: err };
    } finally {
      pricingState.syncing = false;
    }
  }

  async function searchPriceCatalog(q = '', limit = 30) {
    if (!payloadMeta.live) return { source: 'bundled', total: 0, items: [] };
    try {
      const params = new URLSearchParams();
      if (q) params.set('q', q);
      params.set('limit', String(limit));
      const resp = await fetch(`/api/prices/catalog?${params.toString()}`, { cache: 'no-store' });
      if (!resp.ok) return { source: 'bundled', total: 0, items: [] };
      return await resp.json();
    } catch {
      return { source: 'bundled', total: 0, items: [] };
    }
  }

  async function savePriceMapping(mapping) {
    if (!payloadMeta.live) return { ok: false, error: 'Live server required' };
    pricingState.saving = true;
    pricingState.error = '';
    try {
      const resp = await fetch('/api/prices/mappings', {
        method: 'PUT',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(mapping),
      });
      const data = await resp.json().catch(() => ({}));
      if (!resp.ok) {
        const err = data.error || `Failed saving mapping (HTTP ${resp.status})`;
        pricingState.error = err;
        return { ok: false, error: err };
      }
      applyPricingPayload(data);
      const msg = `Saved price mapping for ${mapping.model}`;
      setPricingStatus(msg);
      announce(msg);
      return { ok: true, data };
    } catch {
      const err = 'Could not save price mapping';
      pricingState.error = err;
      return { ok: false, error: err };
    } finally {
      pricingState.saving = false;
    }
  }

  async function deletePriceMapping(modelName) {
    if (!payloadMeta.live) return { ok: false, error: 'Live server required' };
    pricingState.saving = true;
    pricingState.error = '';
    try {
      const resp = await fetch(`/api/prices/mappings?model=${encodeURIComponent(modelName)}`, {
        method: 'DELETE',
      });
      const data = await resp.json().catch(() => ({}));
      if (!resp.ok) {
        const err = data.error || `Failed resetting mapping (HTTP ${resp.status})`;
        pricingState.error = err;
        return { ok: false, error: err };
      }
      if (data.pricing) applyPricingPayload(data.pricing);
      const msg = `Reset price mapping for ${modelName}`;
      setPricingStatus(msg);
      announce(msg);
      return { ok: true, data };
    } catch {
      const err = 'Could not reset price mapping';
      pricingState.error = err;
      return { ok: false, error: err };
    } finally {
      pricingState.saving = false;
    }
  }

  function openPricing(focusModel = '') {
    selectedRecord = null;
    shortcutsOpen = false;
    pricingFocusModel = focusModel || '';
    pricingOpen = true;
    loadPricing();
  }

  function closePricing() {
    pricingOpen = false;
    pricingFocusModel = '';
  }

  function exportCsv() {
    const csv = buildCsv(currentRows, payloadMeta.cost, payloadMeta.tz);
    const blob = new Blob([csv], { type: 'text/csv;charset=utf-8' });
    const url = URL.createObjectURL(blob);
    const a = document.createElement('a');
    a.href = url;
    a.download = `ghnt-${range}-${new Date().toISOString().slice(0, 10)}.csv`;
    document.body.appendChild(a);
    a.click();
    a.remove();
    setTimeout(() => URL.revokeObjectURL(url), 1000);
    announce(`Exported ${currentRows.length} requests to CSV`);
  }

  function startBackgroundServices() {
    if (typeof window === 'undefined') return () => {};
    const cleanups = [];

    // Theme cross-tab sync
    cleanups.push(watchThemeStorage((next) => { theme = next; }));

    // URL hash navigation (browser back/forward)
    const onHash = () => {
      const h = parseHashState(window.location.hash);
      view = h.view || 'overview';
      logsSubTab = h.tab || (h.view === 'sessions' ? 'sessions' : 'generations');
      range = h.range || '24h';
      cls = h.cls || 'all';
      model = h.model || '';
      client = h.client || '';
      engine = h.engine || '';
      status = h.status || 'all';
      sessionFilter = h.session || '';
      customSince = h.since ?? null;
      customUntil = h.until ?? null;
      if (h.metric || h.group || h.sub || h.rollup || h.top != null || h.rank) {
        exploreOpts = {
          metric: h.metric || 'tokens',
          groupBy: h.group || 'model',
          subgroupBy: h.sub || '',
          rollup: h.rollup || 'auto',
          topN: h.top ?? 10,
          rankBy: h.rank || 'sum',
        };
      }
      if (h.tmetric) trendsMetric = h.tmetric;
      if (h.view === 'bench') {
        bench.applyHash(h);
        bench.ensureLoaded();
      }
    };
    window.addEventListener('hashchange', onHash);
    cleanups.push(() => window.removeEventListener('hashchange', onHash));

    // Initial followLiveModel sync if explicitly enabled by user
    if (followLiveModel) {
      const lm = detectLiveModel();
      if (lm) model = lm;
    }

    if (!payloadMeta.live) {
      return () => cleanups.forEach((fn) => fn());
    }

    // Live SSE connection
    const es = new EventSource('/events');
    let hasConnected = false;
    let resyncInFlight = false;
    const triggerResync = () => {
      if (resyncInFlight) return;
      resyncInFlight = true;
      fetchFullSync().finally(() => { resyncInFlight = false; });
    };

    es.onopen = () => {
      if (!livePaused) sseState = 'live';
      if (hasConnected && !livePaused) triggerResync();
      hasConnected = true;
    };
    es.onerror = () => {
      if (!livePaused) sseState = 'reconnecting';
    };

    es.addEventListener('runtime', (evt) => {
      let msg;
      try { msg = JSON.parse(evt.data); } catch { return; }
      if (msg.live_runtime) runtime = msg.live_runtime;
      if (msg.recent) recent = msg.recent;
      if (livePaused) return;
      sseState = 'live';
      if (msg.version != null && payloadMeta.version != null && msg.version !== payloadMeta.version) {
        triggerResync();
        return;
      }
      if (followLiveModel) {
        const lm = detectLiveModel();
        if (lm && lm !== model) {
          model = lm;
          syncHash();
        }
      }
    });

    es.addEventListener('delta', (evt) => {
      let msg;
      try { msg = JSON.parse(evt.data); } catch { return; }
      if (livePaused) {
        livePendingRefresh = true;
        return;
      }
      if (payloadMeta.version != null && msg.version != null && msg.version > payloadMeta.version + 1) {
        triggerResync();
        return;
      }
      payloadMeta.version = msg.version ?? payloadMeta.version;
      if (msg.generated_at) payloadMeta.generated_at = msg.generated_at;
      if (msg.skipped_lines != null) payloadMeta.skipped_lines = msg.skipped_lines;
      if (msg.db_total_records != null) payloadMeta.db_total_records = msg.db_total_records;
      const dicts = {
        models: msg.models || payloadMeta.dicts.models,
        clients: msg.clients || payloadMeta.dicts.clients,
        engines: msg.engines || payloadMeta.dicts.engines,
        vias: msg.vias || payloadMeta.dicts.vias,
        finishes: msg.finishes || payloadMeta.dicts.finishes,
      };
      payloadMeta.dicts = dicts;

      const added = msg.appended || [];
      if (added.length) {
        const decoded = added.map((t) => decodeRecord(t, dicts, interactiveSet));
        const nextFlash = new Set(flashKeys);
        for (const r of decoded) nextFlash.add(r.key);
        flashKeys = nextFlash;

        const merged = allRecords.concat(decoded);
        merged.sort((a, b) => a.ts - b.ts);
        allRecords = merged;

        setTimeout(() => {
          const pruned = new Set(flashKeys);
          for (const r of decoded) pruned.delete(r.key);
          flashKeys = pruned;
        }, 1800);
      }
      if (msg.max_ts != null) payloadMeta.max_ts = Math.max(payloadMeta.max_ts || 0, msg.max_ts);
      refTs = Math.max(Math.floor(Date.now() / 1000), payloadMeta.max_ts || refTs);
      recent = computeRollingRecent(allRecords, Math.floor(Date.now() / 1000));
    });

    es.addEventListener('reset', () => {
      if (livePaused) {
        livePendingRefresh = true;
        return;
      }
      triggerResync();
    });

    es.addEventListener('bench_progress', (evt) => {
      let msg;
      try { msg = JSON.parse(evt.data); } catch { return; }
      bench.handleProgressEvent(msg);
    });

    cleanups.push(() => es.close());

    // Poll /health for degraded diagnostics + advance rolling window clock
    const pollHealth = async () => {
      try {
        const r = await fetch('/health', { cache: 'no-store' });
        if (r.ok) health = await r.json();
      } catch {
        // ignore transient network errors
      }
    };
    pollHealth();
    const healthTimer = setInterval(() => {
      if (!livePaused) {
        const now = Math.floor(Date.now() / 1000);
        refTs = Math.max(now, payloadMeta.max_ts || 0);
        recent = computeRollingRecent(allRecords, now);
      }
      pollHealth();
    }, 15000);
    cleanups.push(() => clearInterval(healthTimer));

    return () => cleanups.forEach((fn) => fn());
  }

  return {
    get meta() { return payloadMeta; },
    get allRecords() { return allRecords; },
    get refTs() { return refTs; },
    get runtime() { return runtime; },
    get recent() { return recent; },
    get health() { return health; },
    get healthDegraded() { return healthDegraded; },
    get activeAlerts() { return activeAlerts; },
    get reliabilityIssueCount() { return reliabilityIssueCount; },

    get view() { return view; },
    get range() { return range; },
    get customSince() { return customSince; },
    get customUntil() { return customUntil; },
    get cls() { return cls; },
    get model() { return model; },
    get client() { return client; },
    get engine() { return engine; },
    get status() { return status; },
    get sessionFilter() { return sessionFilter; },
    get followLiveModel() { return followLiveModel; },
    get hideNoise() { return hideNoise; },

    get livePaused() { return livePaused; },
    get sseState() { return sseState; },
    get flashKeys() { return flashKeys; },
    get selectedActiveModelIdx() { return selectedActiveModelIdx; },
    set selectedActiveModelIdx(v) { selectedActiveModelIdx = v; },

    get theme() { return theme; },
    get selectedRecord() { return selectedRecord; },
    set selectedRecord(v) {
      selectedRecord = v;
      if (v) {
        shortcutsOpen = false;
        pricingOpen = false;
      }
    },
    get shortcutsOpen() { return shortcutsOpen; },
    set shortcutsOpen(v) {
      shortcutsOpen = v;
      if (v) {
        selectedRecord = null;
        pricingOpen = false;
      }
    },
    get pricingOpen() { return pricingOpen; },
    get pricingFocusModel() { return pricingFocusModel; },
    get pricingState() { return pricingState; },
    get unmappedModels() { return unmappedModels; },
    get unmappedInWindow() { return unmappedInWindow; },
    get thresholds() { return thresholds; },
    get compareIds() { return compareIds; },
    set compareIds(v) { compareIds = v; },
    get srAnnouncement() { return srAnnouncement; },

    get heroMode() { return heroMode; },
    set heroMode(v) { heroMode = v; },
    get bucketMode() { return bucketMode; },
    set bucketMode(v) { bucketMode = v; },
    get perfMode() { return perfMode; },
    set perfMode(v) { perfMode = v; },
    get hmapMode() { return hmapMode; },
    set hmapMode(v) { hmapMode = v; },
    get logsSubTab() { return logsSubTab; },
    set logsSubTab(v) { logsSubTab = v; syncHash(); },
    get exploreOpts() { return exploreOpts; },
    set exploreOpts(v) { exploreOpts = v; syncHash(); },
    get trendsMetric() { return trendsMetric; },
    set trendsMetric(v) { trendsMetric = v; syncHash(); },
    get filtersOpen() { return filtersOpen; },
    set filtersOpen(v) { filtersOpen = v; },
    get sidebarCollapsed() { return sidebarCollapsed; },
    set sidebarCollapsed(v) { sidebarCollapsed = v; },

    get modelOptions() { return modelOptions; },
    get clientOptions() { return clientOptions; },
    get engineOptions() { return engineOptions; },

    get bounds() { return bounds; },
    get currentRows() { return currentRows; },
    get previousRows() { return previousRows; },
    get summary() { return summary; },
    get prevSummary() { return prevSummary; },
    get buckets() { return buckets; },
    get sparklines() { return sparklines; },
    get matrix() { return matrix; },
    get heatmap() { return heatmap; },
    get sessions() { return sessions; },
    get cacheDiagnostics() { return cacheDiagnostics; },
    get comparison() { return comparison; },
    get reliability() { return reliability; },
    get bench() { return bench; },

    announce,
    setView,
    setRange,
    setBrushRange,
    clearBrushRange,
    setModel,
    toggleFollowLiveModel,
    setClient,
    toggleHideNoise,
    setEngine,
    setCls,
    setStatus,
    setSessionFilter,
    openSession,
    openExplore,
    openLogs,
    filterPair,
    resetFilters,
    setThemeMode,
    togglePause,
    updateThresholds,
    dismissAlert,
    dismissHealthBanner,
    openPricing,
    closePricing,
    loadPricing,
    syncPrices,
    searchPriceCatalog,
    savePriceMapping,
    deletePriceMapping,
    exportCsv,
    startBackgroundServices,
  };
}
