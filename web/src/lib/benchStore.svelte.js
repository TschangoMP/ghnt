// Svelte 5 Runes sub-store for Benchmarks (`store.bench`).
// Works in both live HTTP+SSE mode (`/api/bench/*` + `event: bench_progress`)
// and offline exported HTML reports (read-only over `initialBenchRuns`).

const DEFAULT_STATUS = {
  running: false,
  run_id: null,
  suite_id: null,
  model: null,
  engine: null,
  phase: 'idle',
  step_index: 0,
  step_total: 0,
  point_label: '',
  rep: 0,
  reps_total: 0,
  live_tps: null,
  peak_vram_bytes: null,
  gpu_temp_c: null,
  elapsed_ms: 0,
  started_ts: null,
  cancelling: false,
};

const ASC_METRICS = new Set(['ttft_ms', 'ttfa_ms', 'peak_vram_bytes']);

export function createBenchStore({ live, initialRuns = [], hashInit = {}, onStateChange, announce }) {
  const staticRuns = Array.isArray(initialRuns) ? initialRuns : [];

  let tab = $state(hashInit.btab || 'best');
  let suiteId = $state(hashInit.bsuite || 'standard');
  let metric = $state(hashInit.bmetric || 'tg_tps');
  let hardware = $state(hashInit.bhw ?? ''); // '' = This machine, 'all' = All hardware, or fp
  let engine = $state(hashInit.bengine || '');
  let depth = $state(hashInit.bdepth ?? null);
  let includeImported = $state(Boolean(hashInit.bimp));

  let historySuite = $state('all');
  let historyEngine = $state('');
  let historyStatus = $state('completed');
  let historyQuery = $state('');
  let historyPage = $state(1);

  let suites = $state([]);
  let capabilities = $state({
    can_run: false,
    can_delete: false,
    can_import: false,
    read_only: !live,
    demo: false,
    reason: live ? null : 'Offline exported report (read-only)',
  });
  let targets = $state([]);
  let currentHwFingerprint = $state(null);
  let currentHwLabel = $state(null);

  let status = $state({ ...DEFAULT_STATUS });
  let leaderboard = $state({
    suite_id: hashInit.bsuite || 'standard',
    metric: hashInit.bmetric || 'tg_tps',
    depth: hashInit.bdepth ?? null,
    current_hardware_fingerprint: null,
    current_hardware_label: null,
    items: [],
    facets: { suites: [], engines: [], harnesses: [], depths: [], hardwares: [], imported_runs: 0 },
  });
  let runsPage = $state({ page: 1, limit: 50, total: 0, items: [] });

  let loading = $state(false);
  let initialized = $state(false);
  let error = $state('');

  let runModalOpen = $state(false);
  let importModalOpen = $state(false);
  let rerunPrefill = $state(null);
  let starting = $state(false);
  let modalError = $state('');

  let selectedRunId = $state(hashInit.brun || '');
  let selectedDetail = $state(null);
  let detailLoading = $state(false);

  let compareIds = $state(Array.isArray(hashInit.bcmp) ? hashInit.bcmp.slice(0, 4) : []);
  let compareRuns = $state([]);
  let compareLoading = $state(false);

  function notifyHash() {
    onStateChange?.();
  }

  function computeStaticLeaderboard() {
    const completed = staticRuns.filter((r) => r.status === 'completed');
    const facets = {
      suites: [...new Set(completed.map((r) => r.suite_id).filter(Boolean))].sort(),
      engines: [...new Set(completed.map((r) => r.engine).filter(Boolean))].sort(),
      harnesses: [...new Set(completed.map((r) => r.harness).filter(Boolean))].sort(),
      depths: [],
      hardwares: [],
      imported_runs: completed.filter((r) => r.source === 'imported_json').length,
    };
    const hwMap = new Map();
    const depthSet = new Set();
    for (const r of completed) {
      if (r.hardware_fingerprint) {
        const prev = hwMap.get(r.hardware_fingerprint) || { fingerprint: r.hardware_fingerprint, label: r.hardware_label || r.hardware_fingerprint, runs: 0 };
        prev.runs += 1;
        hwMap.set(r.hardware_fingerprint, prev);
      }
      if (suiteId === 'all' || r.suite_id === suiteId) {
        for (const p of r.points || []) {
          if (p.cold_vs_warm === 'cold' && p.target_depth > 0) depthSet.add(p.target_depth);
        }
      }
    }
    facets.hardwares = [...hwMap.values()].sort((a, b) => b.runs - a.runs);
    facets.depths = [...depthSet].sort((a, b) => a - b);

    const asc = ASC_METRICS.has(metric);
    const groups = new Map();
    for (const r of completed) {
      if (!includeImported && r.source === 'imported_json') continue;
      if (suiteId !== 'all' && r.suite_id !== suiteId) continue;
      if (engine && r.engine !== engine) continue;
      if (hardware && hardware !== 'all' && r.hardware_fingerprint !== hardware) continue;
      let pt = null;
      let val = r[metric] ?? null;
      if (depth != null) {
        pt = (r.points || []).find((p) => p.target_depth === depth && p.cold_vs_warm === 'cold') || null;
        if (!pt) continue;
        val = pt[metric] ?? null;
      }
      const key = `${r.model}|${r.quant}|${r.kv_quant}|${r.engine}|${r.harness}|${r.hardware_fingerprint}`;
      const existing = groups.get(key);
      if (!existing) {
        groups.set(key, { run: r, point: pt, metric_value: val, run_count_in_group: 1 });
      } else {
        existing.run_count_in_group += 1;
        const better =
          val != null &&
          (existing.metric_value == null || (asc ? val < existing.metric_value : val > existing.metric_value));
        if (better) {
          existing.run = r;
          existing.point = pt;
          existing.metric_value = val;
        }
      }
    }
    const sorted = [...groups.values()].sort((a, b) => {
      if (a.metric_value == null && b.metric_value == null) return b.run.ts - a.run.ts;
      if (a.metric_value == null) return 1;
      if (b.metric_value == null) return -1;
      return asc ? a.metric_value - b.metric_value : b.metric_value - a.metric_value;
    });
    leaderboard = {
      suite_id: suiteId,
      metric,
      depth,
      current_hardware_fingerprint: null,
      current_hardware_label: null,
      items: sorted.map((it, i) => ({ rank: i + 1, ...it })),
      facets,
    };
  }

  function computeStaticHistory() {
    const q = historyQuery.trim().toLowerCase();
    const filtered = staticRuns.filter((r) => {
      if (historySuite !== 'all' && r.suite_id !== historySuite) return false;
      if (historyEngine && r.engine !== historyEngine) return false;
      if (historyStatus !== 'all' && r.status !== historyStatus) return false;
      if (q) {
        const hay = `${r.model} ${r.engine} ${r.quant} ${r.hardware_label} ${r.notes}`.toLowerCase();
        if (!hay.includes(q)) return false;
      }
      return true;
    });
    const limit = 50;
    const start = (historyPage - 1) * limit;
    runsPage = {
      page: historyPage,
      limit,
      total: filtered.length,
      items: filtered.slice(start, start + limit),
    };
  }

  async function refreshSuites() {
    if (!live) {
      suites = [
        { id: 'quick', name: 'Quick', est_duration_s: 20, points: [] },
        { id: 'standard', name: 'Standard', est_duration_s: 90, points: [] },
      ];
      return;
    }
    try {
      const r = await fetch('/api/bench/suites', { cache: 'no-store' });
      if (!r.ok) return;
      const data = await r.json();
      suites = data.suites || [];
      if (data.capabilities) capabilities = data.capabilities;
      targets = data.targets || [];
      currentHwFingerprint = data.current_hardware_fingerprint || null;
      currentHwLabel = data.current_hardware_label || null;
    } catch {
      // ignore transient network error
    }
  }

  async function refreshStatus() {
    if (!live) return;
    try {
      const r = await fetch('/api/bench/status', { cache: 'no-store' });
      if (r.ok) status = await r.json();
    } catch {
      // ignore
    }
  }

  async function refreshLeaderboard() {
    if (!live) {
      computeStaticLeaderboard();
      return;
    }
    loading = true;
    error = '';
    try {
      const params = new URLSearchParams();
      params.set('suite_id', suiteId || 'standard');
      params.set('metric', metric || 'tg_tps');
      if (depth != null && depth > 0) params.set('depth', String(depth));
      // Empty hardware string means "This machine" when we know currentHwFingerprint
      if (hardware === 'all') {
        params.set('hardware', 'all');
      } else if (hardware) {
        params.set('hardware', hardware);
      } else if (currentHwFingerprint) {
        params.set('hardware', currentHwFingerprint);
      }
      if (engine) params.set('engine', engine);
      if (includeImported) params.set('include_imported', 'true');

      const r = await fetch(`/api/bench/leaderboard?${params.toString()}`, { cache: 'no-store' });
      if (!r.ok) {
        const body = await r.json().catch(() => ({}));
        error = body.error || `Failed loading leaderboard (HTTP ${r.status})`;
        return;
      }
      const data = await r.json();
      leaderboard = data;
      if (data.current_hardware_fingerprint) {
        currentHwFingerprint = data.current_hardware_fingerprint;
        currentHwLabel = data.current_hardware_label || currentHwLabel;
      }
    } catch (e) {
      error = String(e?.message || e);
    } finally {
      loading = false;
    }
  }

  async function refreshHistory() {
    if (!live) {
      computeStaticHistory();
      return;
    }
    loading = true;
    error = '';
    try {
      const params = new URLSearchParams();
      if (historySuite && historySuite !== 'all') params.set('suite_id', historySuite);
      if (historyEngine) params.set('engine', historyEngine);
      if (historyStatus && historyStatus !== 'all') params.set('status', historyStatus);
      if (historyQuery.trim()) params.set('q', historyQuery.trim());
      params.set('page', String(historyPage));
      params.set('limit', '50');
      const r = await fetch(`/api/bench/runs?${params.toString()}`, { cache: 'no-store' });
      if (!r.ok) {
        const body = await r.json().catch(() => ({}));
        error = body.error || `Failed loading benchmark history (HTTP ${r.status})`;
        return;
      }
      runsPage = await r.json();
    } catch (e) {
      error = String(e?.message || e);
    } finally {
      loading = false;
    }
  }

  async function ensureLoaded() {
    if (!initialized) {
      initialized = true;
      await Promise.all([refreshSuites(), refreshStatus()]);
    } else if (live) {
      refreshSuites();
    }
    if (tab === 'history') {
      await refreshHistory();
    } else {
      await refreshLeaderboard();
    }
    if (selectedRunId && (!selectedDetail || selectedDetail.id !== selectedRunId)) {
      await loadRunDetail(selectedRunId);
    }
    if (compareIds.length >= 2) {
      await refreshCompare();
    }
  }

  async function refreshCompare() {
    if (compareIds.length < 2) {
      compareRuns = [];
      return;
    }
    if (!live) {
      compareRuns = compareIds
        .map((id) => staticRuns.find((r) => r.id === id))
        .filter(Boolean);
      return;
    }
    compareLoading = true;
    try {
      const r = await fetch(`/api/bench/compare?ids=${encodeURIComponent(compareIds.join(','))}`, {
        cache: 'no-store',
      });
      if (r.ok) {
        const data = await r.json();
        compareRuns = data.runs || [];
      }
    } catch {
      // ignore
    } finally {
      compareLoading = false;
    }
  }

  function toggleCompare(id) {
    if (!id) return;
    if (compareIds.includes(id)) {
      compareIds = compareIds.filter((x) => x !== id);
    } else {
      if (compareIds.length >= 4) {
        announce?.('Maximum 4 runs can be compared at once');
        return;
      }
      compareIds = [...compareIds, id];
    }
    notifyHash();
    refreshCompare();
  }

  function clearCompare() {
    compareIds = [];
    compareRuns = [];
    notifyHash();
  }

  async function captureSession(payload) {
    if (!live) return { ok: false, error: 'Offline report is read-only' };
    try {
      const r = await fetch('/api/bench/capture-session', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(payload),
      });
      const data = await r.json().catch(() => ({}));
      if (!r.ok) {
        return { ok: false, error: data.error || `Failed capturing session (HTTP ${r.status})` };
      }
      announce?.(`Saved ${data.harness || 'harness'} session as benchmark`);
      if (initialized) {
        await Promise.all([refreshLeaderboard(), refreshHistory()]);
      }
      return { ok: true, detail: data };
    } catch (e) {
      return { ok: false, error: String(e?.message || e) };
    }
  }

  function openImportModal() {
    importModalOpen = true;
  }

  function closeImportModal() {
    importModalOpen = false;
  }

  async function importRuns(rawJsonText) {
    if (!live) return { ok: false, error: 'Offline report is read-only' };
    try {
      const r = await fetch('/api/bench/import', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: rawJsonText,
      });
      const data = await r.json().catch(() => ({}));
      if (!r.ok) {
        return { ok: false, error: data.error || `Import failed (HTTP ${r.status})` };
      }
      const n = data.imported?.length || 0;
      const dup = data.skipped_duplicates || 0;
      announce?.(`Imported ${n} benchmark run(s)${dup ? ` (${dup} duplicates skipped)` : ''}`);
      await Promise.all([refreshLeaderboard(), refreshHistory()]);
      return {
        ok: true,
        imported: data.imported || [],
        skipped_duplicates: dup,
        format: data.format || 'ghnt_bench_v1',
      };
    } catch (e) {
      return { ok: false, error: String(e?.message || e) };
    }
  }

  async function compareWithBestLocal(importedRun) {
    if (!importedRun?.id) return;
    tab = 'best';
    suiteId = importedRun.suite_id || 'standard';
    hardware = 'all';
    engine = '';
    depth = null;
    includeImported = true;
    notifyHash();
    await refreshLeaderboard();

    const items = leaderboard.items || [];
    const sameModelLocal = items.find(
      (it) => it.run.source !== 'imported_json' && it.run.model === importedRun.model
    );
    const anyLocal = items.find((it) => it.run.source !== 'imported_json');
    const localBest = sameModelLocal || anyLocal;

    if (localBest) {
      compareIds = [localBest.run.id, importedRun.id];
      notifyHash();
      await refreshCompare();
    } else {
      await openRunDrawer(importedRun.id);
    }
  }

  async function loadRunDetail(id) {
    if (!id) {
      selectedDetail = null;
      return;
    }
    if (!live) {
      selectedDetail = staticRuns.find((r) => r.id === id) || null;
      return;
    }
    detailLoading = true;
    try {
      const r = await fetch(`/api/bench/runs/${encodeURIComponent(id)}`, { cache: 'no-store' });
      if (r.ok) {
        selectedDetail = await r.json();
      } else {
        selectedDetail = null;
      }
    } catch {
      selectedDetail = null;
    } finally {
      detailLoading = false;
    }
  }

  async function openRunDrawer(id) {
    selectedRunId = id || '';
    notifyHash();
    await loadRunDetail(id);
  }

  function closeRunDrawer() {
    selectedRunId = '';
    selectedDetail = null;
    notifyHash();
  }

  function setTab(next) {
    tab = next === 'history' ? 'history' : 'best';
    notifyHash();
    if (tab === 'history') refreshHistory();
    else refreshLeaderboard();
  }

  function setSuiteId(next) {
    suiteId = next || 'standard';
    depth = null;
    notifyHash();
    refreshLeaderboard();
  }

  function setMetric(next) {
    metric = next || 'tg_tps';
    notifyHash();
    refreshLeaderboard();
  }

  function setHardware(next) {
    hardware = next ?? '';
    notifyHash();
    refreshLeaderboard();
  }

  function setEngine(next) {
    engine = next || '';
    notifyHash();
    refreshLeaderboard();
  }

  function setDepth(next) {
    depth = next != null && Number(next) > 0 ? Number(next) : null;
    notifyHash();
    refreshLeaderboard();
  }

  function setIncludeImported(next) {
    includeImported = Boolean(next);
    notifyHash();
    refreshLeaderboard();
  }

  function setHistorySuite(next) {
    historySuite = next || 'all';
    historyPage = 1;
    refreshHistory();
  }

  function setHistoryEngine(next) {
    historyEngine = next || '';
    historyPage = 1;
    refreshHistory();
  }

  function setHistoryStatus(next) {
    historyStatus = next === 'all' ? 'all' : 'completed';
    historyPage = 1;
    refreshHistory();
  }

  function setHistoryQuery(next) {
    historyQuery = next || '';
    historyPage = 1;
    refreshHistory();
  }

  function setHistoryPage(p) {
    historyPage = Math.max(1, Number(p) || 1);
    refreshHistory();
  }

  function openRunModal(prefill = null) {
    modalError = '';
    rerunPrefill = prefill;
    runModalOpen = true;
    if (live) refreshSuites();
  }

  function closeRunModal() {
    runModalOpen = false;
    modalError = '';
    rerunPrefill = null;
  }

  async function startRun(payload) {
    if (!live) return false;
    starting = true;
    modalError = '';
    error = '';
    try {
      const r = await fetch('/api/bench/run', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(payload),
      });
      const data = await r.json().catch(() => ({}));
      if (!r.ok) {
        modalError = data.error || `Could not start benchmark (HTTP ${r.status})`;
        if (r.status === 409 && data.status) status = data.status;
        return false;
      }
      if (data.status) status = data.status;
      runModalOpen = false;
      rerunPrefill = null;
      announce?.(`Started ${payload.suite_id || 'standard'} benchmark`);
      return true;
    } catch (e) {
      modalError = String(e?.message || e);
      return false;
    } finally {
      starting = false;
    }
  }

  async function cancelRun() {
    if (!live) return;
    try {
      const r = await fetch('/api/bench/cancel', { method: 'POST' });
      const data = await r.json().catch(() => ({}));
      if (data.status) status = data.status;
      announce?.('Cancelling benchmark run');
    } catch {
      // ignore
    }
  }

  async function deleteRun(id) {
    if (!live || !id) return false;
    try {
      const r = await fetch(`/api/bench/runs/${encodeURIComponent(id)}`, { method: 'DELETE' });
      if (!r.ok) {
        const body = await r.json().catch(() => ({}));
        error = body.error || `Could not delete run (HTTP ${r.status})`;
        return false;
      }
      if (selectedRunId === id) closeRunDrawer();
      if (compareIds.includes(id)) {
        compareIds = compareIds.filter((x) => x !== id);
        refreshCompare();
      }
      announce?.('Deleted benchmark run');
      await Promise.all([refreshLeaderboard(), refreshHistory()]);
      return true;
    } catch (e) {
      error = String(e?.message || e);
      return false;
    }
  }

  function handleProgressEvent(ev) {
    if (!ev || typeof ev !== 'object') return;
    if (ev.status) status = ev.status;
    if (ev.kind === 'failed' && ev.error) {
      error = ev.error;
      announce?.(`Benchmark failed: ${ev.error}`);
    } else if (ev.kind === 'completed') {
      error = '';
      announce?.('Benchmark completed');
      if (initialized) {
        refreshLeaderboard();
        refreshHistory();
      }
    } else if (ev.kind === 'cancelled') {
      announce?.(ev.message || 'Benchmark cancelled');
      if (initialized && ev.completed_run_id) {
        refreshLeaderboard();
        refreshHistory();
      }
    }
  }

  function applyHash(h) {
    if (h.btab) tab = h.btab;
    if (h.bsuite) suiteId = h.bsuite;
    if (h.bmetric) metric = h.bmetric;
    if (h.bhw != null) hardware = h.bhw;
    if (h.bengine != null) engine = h.bengine;
    depth = h.bdepth ?? null;
    if (h.brun !== undefined && h.brun !== selectedRunId) {
      selectedRunId = h.brun || '';
      if (selectedRunId) loadRunDetail(selectedRunId);
      else selectedDetail = null;
    }
    if (Array.isArray(h.bcmp)) {
      compareIds = h.bcmp.slice(0, 4);
      refreshCompare();
    }
    if (h.bimp !== undefined) {
      includeImported = Boolean(h.bimp);
    }
  }

  return {
    get tab() { return tab; },
    get suiteId() { return suiteId; },
    get metric() { return metric; },
    get hardware() { return hardware; },
    get engine() { return engine; },
    get depth() { return depth; },
    get includeImported() { return includeImported; },

    get historySuite() { return historySuite; },
    get historyEngine() { return historyEngine; },
    get historyStatus() { return historyStatus; },
    get historyQuery() { return historyQuery; },
    get historyPage() { return historyPage; },

    get suites() { return suites; },
    get capabilities() { return capabilities; },
    get targets() { return targets; },
    get currentHwFingerprint() { return currentHwFingerprint; },
    get currentHwLabel() { return currentHwLabel; },

    get status() { return status; },
    get leaderboard() { return leaderboard; },
    get runsPage() { return runsPage; },
    get loading() { return loading; },
    get error() { return error; },
    set error(v) { error = v; },

    get runModalOpen() { return runModalOpen; },
    get importModalOpen() { return importModalOpen; },
    get rerunPrefill() { return rerunPrefill; },
    get starting() { return starting; },
    get modalError() { return modalError; },

    get selectedRunId() { return selectedRunId; },
    get selectedDetail() { return selectedDetail; },
    get detailLoading() { return detailLoading; },
    get compareIds() { return compareIds; },
    get compareRuns() { return compareRuns; },
    get compareLoading() { return compareLoading; },

    ensureLoaded,
    refreshSuites,
    refreshStatus,
    refreshLeaderboard,
    refreshHistory,
    refreshCompare,
    setTab,
    setSuiteId,
    setMetric,
    setHardware,
    setEngine,
    setDepth,
    setIncludeImported,
    setHistorySuite,
    setHistoryEngine,
    setHistoryStatus,
    setHistoryQuery,
    setHistoryPage,
    openRunModal,
    closeRunModal,
    openImportModal,
    closeImportModal,
    importRuns,
    compareWithBestLocal,
    startRun,
    cancelRun,
    openRunDrawer,
    closeRunDrawer,
    deleteRun,
    toggleCompare,
    clearCompare,
    captureSession,
    handleProgressEvent,
    applyHash,
  };
}
