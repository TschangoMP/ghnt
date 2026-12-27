<script>
  import { fmtCompactMoney, fmtDateTime, fmtExact, fmtLat, fmtNum, harnessMeta } from '../lib/format.js';
  import { buildExploreSeries } from '../lib/metrics.js';
  import EntityIcon from './EntityIcon.svelte';
  import UPlotChart from './UPlotChart.svelte';

  let { store } = $props();

  const METRIC_OPTIONS = [
    { id: 'tokens', label: 'Tokens' },
    { id: 'cloud', label: 'Est. cloud cost' },
    { id: 'reqs', label: 'Requests' },
    { id: 'fresh', label: 'Uncached prompt' },
    { id: 'cached', label: 'Cached prompt' },
    { id: 'output', label: 'Output tokens' },
    { id: 'reasoning', label: 'Thinking tokens' },
    { id: 'decode', label: 'Decode speed (p50)' },
    { id: 'ttft', label: 'TTFT (p50)' },
    { id: 'cache_pct', label: 'Cache hit (%)' },
    { id: 'errors', label: 'Issues' },
  ];

  const DIM_OPTIONS = [
    { id: 'model', label: 'Model' },
    { id: 'client', label: 'Harness' },
    { id: 'engine', label: 'Engine' },
    { id: 'class', label: 'Traffic type' },
    { id: 'finish', label: 'Finish reason' },
    { id: 'session', label: 'Session' },
    { id: 'issue', label: 'Issue type' },
  ];

  const ROLLUP_OPTIONS = [
    { id: 'auto', label: 'Auto interval' },
    { id: '5m', label: '5 minutes' },
    { id: 'hour', label: 'Hourly' },
    { id: 'day', label: 'Daily' },
    { id: 'week', label: 'Weekly' },
    { id: 'month', label: 'Monthly' },
  ];

  let showSubgroup = $state(false);
  let asTable = $state(false);
  let showAllRows = $state(false);

  const opts = $derived(store.exploreOpts);

  $effect(() => {
    if (opts.subgroupBy) showSubgroup = true;
  });

  function patchOpt(patch) {
    store.exploreOpts = { ...store.exploreOpts, ...patch };
  }

  const explored = $derived.by(() => {
    const res = buildExploreSeries(
      store.currentRows,
      store.bounds,
      { ...opts, range: store.range },
      store.meta.cost,
      store.meta.tz
    );
    if (opts.groupBy !== 'client' && opts.subgroupBy !== 'client') return res;
    return {
      ...res,
      series: res.series.map((s) => {
        if (s.label === 'Other') return s;
        const [p, sub] = s.label.split(' · ');
        const fp = opts.groupBy === 'client' ? harnessMeta(p).name : p;
        const fs = sub ? (opts.subgroupBy === 'client' ? harnessMeta(sub).name : sub) : '';
        return { ...s, label: fs ? `${fp} / ${fs}` : fp };
      }),
    };
  });

  function fmtVal(v) {
    if (v == null || !Number.isFinite(v)) return '—';
    const m = opts.metric;
    if (m === 'cloud') return fmtCompactMoney(v, store.meta.cost);
    if (m === 'reqs' || m === 'errors') return fmtExact(v);
    if (m === 'decode') return `${v.toFixed(1)} t/s`;
    if (m === 'ttft') return fmtLat(v);
    if (m === 'cache_pct') return `${v.toFixed(1)}%`;
    return fmtNum(v);
  }

  const xTimeFormat = (v) => (v == null || !Number.isFinite(v) ? '' : fmtDateTime(v, store.meta.tz));

  const isDrillableDim = $derived(
    opts.groupBy === 'model' || opts.groupBy === 'client' || opts.groupBy === 'engine' || opts.groupBy === 'session'
  );

  function canDrillRow(row) {
    if (row.isOther || !isDrillableDim) return false;
    const primaryVal = opts.subgroupBy ? row.key.split(' · ')[0] : row.key;
    if (opts.groupBy === 'session' && primaryVal === '(no session)') return false;
    return true;
  }

  function drillRow(row) {
    if (!canDrillRow(row)) return;
    const primaryVal = opts.subgroupBy ? row.key.split(' · ')[0] : row.key;
    if (opts.groupBy === 'model') store.setModel(store.model === primaryVal ? '' : primaryVal);
    else if (opts.groupBy === 'client') store.setClient(store.client === primaryVal ? '' : primaryVal);
    else if (opts.groupBy === 'engine') store.setEngine(store.engine === primaryVal ? '' : primaryVal);
    else if (opts.groupBy === 'session') store.openSession(primaryVal);
  }

  function formatPart(dim, raw) {
    if (dim === 'client') return harnessMeta(raw).name;
    return raw;
  }

  function rowParts(row) {
    if (row.isOther) return { primary: 'Other', secondary: '' };
    if (!opts.subgroupBy) return { primary: formatPart(opts.groupBy, row.key), secondary: '' };
    const [p, s = ''] = row.key.split(' · ');
    return { primary: formatPart(opts.groupBy, p), secondary: s ? formatPart(opts.subgroupBy, s) : '' };
  }

  const groupLabel = $derived(
    opts.subgroupBy
      ? `${DIM_OPTIONS.find((d) => d.id === opts.groupBy)?.label} / ${DIM_OPTIONS.find((d) => d.id === opts.subgroupBy)?.label}`
      : DIM_OPTIONS.find((d) => d.id === opts.groupBy)?.label || 'Series'
  );

  const visibleRows = $derived(
    (showAllRows ? explored.tableRows : explored.tableRows.slice(0, 15)).map((row) => ({
      ...row,
      parts: rowParts(row),
      drill: canDrillRow(row),
    }))
  );
