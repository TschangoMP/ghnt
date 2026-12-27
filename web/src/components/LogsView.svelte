<script>
  import {
    collator,
    fmtCompactMoney,
    fmtDateTime,
    fmtExact,
    fmtLat,
    fmtRatePct,
    harnessMeta,
  } from '../lib/format.js';
  import { estCloudMoney } from '../lib/metrics.js';
  import EntityIcon from './EntityIcon.svelte';
  import SessionsView from './SessionsView.svelte';
  import UPlotChart from './UPlotChart.svelte';

  let { store } = $props();

  const COL_STORAGE = 'ghnt-log-columns-v1';
  const DEFAULT_COLS = {
    engine: true,
    cost: true,
    output: true,
    decode: true,
    ttft: true,
    dur: true,
    ttfa: false,
    reasoning: false,
    via: false,
    session: false,
  };

  function readCols() {
    try {
      const raw = localStorage.getItem(COL_STORAGE);
      if (raw) return { ...DEFAULT_COLS, ...JSON.parse(raw) };
    } catch {
      // ignore
    }
    return { ...DEFAULT_COLS };
  }

  let cols = $state(readCols());
  let colMenuOpen = $state(false);
  let histOpen = $state(true);

  let rSort = $state('ts');
  let rDir = $state(-1);
  let tableSearch = $state('');
  let page = $state(1);
  let pageSize = $state(50);
  let searchInputEl = $state(null);

  export function focusSearch() {
    searchInputEl?.focus();
  }

  function toggleCol(key) {
    cols = { ...cols, [key]: !cols[key] };
    try { localStorage.setItem(COL_STORAGE, JSON.stringify(cols)); } catch {}
  }

  const activeTab = $derived(store.view === 'sessions' ? 'sessions' : store.logsSubTab);

  const sourceRows = $derived(
    activeTab === 'failures'
      ? store.currentRows.filter((r) => r.issue !== 'ok')
      : store.currentRows
  );

  const filteredRequests = $derived.by(() => {
    const q = tableSearch.trim().toLowerCase();
    const matched = q
      ? sourceRows.filter(
          (r) =>
            r.model.toLowerCase().includes(q) ||
            r.client.toLowerCase().includes(q) ||
            r.engine.toLowerCase().includes(q) ||
            r.finish.toLowerCase().includes(q) ||
            r.trace.toLowerCase().includes(q) ||
            r.session.toLowerCase().includes(q) ||
            r.issue.toLowerCase().includes(q) ||
            String(r.status).includes(q)
        )
      : sourceRows.slice();

    matched.sort((a, b) => {
      if (rSort === 'model' || rSort === 'client' || rSort === 'engine' || rSort === 'finish') {
        return collator.compare(a[rSort], b[rSort]) * rDir;
      }
      if (rSort === 'cloud') {
        const av = estCloudMoney(a, store.meta.cost) ?? -Infinity;
        const bv = estCloudMoney(b, store.meta.cost) ?? -Infinity;
        return (av - bv) * rDir;
      }
      return ((a[rSort] ?? -Infinity) - (b[rSort] ?? -Infinity)) * rDir;
    });
    return matched;
  });

  const totalPages = $derived(Math.max(1, Math.ceil(filteredRequests.length / pageSize)));
  const safePage = $derived(Math.min(page, totalPages));
  const pagedRequests = $derived(
    filteredRequests.slice((safePage - 1) * pageSize, safePage * pageSize).map((r) => ({
      rec: r,
      issue: issueInfo(r),
    }))
  );

  const histData = $derived.by(() => {
    const list = store.buckets.list;
    return {
      xs: list.map((b) => b.ts),
      ys: list.map((b) => (activeTab === 'failures' ? b.issues : b.reqs)),
    };
  });

  function sortRequests(col) {
    if (rSort === col) rDir *= -1;
    else {
      rSort = col;
      rDir = col === 'model' || col === 'client' || col === 'engine' ? 1 : -1;
    }
    page = 1;
    store.announce(`Sorted by ${col} ${rDir === 1 ? 'ascending' : 'descending'}`);
  }

  // Exception-only status badges (normal 200 renders as plain muted text)
  function issueInfo(r) {
    if (r.issue === 'ok') return null;
    if (r.issue === 'http_error') return { cls: 'err', text: `${r.status} error` };
    if (r.issue === 'truncated') return { cls: 'warn', text: 'Hit limit' };
    if (r.issue === 'disconnect') return { cls: 'warn', text: 'Disconnected' };
    if (r.issue === 'zero_output') return { cls: 'warn', text: 'Zero output' };
    return { cls: 'err', text: r.finish || 'Error' };
  }

  const xTimeFormat = (v) => (v == null || !Number.isFinite(v) ? '' : fmtDateTime(v, store.meta.tz));
