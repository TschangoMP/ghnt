<script>
  import { fmtDate, fmtDateTime, fmtExact, fmtTime } from '../lib/format.js';

  let { store } = $props();

  const RANGES = [
    { id: '1h', label: 'Last 1h' },
    { id: '24h', label: 'Last 24h' },
    { id: '7d', label: 'Last 7d' },
    { id: '14d', label: 'Last 14d' },
    { id: '30d', label: 'Last 30d' },
    { id: '90d', label: 'Last 90d' },
    { id: '1y', label: 'Last year' },
    { id: 'all', label: 'All time' },
  ];

  const isLogs = $derived(store.view === 'logs' || store.view === 'sessions');
  const isBench = $derived(store.view === 'bench');

  const pageTitle = $derived.by(() => {
    if (store.view === 'overview') return 'Overview';
    if (store.view === 'trends') return 'Trends';
    if (store.view === 'explore') return 'Explore';
    if (isLogs) return 'Logs';
    if (store.view === 'cache') return 'Cache';
    if (store.view === 'compare') return 'Compare';
    if (isBench) return 'Benchmarks';
    return 'Reliability';
  });

  const dateSpan = $derived.by(() => {
    const rows = store.currentRows;
    if (!rows.length) return '';
    const tz = store.meta.tz;
    const first = fmtDate(rows[0].ts, tz);
    const last = fmtDate(rows[rows.length - 1].ts, tz);
    if (first === last) return first;
    const y1 = first.slice(-4);
    const y2 = last.slice(-4);
    if (/^\d{4}$/.test(y1) && y1 === y2) {
      return `${first.replace(`, ${y1}`, '')} – ${last.replace(`, ${y2}`, '')}`;
    }
    return `${first} – ${last}`;
  });

  const liveClock = $derived(store.runtime?.ts ? fmtTime(store.runtime.ts, store.meta.tz) : '');
  const liveBtnClass = $derived(
    store.sseState === 'paused' ? 'is-paused' : store.sseState === 'reconnecting' ? 'is-reconn' : 'is-live'
  );
  const liveLabel = $derived(
    store.sseState === 'paused' ? 'Paused' : store.sseState === 'reconnecting' ? 'Reconnecting' : 'Live'
  );
  const activeLiveModel = $derived.by(() => {
    const list = store.runtime?.active_models || [];
    if (!list.length) return '';
    const idx = Math.min(Math.max(0, store.selectedActiveModelIdx), list.length - 1);
    return list[idx]?.model || list[0]?.model || '';
  });

  const chips = $derived.by(() => {
    const out = [];
    if (store.customSince != null && store.customUntil != null) {
      out.push({
        key: 'brush',
        label: `Zoom: ${fmtDateTime(store.customSince, store.meta.tz)} – ${fmtDateTime(store.customUntil, store.meta.tz)}`,
        clear: () => store.clearBrushRange(),
      });
    }
    if (store.cls !== 'all') {
      out.push({ key: 'cls', label: store.cls === 'interactive' ? 'Interactive' : 'Batch', clear: () => store.setCls('all') });
    }
    if (store.model) out.push({ key: 'model', label: store.model, clear: () => store.setModel('') });
    if (store.client) out.push({ key: 'client', label: store.client, clear: () => store.setClient('') });
    if (store.hideNoise) out.push({ key: 'noise', label: 'Noise hidden', clear: () => store.toggleHideNoise() });
    if (store.engine) out.push({ key: 'engine', label: store.engine, clear: () => store.setEngine('') });
    if (store.status !== 'all') {
      const statusLabels = { ok: 'Successful', err: 'HTTP errors', issues: 'All issues', truncated: 'Hit token limit' };
      out.push({ key: 'status', label: statusLabels[store.status] || store.status, clear: () => store.setStatus('all') });
    }
    if (store.sessionFilter) out.push({ key: 'session', label: `Session ${store.sessionFilter.slice(0, 12)}`, clear: () => store.setSessionFilter('') });
    return out;
  });

  const activeFilterCount = $derived(
    (store.cls !== 'all' ? 1 : 0) +
      (store.model ? 1 : 0) +
      (store.client ? 1 : 0) +
      (store.hideNoise ? 1 : 0) +
      (store.engine ? 1 : 0) +
      (store.status !== 'all' ? 1 : 0) +
      (store.sessionFilter ? 1 : 0)
  );