</script>

<!-- Interactive Pivot Query Bar -->
<div class="explore-bar" role="region" aria-label="Query builder">
  <select aria-label="Metric" value={opts.metric} onchange={(e) => patchOpt({ metric: e.currentTarget.value })}>
    {#each METRIC_OPTIONS as m (m.id)}
      <option value={m.id}>{m.label}</option>
    {/each}
  </select>

  <span class="explore-kw">by</span>

  <select aria-label="Group by" value={opts.groupBy} onchange={(e) => patchOpt({ groupBy: e.currentTarget.value })}>
    {#each DIM_OPTIONS as d (d.id)}
      <option value={d.id}>{d.label}</option>
    {/each}
  </select>

  {#if !showSubgroup}
    <button type="button" class="btn" onclick={() => { showSubgroup = true; patchOpt({ subgroupBy: opts.groupBy === 'client' ? 'model' : 'client' }); }}>
      Add subgroup
    </button>
  {:else}
    <span class="explore-kw">then</span>
    <select aria-label="Subgroup" value={opts.subgroupBy} onchange={(e) => patchOpt({ subgroupBy: e.currentTarget.value })}>
      <option value="">None</option>
      {#each DIM_OPTIONS.filter((d) => d.id !== opts.groupBy) as d (d.id)}
        <option value={d.id}>{d.label}</option>
      {/each}
    </select>
    <button type="button" class="icon-btn" title="Remove subgroup" aria-label="Remove subgroup" onclick={() => { showSubgroup = false; patchOpt({ subgroupBy: '' }); }}>×</button>
  {/if}

  <select aria-label="Interval" value={opts.rollup} onchange={(e) => patchOpt({ rollup: e.currentTarget.value })}>
    {#each ROLLUP_OPTIONS as r (r.id)}
      <option value={r.id}>{r.label}</option>
    {/each}
  </select>

  <select aria-label="Series limit" value={String(opts.topN)} onchange={(e) => patchOpt({ topN: Number(e.currentTarget.value) })}>
    <option value="5">Top 5</option>
    <option value="10">Top 10</option>
    <option value="15">Top 15</option>
    <option value="0">All series</option>
  </select>

  <select aria-label="Rank by" value={opts.rankBy} onchange={(e) => patchOpt({ rankBy: e.currentTarget.value })}>
    <option value="sum">Rank by total</option>
    <option value="avg">Rank by average</option>
    <option value="max">Rank by peak</option>
    <option value="current">Rank by latest</option>
  </select>

  <span class="spacer"></span>

  <button type="button" class="btn" aria-pressed={asTable} onclick={() => { asTable = !asTable; }}>
    {asTable ? 'Chart' : 'Table'}
  </button>
</div>

{#if explored.series.length === 0 || explored.timestamps.length === 0}
  <section class="panel">
    <div class="empty">
      <div class="empty-title">No data matches this query</div>
      <button type="button" class="btn btn-primary" onclick={() => store.resetFilters()}>Reset filters</button>
    </div>
  </section>
{:else}
  <!-- Dominant Visualization -->
  <section class="panel" aria-label="Query chart">
    {#if !asTable}
      <UPlotChart
        data={explored.data}
        series={explored.series}
        stacked={!explored.isRate}
        tz={store.meta.tz}
        height={300}
        isTime={true}
        xFormat={xTimeFormat}
        yFormat={fmtVal}
        themeKey={store.theme}
        enableBrush={true}
        onBrush={(lo, hi) => store.setBrushRange(lo, hi)}
        title="Drag across chart to zoom a time range"
        ariaLabel="Explore time-series chart"
      />
    {:else}
      <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
      <div class="tbl-wrap" tabindex="0" role="region" aria-label="Query values by interval">
        <table>
          <thead>
            <tr>
              <th scope="col">Time</th>
              {#each explored.series as s (s.label)}
                <th scope="col" class="r">{s.label}</th>
              {/each}
            </tr>
          </thead>
          <tbody>
            {#each explored.labels as lbl, i (explored.timestamps[i])}
              <tr>
                <td class="num">{lbl}</td>
                {#each explored.series as _s, sIdx (sIdx)}
                  <td class="r num">{fmtVal(explored.data[sIdx + 1]?.[i])}</td>
                {/each}
              </tr>
            {/each}
          </tbody>
        </table>
      </div>
    {/if}
  </section>

  <!-- Summary Statistics Table -->
  <section class="panel panel-flush" aria-labelledby="explore-stats-title">
    <div class="panel-hdr">
      <h2 class="panel-title" id="explore-stats-title">{groupLabel} summary</h2>
    </div>
    <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
    <div class="tbl-wrap" tabindex="0" role="region" aria-labelledby="explore-stats-title">
      <table>
        <thead>
          <tr>
            <th scope="col">{groupLabel}</th>
            <th scope="col" class="r">Min</th>
            <th scope="col" class="r">Max</th>
            <th scope="col" class="r">Avg</th>
            {#if !explored.isRate}
              <th scope="col" class="r">Total</th>
            {/if}
            <th scope="col" class="r">Latest</th>
            {#if !explored.isRate}
              <th scope="col" class="r">Share</th>
            {/if}
            {#if isDrillableDim}
              <th scope="col" class="col-cue" aria-label="Filter row"></th>
            {/if}
          </tr>
        </thead>
        <tbody>
          {#each visibleRows as row (row.key)}
            <tr class={[{ clickable: row.drill, muted: row.isOther }]} onclick={() => drillRow(row)}>
              <td class={opts.groupBy === 'session' && !row.isOther ? 'mono' : ''}>
                <span class="entity-cell">
                  {#if !row.isOther && (opts.groupBy === 'model' || opts.groupBy === 'client' || opts.groupBy === 'engine')}
                    <EntityIcon
                      kind={opts.groupBy === 'client' ? 'harness' : opts.groupBy}
                      name={opts.subgroupBy ? row.key.split(' · ')[0] : row.key}
                      customIcons={store.meta.custom_icons}
                      size={18}
                    />
                  {:else}
                    <span class="dot" style:background={row.color}></span>
                  {/if}
                  <span>{row.parts.primary}</span>
                  {#if row.parts.secondary}
                    <span class="muted">{row.parts.secondary}</span>
                  {/if}
                </span>
              </td>
              <td class="r num">{fmtVal(row.min)}</td>
              <td class="r num">{fmtVal(row.max)}</td>
              <td class="r num">{fmtVal(row.avg)}</td>
              {#if !explored.isRate}
                <td class="r num"><strong>{fmtVal(row.sum)}</strong></td>
              {/if}
              <td class="r num">{fmtVal(row.current)}</td>
              {#if !explored.isRate}
                <td class="r num">{row.sharePct != null ? `${row.sharePct.toFixed(1)}%` : '—'}</td>
              {/if}
              {#if isDrillableDim}
                <td class="col-cue">{#if row.drill}<span class="row-cue" aria-hidden="true">›</span>{/if}</td>
              {/if}
            </tr>
          {/each}
        </tbody>
      </table>
    </div>
    {#if explored.tableRows.length > 15}
      <div class="show-more-bar">
        <button type="button" class="btn btn-sm btn-ghost" onclick={() => { showAllRows = !showAllRows; }}>
          {showAllRows ? 'Show less' : `Show more (${explored.tableRows.length - 15})`}
        </button>
      </div>
    {/if}
  </section>
{/if}