</script>

{#if activeTab === 'sessions'}
  <SessionsView {store} />
{:else}
  {#if histData.xs.length > 0 && sourceRows.length > 0}
    <section class="panel" style="padding:12px 16px;gap:8px;" aria-label="Volume over time">
      <div class="panel-hdr">
        <span class="panel-title" style="font-size:13px;">
          {activeTab === 'failures' ? 'Issue volume' : 'Request volume'}
        </span>
        <button
          type="button"
          class="btn btn-sm btn-ghost"
          aria-expanded={histOpen}
          onclick={() => { histOpen = !histOpen; }}
        >
          {histOpen ? 'Hide chart' : 'Show chart'}
        </button>
      </div>

      {#if histOpen}
        <UPlotChart
          data={[histData.xs, histData.ys]}
          series={[{
            label: activeTab === 'failures' ? 'Issues' : 'Requests',
            color: activeTab === 'failures' ? 'var(--err)' : 'var(--phase-gen)',
            type: 'bar',
          }]}
          stacked={true}
          showLegend={false}
          tz={store.meta.tz}
          height={108}
          isTime={true}
          xFormat={xTimeFormat}
          yFormat={(v) => fmtExact(v)}
          themeKey={store.theme}
          enableBrush={true}
          onBrush={(lo, hi) => store.setBrushRange(lo, hi)}
          title="Drag across bars to zoom a time range"
          ariaLabel="Request volume histogram"
        />
      {/if}
    </section>
  {/if}

  <section class="panel panel-flush" aria-labelledby="logs-tbl-title">
    <div class="panel-hdr">
      <h2 class="panel-title" id="logs-tbl-title">
        {activeTab === 'failures' ? 'Issues' : 'Generations'}
      </h2>

      <div class="panel-controls">
        <div class="search-wrap">
          <input
            bind:this={searchInputEl}
            type="search"
            class="search-input"
            aria-label="Search logs"
            placeholder="Search logs"
            value={tableSearch}
            oninput={(e) => { tableSearch = e.currentTarget.value; page = 1; }}
            onkeydown={(e) => {
              if (e.key === 'Escape' && tableSearch) {
                e.preventDefault();
                tableSearch = '';
                page = 1;
              }
            }}
          />
          <span class="kbd-hint" aria-hidden="true">/</span>
        </div>

        <div class="col-picker-wrap">
          <button
            type="button"
            class={['icon-btn', { 'is-active': colMenuOpen }]}
            aria-expanded={colMenuOpen}
            aria-label="Choose columns"
            onclick={() => { colMenuOpen = !colMenuOpen; }}
          >Columns</button>
          {#if colMenuOpen}
            <div class="col-picker-menu" role="group" aria-label="Visible columns">
              {#each [
                ['engine', 'Engine'],
                ['cost', 'Est. cloud cost'],
                ['output', 'Output'],
                ['reasoning', 'Thinking'],
                ['decode', 'Decode'],
                ['ttft', 'TTFT'],
                ['ttfa', 'First answer'],
                ['dur', 'Duration'],
                ['via', 'Source'],
                ['session', 'Session ID'],
              ] as [key, label] (key)}
                <label class="col-opt">
                  <input type="checkbox" checked={cols[key]} onchange={() => toggleCol(key)} />
                  <span>{label}</span>
                </label>
              {/each}
            </div>
          {/if}
        </div>
      </div>
    </div>

    <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
    <div class="tbl-wrap" tabindex="0" role="region" aria-labelledby="logs-tbl-title">
      <table>
        <thead>
          <tr>
            <th scope="col" aria-sort={rSort === 'ts' ? (rDir === 1 ? 'ascending' : 'descending') : undefined}>
              <!-- svelte-ignore a11y_role_supports_aria_props_implicit -->
              <button type="button" class="th-sort" aria-description="Sortable" onclick={() => sortRequests('ts')}>
                Time <span class="sort-ind" aria-hidden="true">{rSort === 'ts' ? (rDir === 1 ? '▲' : '▼') : '⇅'}</span>
              </button>
            </th>
            <th scope="col" aria-sort={rSort === 'model' ? (rDir === 1 ? 'ascending' : 'descending') : undefined}>
              <!-- svelte-ignore a11y_role_supports_aria_props_implicit -->
              <button type="button" class="th-sort" aria-description="Sortable" onclick={() => sortRequests('model')}>
                Model <span class="sort-ind" aria-hidden="true">{rSort === 'model' ? (rDir === 1 ? '▲' : '▼') : '⇅'}</span>
              </button>
            </th>
            {#if cols.engine}
              <th scope="col" aria-sort={rSort === 'engine' ? (rDir === 1 ? 'ascending' : 'descending') : undefined}>
                <!-- svelte-ignore a11y_role_supports_aria_props_implicit -->
                <button type="button" class="th-sort" aria-description="Sortable" onclick={() => sortRequests('engine')}>
                  Engine <span class="sort-ind" aria-hidden="true">{rSort === 'engine' ? (rDir === 1 ? '▲' : '▼') : '⇅'}</span>
                </button>
              </th>
            {/if}
            <th scope="col" aria-sort={rSort === 'client' ? (rDir === 1 ? 'ascending' : 'descending') : undefined}>
              <!-- svelte-ignore a11y_role_supports_aria_props_implicit -->
              <button type="button" class="th-sort" aria-description="Sortable" onclick={() => sortRequests('client')}>
                Harness <span class="sort-ind" aria-hidden="true">{rSort === 'client' ? (rDir === 1 ? '▲' : '▼') : '⇅'}</span>
              </button>
            </th>
            <th scope="col">Status</th>
            {#if cols.cost}
              <th scope="col" class="r" aria-sort={rSort === 'cloud' ? (rDir === 1 ? 'ascending' : 'descending') : undefined}>
                <!-- svelte-ignore a11y_role_supports_aria_props_implicit -->
                <button type="button" class="th-sort" aria-description="Sortable" onclick={() => sortRequests('cloud')}>
                  Est. cloud cost <span class="sort-ind" aria-hidden="true">{rSort === 'cloud' ? (rDir === 1 ? '▲' : '▼') : '⇅'}</span>
                </button>
              </th>
            {/if}
            <th scope="col" class="r" aria-sort={rSort === 'inp' ? (rDir === 1 ? 'ascending' : 'descending') : undefined}>
              <!-- svelte-ignore a11y_role_supports_aria_props_implicit -->
              <button type="button" class="th-sort" aria-description="Sortable" onclick={() => sortRequests('inp')}>
                Input <span class="sort-ind" aria-hidden="true">{rSort === 'inp' ? (rDir === 1 ? '▲' : '▼') : '⇅'}</span>
              </button>
            </th>
            {#if cols.output}
              <th scope="col" class="r" aria-sort={rSort === 'out' ? (rDir === 1 ? 'ascending' : 'descending') : undefined}>
                <!-- svelte-ignore a11y_role_supports_aria_props_implicit -->
                <button type="button" class="th-sort" aria-description="Sortable" onclick={() => sortRequests('out')}>
                  Output <span class="sort-ind" aria-hidden="true">{rSort === 'out' ? (rDir === 1 ? '▲' : '▼') : '⇅'}</span>
                </button>
              </th>
            {/if}
            {#if cols.reasoning}<th scope="col" class="r">Thinking</th>{/if}
            {#if cols.decode}
              <th scope="col" class="r" aria-sort={rSort === 'decode' ? (rDir === 1 ? 'ascending' : 'descending') : undefined}>
                <!-- svelte-ignore a11y_role_supports_aria_props_implicit -->
                <button type="button" class="th-sort" aria-description="Sortable" onclick={() => sortRequests('decode')}>
                  Decode <span class="sort-ind" aria-hidden="true">{rSort === 'decode' ? (rDir === 1 ? '▲' : '▼') : '⇅'}</span>
                </button>
              </th>
            {/if}
            {#if cols.ttft}
              <th scope="col" class="r" aria-sort={rSort === 'ttftS' ? (rDir === 1 ? 'ascending' : 'descending') : undefined}>
                <!-- svelte-ignore a11y_role_supports_aria_props_implicit -->
                <button type="button" class="th-sort" aria-description="Sortable" onclick={() => sortRequests('ttftS')}>
                  TTFT <span class="sort-ind" aria-hidden="true">{rSort === 'ttftS' ? (rDir === 1 ? '▲' : '▼') : '⇅'}</span>
                </button>
              </th>
            {/if}
            {#if cols.ttfa}<th scope="col" class="r">First answer</th>{/if}
            {#if cols.dur}
              <th scope="col" class="r" aria-sort={rSort === 'durS' ? (rDir === 1 ? 'ascending' : 'descending') : undefined}>
                <!-- svelte-ignore a11y_role_supports_aria_props_implicit -->
                <button type="button" class="th-sort" aria-description="Sortable" onclick={() => sortRequests('durS')}>
                  Duration <span class="sort-ind" aria-hidden="true">{rSort === 'durS' ? (rDir === 1 ? '▲' : '▼') : '⇅'}</span>
                </button>
              </th>
            {/if}
            {#if cols.via}<th scope="col">Source</th>{/if}
            {#if cols.session}<th scope="col">Session</th>{/if}
            <th scope="col" class="col-cue" aria-label="Inspect"></th>
          </tr>
        </thead>
        <tbody>
          {#each pagedRequests as row (row.rec.key)}
            <tr
              class={['clickable', { 'row-new': store.flashKeys.has(row.rec.key), 'is-selected': store.selectedRecord?.key === row.rec.key }]}
              onclick={() => { store.selectedRecord = row.rec; }}
            >
              <td class="num muted">{fmtDateTime(row.rec.ts, store.meta.tz)}</td>
              <td>
                <span class="entity-cell">
                  <EntityIcon kind="model" name={row.rec.model} customIcons={store.meta.custom_icons} size={18} />
                  <span class="entity-cell-txt">{row.rec.model}</span>
                </span>
              </td>
              {#if cols.engine}
                <td class="muted">
                  <span class="entity-cell">
                    <EntityIcon kind="engine" name={row.rec.engine} customIcons={store.meta.custom_icons} size={18} />
                    <span>{row.rec.engine}</span>
                  </span>
                </td>
              {/if}
              <td>
                <span class="entity-cell">
                  <EntityIcon kind="harness" name={row.rec.client} customIcons={store.meta.custom_icons} size={18} />
                  <span>{harnessMeta(row.rec.client).name}</span>
                </span>
              </td>
              <td>
                {#if row.issue}
                  <span class="pill {row.issue.cls}">{row.issue.text}</span>
                {:else}
                  <span class="num muted">{row.rec.status}</span>
                {/if}
              </td>
              {#if cols.cost}
                <td class="r num">{estCloudMoney(row.rec, store.meta.cost) != null ? fmtCompactMoney(estCloudMoney(row.rec, store.meta.cost), store.meta.cost) : '—'}</td>
              {/if}
              <td class="r num">
                <span class="cache-inline" title={row.rec.cached > 0 ? `Prefix cache hit: ${fmtExact(row.rec.cached)} cached, ${fmtExact(row.rec.fresh)} uncached (${fmtRatePct(row.rec.cacheRate)})` : 'Uncached prompt'}>
                  {#if row.rec.cached > 0}
                    <span class="cache-bolt" aria-label="Cached prompt">
                      <svg viewBox="0 0 16 16" width="12" height="12" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                        <path d="M9 1.5L3.5 9H8l-1 5.5L12.5 7H8l1-5.5z" />
                      </svg>
                    </span>
                  {/if}
                  <span>{fmtExact(row.rec.inp)}</span>
                </span>
              </td>
              {#if cols.output}<td class="r num">{fmtExact(row.rec.out)}</td>{/if}
              {#if cols.reasoning}<td class="r num muted">{fmtExact(row.rec.reasoning)}</td>{/if}
              {#if cols.decode}<td class="r num">{row.rec.decode != null ? `${row.rec.decode.toFixed(1)} t/s` : '—'}</td>{/if}
              {#if cols.ttft}<td class="r num">{fmtLat(row.rec.ttftS)}</td>{/if}
              {#if cols.ttfa}<td class="r num">{fmtLat(row.rec.estTtfaS)}</td>{/if}
              {#if cols.dur}<td class="r num">{fmtLat(row.rec.durS)}</td>{/if}
              {#if cols.via}<td class="muted">{row.rec.via}</td>{/if}
              {#if cols.session}<td class="mono muted" title={row.rec.session || ''}>{row.rec.session ? (row.rec.session.length > 20 ? `${row.rec.session.slice(0, 19)}…` : row.rec.session) : '—'}</td>{/if}
              <td class="col-cue"><span class="row-cue" aria-hidden="true">›</span></td>
            </tr>
          {:else}
            <tr><td colspan="16" class="empty">No matching requests</td></tr>
          {/each}
        </tbody>
      </table>
    </div>

    {#if filteredRequests.length > 0}
      <div class="pager">
        <span class="num">
          {((safePage - 1) * pageSize) + 1}–{Math.min(safePage * pageSize, filteredRequests.length)} of {fmtExact(filteredRequests.length)}
        </span>
        <div class="pager-right">
          <select aria-label="Rows per page" value={String(pageSize)} onchange={(e) => { pageSize = Number(e.currentTarget.value) || 50; page = 1; }}>
            <option value="25">25 per page</option>
            <option value="50">50 per page</option>
            <option value="100">100 per page</option>
            <option value="200">200 per page</option>
          </select>
          <button type="button" class="btn btn-sm" disabled={safePage <= 1} onclick={() => { page = Math.max(1, safePage - 1); }}>Previous</button>
          <span class="num">{safePage} / {totalPages}</span>
          <button type="button" class="btn btn-sm" disabled={safePage >= totalPages} onclick={() => { page = Math.min(totalPages, safePage + 1); }}>Next</button>
        </div>
      </div>
    {/if}
  </section>
{/if}