</script>

<header class="top-hdr">
  <div class="top-hdr-row">
    <div class="top-hdr-title">
      <h1>{pageTitle}</h1>
      {#if !isBench && dateSpan}
        <span class="hdr-window num" title="{fmtExact(store.currentRows.length)} {store.currentRows.length === 1 ? 'request' : 'requests'} in window">
          {dateSpan}
        </span>
      {/if}
    </div>

    <div class="hdr-right">
      {#if store.meta.live}
        <button
          type="button"
          class="live-btn {liveBtnClass}"
          aria-pressed={store.livePaused}
          title={store.livePaused ? 'Resume live updates (Space)' : 'Pause live updates (Space)'}
          onclick={() => store.togglePause()}
        >
          <span class="live-dot" aria-hidden="true"></span>
          <span>{liveLabel}</span>
          {#if liveClock}<span class="live-ts num">{liveClock}</span>{/if}
          <span class="live-act" aria-hidden="true">
            {#if store.livePaused}
              <svg viewBox="0 0 12 12" fill="currentColor" width="11" height="11"><path d="M3 1.9L10.1 6L3 10.1Z" /></svg>
            {:else}
              <svg viewBox="0 0 12 12" fill="currentColor" width="11" height="11"><rect x="2.2" y="1.8" width="2.6" height="8.4" /><rect x="7.2" y="1.8" width="2.6" height="8.4" /></svg>
            {/if}
          </span>
        </button>
      {/if}

      {#if !isBench}
        <button
          type="button"
          class={['icon-btn', { 'is-active': store.filtersOpen || activeFilterCount > 0 }]}
          aria-expanded={store.filtersOpen}
          aria-controls="filter-tray"
          title="Filter traffic (f)"
          onclick={() => { store.filtersOpen = !store.filtersOpen; }}
        >
          <svg viewBox="0 0 16 16" width="14" height="14" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" aria-hidden="true">
            <path d="M2.5 4h11M4.5 8h7M6.5 12h3" />
          </svg>
          <span>Filters</span>
          {#if activeFilterCount > 0}
            <span class="filter-count">{activeFilterCount}</span>
          {/if}
        </button>

        <select
          class="range-select"
          aria-label="Time range"
          value={store.range}
          onchange={(e) => store.setRange(e.currentTarget.value)}
        >
          {#each RANGES as r (r.id)}
            <option value={r.id}>{r.label}</option>
          {/each}
        </select>
      {/if}

      <div class="seg" role="group" aria-label="Color theme">
        <button type="button" aria-pressed={store.theme === 'system'} onclick={() => store.setThemeMode('system')}>Auto</button>
        <button type="button" aria-pressed={store.theme === 'light'} onclick={() => store.setThemeMode('light')}>Light</button>
        <button type="button" aria-pressed={store.theme === 'dark'} onclick={() => store.setThemeMode('dark')}>Dark</button>
      </div>
    </div>
  </div>

  {#if isLogs}
    <div class="subtabs" role="tablist" aria-label="Log views">
      <button
        type="button"
        role="tab"
        class="subtab"
        aria-selected={store.view === 'logs' && store.logsSubTab === 'generations'}
        onclick={() => store.openLogs('generations')}
      >Generations</button>
      <button
        type="button"
        role="tab"
        class="subtab"
        aria-selected={store.view === 'sessions' || (store.view === 'logs' && store.logsSubTab === 'sessions')}
        onclick={() => store.openLogs('sessions')}
      >Sessions</button>
      <button
        type="button"
        role="tab"
        class="subtab"
        aria-selected={store.view === 'logs' && store.logsSubTab === 'failures'}
        onclick={() => store.openLogs('failures')}
      >
        <span>Issues</span>
        {#if store.summary.totalIssues > 0}
          <span class="view-count has-issue">{store.summary.totalIssues}</span>
        {/if}
      </button>
    </div>
  {/if}

  {#if isBench}
    <div class="subtabs subtabs-bar" role="tablist" aria-label="Benchmark views">
      <button
        type="button"
        role="tab"
        class="subtab"
        aria-selected={store.bench.tab === 'best'}
        onclick={() => store.bench.setTab('best')}
      >Best of</button>
      <button
        type="button"
        role="tab"
        class="subtab"
        aria-selected={store.bench.tab === 'history'}
        onclick={() => store.bench.setTab('history')}
      >History</button>
      <span class="spacer"></span>
      {#if store.bench.capabilities.can_import}
        <button
          type="button"
          class="btn btn-sm subtabs-cta"
          title="Import community ghnt_bench_v1 or llama-bench JSON"
          onclick={() => store.bench.openImportModal()}
        >
          Import JSON
        </button>
      {/if}
      <button
        type="button"
        class="btn btn-sm btn-primary subtabs-cta"
        disabled={!store.bench.capabilities.can_run || store.bench.status.running}
        title={store.bench.status.running
          ? 'A benchmark is already running'
          : (store.bench.capabilities.reason || 'Run a standardized local model benchmark')}
        onclick={() => store.bench.openRunModal()}
      >
        Run benchmark
      </button>
    </div>
  {/if}

  {#if !isBench && store.filtersOpen}
    <div id="filter-tray" class="filter-tray" role="region" aria-label="Filters">
      <div class="seg" role="group" aria-label="Traffic type">
        <button type="button" aria-pressed={store.cls === 'all'} onclick={() => store.setCls('all')}>All</button>
        <button type="button" aria-pressed={store.cls === 'interactive'} onclick={() => store.setCls('interactive')}>Interactive</button>
        <button type="button" aria-pressed={store.cls === 'non-interactive'} title="Eval, benchmark, and batch runs" onclick={() => store.setCls('non-interactive')}>Batch</button>
      </div>

      <select aria-label="Model" value={store.model} onchange={(e) => store.setModel(e.currentTarget.value)}>
        <option value="">All models</option>
        {#each store.modelOptions as m (m)}
          <option value={m}>{m}</option>
        {/each}
      </select>

      <select aria-label="Harness" value={store.client} onchange={(e) => store.setClient(e.currentTarget.value)}>
        <option value="">All harnesses</option>
        {#each store.clientOptions as c (c)}
          <option value={c}>{c}</option>
        {/each}
      </select>

      <button
        type="button"
        class="follow-pill"
        aria-pressed={store.hideNoise}
        title="Hide none/unknown/python harnesses and none/unknown models from all views. An explicit harness or model selection shows its records again."
        onclick={() => store.toggleHideNoise()}
      >
        <span class="dot" style:background={store.hideNoise ? 'var(--accent)' : 'var(--muted)'}></span>
        <span>Hide noise</span>
      </button>

      {#if store.engineOptions.length > 1}
        <select aria-label="Engine" value={store.engine} onchange={(e) => store.setEngine(e.currentTarget.value)}>
          <option value="">All engines</option>
          {#each store.engineOptions as e (e)}
            <option value={e}>{e}</option>
          {/each}
        </select>
      {/if}

      <select aria-label="Status" value={store.status} onchange={(e) => store.setStatus(e.currentTarget.value)}>
        <option value="all">All statuses</option>
        <option value="ok">Successful</option>
        <option value="err">HTTP errors</option>
        <option value="issues">All issues</option>
        <option value="truncated">Hit token limit</option>
      </select>

      {#if store.meta.live && activeLiveModel}
        <button
          type="button"
          class="follow-pill"
          aria-pressed={store.followLiveModel}
          title={store.followLiveModel
            ? `Filtering by active live model (${activeLiveModel})`
            : `Auto-filter to active live model (${activeLiveModel})`}
          onclick={() => store.toggleFollowLiveModel()}
        >
          <span class="dot" style:background={store.followLiveModel ? 'var(--accent)' : 'var(--muted)'}></span>
          <span>Follow live model</span>
        </button>
      {/if}

      <span class="spacer"></span>

      <button type="button" class="btn" onclick={() => store.resetFilters()}>Reset filters</button>
      <button type="button" class="btn" disabled={store.currentRows.length === 0} onclick={() => store.exportCsv()}>
        Export CSV
      </button>
    </div>
  {/if}

  {#if !isBench && chips.length > 0}
    <div class="chip-bar" role="region" aria-label="Active filters">
      {#each chips as chip (chip.key)}
        <button type="button" class="filter-chip" onclick={chip.clear}>
          <span>{chip.label}</span>
          <span aria-hidden="true">×</span>
        </button>
      {/each}
      <button type="button" class="btn btn-sm btn-ghost" onclick={() => store.resetFilters()}>Clear filters</button>
    </div>
  {/if}
</header>
