<script>
  import { fmtDateTime, fmtExact, fmtMoney, fmtNum, harnessMeta } from '../lib/format.js';
  import { buildExploreSeries, buildTrends } from '../lib/metrics.js';
  import EntityIcon from './EntityIcon.svelte';
  import UPlotChart from './UPlotChart.svelte';

  let { store } = $props();

  const METRICS = [
    { id: 'tokens', label: 'Tokens' },
    { id: 'cloud', label: 'Est. cloud cost' },
    { id: 'reqs', label: 'Requests' },
    { id: 'fresh', label: 'Uncached prompt' },
  ];

  let showAllModels = $state(false);
  let showAllHarnesses = $state(false);

  const metric = $derived(store.trendsMetric);
  const metricLabel = $derived(METRICS.find((m) => m.id === metric)?.label || 'Tokens');

  function fmtVal(v) {
    if (v == null || !Number.isFinite(v)) return '—';
    if (metric === 'cloud') return fmtMoney(v, store.meta.cost);
    if (metric === 'reqs') return fmtExact(v);
    return fmtNum(v);
  }

  const xTimeFormat = (v) => (v == null || !Number.isFinite(v) ? '' : fmtDateTime(v, store.meta.tz));

  const modelSeries = $derived(
    buildExploreSeries(
      store.currentRows,
      store.bounds,
      { metric, groupBy: 'model', rollup: store.bucketMode, topN: 6, rankBy: 'sum', range: store.range },
      store.meta.cost,
      store.meta.tz
    )
  );

  const clientSeries = $derived.by(() => {
    const res = buildExploreSeries(
      store.currentRows,
      store.bounds,
      { metric, groupBy: 'client', rollup: store.bucketMode, topN: 6, rankBy: 'sum', range: store.range },
      store.meta.cost,
      store.meta.tz
    );
    return {
      ...res,
      series: res.series.map((s) => ({
        ...s,
        label: s.label === 'Other' ? 'Other' : harnessMeta(s.label).name,
      })),
    };
  });

  const modelMovers = $derived(
    buildTrends(store.currentRows, store.previousRows, 'models', metric, store.buckets, store.meta.cost).map((m) => ({
      ...m,
      sp: buildSpark(m.spark),
      dl: deltaLabel(m),
    }))
  );
  const clientMovers = $derived(
    buildTrends(store.currentRows, store.previousRows, 'clients', metric, store.buckets, store.meta.cost).map((m) => ({
      ...m,
      sp: buildSpark(m.spark),
      dl: deltaLabel(m),
    }))
  );

  // Straight-line sparkline + square marks on isolated non-zero points
  function buildSpark(vals) {
    const W = 64;
    const H = 22;
    if (!vals || !vals.length) return { d: '', isolated: [] };
    const max = Math.max(...vals);
    const min = Math.min(...vals, 0);
    const span = max - min > 1e-9 ? max - min : 1;
    const padX = 3;
    const padY = 3;
    const innerH = H - padY * 2;
    const step = vals.length > 1 ? (W - padX * 2) / (vals.length - 1) : 0;
    const pts = vals.map((v, i) => ({
      v,
      x: vals.length > 1 ? padX + i * step : W / 2,
      y: max === 0 ? H - padY : padY + innerH - ((v - min) / span) * innerH,
    }));
    const d = pts.length > 1
      ? pts.map((p, i) => `${i === 0 ? 'M' : 'L'}${p.x.toFixed(1)},${p.y.toFixed(1)}`).join(' ')
      : '';
    const isolated = [];
    for (let i = 0; i < pts.length; i++) {
      if (!pts[i].v) continue;
      const leftZero = i === 0 || !pts[i - 1].v;
      const rightZero = i === pts.length - 1 || !pts[i + 1].v;
      if (pts.length === 1 || (leftZero && rightZero)) {
        isolated.push({ x: pts[i].x, y: pts[i].y });
      }
    }
    return { d, isolated };
  }

  function deltaLabel(m) {
    if (m.isNew) return { cls: 'txt-ok', txt: 'New' };
    if (m.pctChange == null) return { cls: 'muted', txt: fmtVal(m.cur) };
    const sign = m.pctChange >= 0 ? '+' : '';
    return { cls: m.pctChange >= 0 ? 'txt-ok' : 'txt-err', txt: `${sign}${m.pctChange.toFixed(0)}%` };
  }
</script>

{#if store.currentRows.length === 0}
  <section class="panel">
    <div class="empty">
      <div class="empty-title">No requests match the current filters</div>
      <button type="button" class="btn btn-primary" onclick={() => store.resetFilters()}>Reset filters</button>
    </div>
  </section>
{:else}
  <div class="panel-hdr">
    <h2 class="panel-title" style="font-size:15px;">Models</h2>
    <select
      aria-label="Metric"
      value={store.trendsMetric}
      onchange={(e) => { store.trendsMetric = e.currentTarget.value; }}
    >
      {#each METRICS as m (m.id)}
        <option value={m.id}>{m.label}</option>
      {/each}
    </select>
  </div>

  <div class="two-col">
    <section class="panel" aria-labelledby="trend-models-chart">
      <div class="panel-hdr">
        <h3 class="panel-title" id="trend-models-chart">{metricLabel} by model</h3>
        <button type="button" class="explore-link" onclick={() => store.openExplore({ metric, groupBy: 'model', subgroupBy: '' })}>
          Explore ›
        </button>
      </div>
      {#if modelSeries.series.length > 0}
        <UPlotChart
          data={modelSeries.data}
          series={modelSeries.series}
          stacked={true}
          tz={store.meta.tz}
          height={240}
          isTime={true}
          xFormat={xTimeFormat}
          yFormat={fmtVal}
          themeKey={store.theme}
          enableBrush={true}
          onBrush={(lo, hi) => store.setBrushRange(lo, hi)}
          title="Drag across chart to zoom a time range"
          ariaLabel="Model trends over time"
        />
      {/if}
    </section>

    <section class="panel" aria-labelledby="trend-models-movers">
      <div class="panel-hdr">
        <h3 class="panel-title" id="trend-models-movers" title="Change versus the previous equal period">Trending models</h3>
        <button type="button" class="explore-link" onclick={() => store.openExplore({ metric, groupBy: 'model', rankBy: 'current' })}>
          Explore ›
        </button>
      </div>
      <div class="trends-list">
        {#each (showAllModels ? modelMovers : modelMovers.slice(0, 5)) as m (m.key)}
          <button type="button" class="trend-row" onclick={() => store.setModel(store.model === m.key ? '' : m.key)}>
            <EntityIcon kind="model" name={m.key} customIcons={store.meta.custom_icons} size={22} />
            <span class="top-card-info">
              <span class="top-card-name">{m.key}</span>
              <span class="top-card-desc num">{fmtVal(m.cur)}</span>
            </span>
            <svg class="trend-spark" viewBox="0 0 64 22" aria-hidden="true">
              {#if m.sp.d}
                <path d={m.sp.d} fill="none" stroke="var(--phase-gen)" stroke-width="1.5" stroke-linejoin="miter" stroke-linecap="butt" />
              {/if}
              {#each m.sp.isolated as pt, i (i)}
                <rect x={(pt.x - 2).toFixed(1)} y={(pt.y - 2).toFixed(1)} width="4" height="4" fill="var(--phase-gen)" />
              {/each}
            </svg>
            <span class="trend-delta num {m.dl.cls}">{m.dl.txt}</span>
            <span class="row-cue" aria-hidden="true">›</span>
          </button>
        {/each}
      </div>
      {#if modelMovers.length > 5}
        <button type="button" class="btn btn-sm btn-ghost show-more-inline" onclick={() => { showAllModels = !showAllModels; }}>
          {showAllModels ? 'Show less' : `Show more (${modelMovers.length - 5})`}
        </button>
      {/if}
    </section>
  </div>

  <div class="panel-hdr">
    <h2 class="panel-title" style="font-size:15px;">Harnesses</h2>
  </div>

  <div class="two-col">
    <section class="panel" aria-labelledby="trend-apps-chart">
      <div class="panel-hdr">
        <h3 class="panel-title" id="trend-apps-chart">{metricLabel} by harness</h3>
        <button type="button" class="explore-link" onclick={() => store.openExplore({ metric, groupBy: 'client', subgroupBy: '' })}>
          Explore ›
        </button>
      </div>
      {#if clientSeries.series.length > 0}
        <UPlotChart
          data={clientSeries.data}
          series={clientSeries.series}
          stacked={true}
          tz={store.meta.tz}
          height={240}
          isTime={true}
          xFormat={xTimeFormat}
          yFormat={fmtVal}
          themeKey={store.theme}
          enableBrush={true}
          onBrush={(lo, hi) => store.setBrushRange(lo, hi)}
          title="Drag across chart to zoom a time range"
          ariaLabel="Harness trends over time"
        />
      {/if}
    </section>

    <section class="panel" aria-labelledby="trend-apps-movers">
      <div class="panel-hdr">
        <h3 class="panel-title" id="trend-apps-movers" title="Change versus the previous equal period">Trending harnesses</h3>
        <button type="button" class="explore-link" onclick={() => store.openExplore({ metric, groupBy: 'client', rankBy: 'current' })}>
          Explore ›
        </button>
      </div>
      <div class="trends-list">
        {#each (showAllHarnesses ? clientMovers : clientMovers.slice(0, 5)) as m (m.key)}
          <button
            type="button"
            class="trend-row"
            title={harnessMeta(m.key).desc}
            onclick={() => store.setClient(store.client === m.key ? '' : m.key)}
          >
            <EntityIcon kind="harness" name={m.key} customIcons={store.meta.custom_icons} size={22} />
            <span class="top-card-info">
              <span class="top-card-name">{harnessMeta(m.key).name}</span>
              <span class="top-card-desc num">{fmtVal(m.cur)}</span>
            </span>
            <svg class="trend-spark" viewBox="0 0 64 22" aria-hidden="true">
              {#if m.sp.d}
                <path d={m.sp.d} fill="none" stroke="var(--phase-gen)" stroke-width="1.5" stroke-linejoin="miter" stroke-linecap="butt" />
              {/if}
              {#each m.sp.isolated as pt, i (i)}
                <rect x={(pt.x - 2).toFixed(1)} y={(pt.y - 2).toFixed(1)} width="4" height="4" fill="var(--phase-gen)" />
              {/each}
            </svg>
            <span class="trend-delta num {m.dl.cls}">{m.dl.txt}</span>
            <span class="row-cue" aria-hidden="true">›</span>
          </button>
        {/each}
      </div>
      {#if clientMovers.length > 5}
        <button type="button" class="btn btn-sm btn-ghost show-more-inline" onclick={() => { showAllHarnesses = !showAllHarnesses; }}>
          {showAllHarnesses ? 'Show less' : `Show more (${clientMovers.length - 5})`}
        </button>
      {/if}
    </section>
  </div>
{/if}
