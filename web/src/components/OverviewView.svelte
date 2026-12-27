<script>
  import {
    cloudPriceTooltip,
    collator,
    fmtDateTime,
    fmtExact,
    fmtLat,
    fmtMoney,
    fmtNum,
    fmtPct,
    fmtRatePct,
    harnessMeta,
  } from '../lib/format.js';
  import { buildRanking } from '../lib/metrics.js';
  import { displayEngineName } from '../lib/runtime.js';
  import EntityIcon from './EntityIcon.svelte';
  import KpiGrid from './KpiGrid.svelte';
  import UPlotChart from './UPlotChart.svelte';

  let { store } = $props();

  const PALETTE = ['var(--c0)', 'var(--c1)', 'var(--c2)', 'var(--c3)', 'var(--c4)', 'var(--c5)', 'var(--c6)', 'var(--c7)'];

  let heroAsTable = $state(false);
  let cachingAsTable = $state(false);
  let perfAsTable = $state(false);

  let showAllModels = $state(false);
  let showAllHarnesses = $state(false);
  let matrixShowAll = $state(false);

  let mSort = $state('total');
  let mDir = $state(-1);

  const topModels = $derived(buildRanking(store.currentRows, 'models', store.meta.cost));
  const topClients = $derived(buildRanking(store.currentRows, 'clients', store.meta.cost));

  const xTimeFormat = (v) => (v == null || !Number.isFinite(v) ? '' : fmtDateTime(v, store.meta.tz));

  // Hero Usage Chart (consolidates Model, Harness, Token mix, Traffic type, and Requests in one dominant anchor)
  const heroChart = $derived.by(() => {
    const list = store.buckets.list;
    const xs = list.map((b) => b.ts);
    const mode = store.heroMode;

    if (mode === 'tok-model' || mode === 'tok-client' || mode === 'tok-engine') {
      const prop = mode === 'tok-model' ? 'byModel' : mode === 'tok-client' ? 'byClient' : 'byEngine';
      const totals = new Map();
      for (const b of list) {
        for (const [k, v] of Object.entries(b[prop])) {
          totals.set(k, (totals.get(k) || 0) + v);
        }
      }
      const sorted = Array.from(totals.entries()).sort((a, b) => b[1] - a[1]);
      const topKeys = sorted.slice(0, 6).map(([k]) => k);
      const hasOther = sorted.length > 6;
      const series = topKeys.map((k, i) => ({
        label: mode === 'tok-client' ? harnessMeta(k).name : mode === 'tok-engine' ? displayEngineName(k) : k,
        color: PALETTE[i % PALETTE.length],
      }));
      if (hasOther) series.push({ label: 'Other', color: 'var(--c-other)' });
      const ys = topKeys.map((k) => list.map((b) => b[prop][k] || 0));
      if (hasOther) {
        const topSet = new Set(topKeys);
        ys.push(list.map((b) => Object.entries(b[prop]).reduce((acc, [k, v]) => (topSet.has(k) ? acc : acc + v), 0)));
      }
      return { stacked: true, data: [xs, ...ys], series, yFormat: (v) => fmtNum(v) };
    }

    if (mode === 'tok-mix') {
      return {
        stacked: true,
        data: [
          xs,
          list.map((b) => b.inp),
          list.map((b) => b.answer),
          list.map((b) => b.reasoning),
        ],
        series: [
          { label: 'Prompt', color: 'var(--c0)' },
          { label: 'Answer', color: 'var(--phase-gen)' },
          { label: 'Thinking', color: 'var(--phase-think)' },
        ],
        yFormat: (v) => fmtNum(v),
      };
    }

    if (mode === 'traffic') {
      return {
        stacked: false,
        data: [
          xs,
          list.map((b) => b.interactiveTok),
          list.map((b) => b.nonInteractiveTok),
        ],
        series: [
          { label: 'Interactive', color: 'var(--c5)', fill: true, fillAlpha: 0.16 },
          { label: 'Batch', color: 'var(--c2)', fill: true, fillAlpha: 0.14 },
        ],
        yFormat: (v) => fmtNum(v),
      };
    }

    return {
      stacked: true,
      data: [
        xs,
        list.map((b) => Math.max(0, b.reqs - b.issues)),
        list.map((b) => b.silentIssues),
        list.map((b) => b.errs),
      ],
      series: [
        { label: 'Clean', color: 'var(--phase-gen)' },
        { label: 'Silent issues', color: 'var(--phase-think)' },
        { label: 'HTTP errors', color: 'var(--err)' },
      ],
      yFormat: (v) => fmtExact(v),
    };
  });

  const cachingChart = $derived.by(() => {
    const list = store.buckets.list;
    const xs = list.map((b) => b.ts);
    return {
      data: [
        xs,
        list.map((b) => b.fresh),
        list.map((b) => b.cached),
      ],
      series: [
        { label: 'Uncached', color: 'var(--c-other)' },
        { label: 'Cached', color: 'var(--phase-cache)' },
      ],
    };
  });

  const perfChart = $derived.by(() => {
    const list = store.buckets.list;
    const xs = list.map((b) => b.ts);
    const mode = store.perfMode;
    if (mode === 'decode') {
      return {
        data: [xs, list.map((b) => b.decP50), list.map((b) => b.decP95)],
        series: [
          { label: 'Decode p50', color: 'var(--phase-gen)', fill: true },
          { label: 'Decode p95', color: 'var(--c1)', dash: [4, 4], width: 1.5 },
        ],
        yFormat: (v) => (v == null ? '—' : `${v.toFixed(0)} t/s`),
      };
    }
    if (mode === 'prefill') {
      return {
        data: [xs, list.map((b) => b.preP50), list.map((b) => b.preP95)],
        series: [
          { label: 'Prefill p50', color: 'var(--phase-read)', fill: true },
          { label: 'Prefill p95', color: 'var(--c5)', dash: [4, 4], width: 1.5 },
        ],
        yFormat: (v) => (v == null ? '—' : `${fmtNum(v)} t/s`),
      };
    }
    if (mode === 'ttft') {
      return {
        data: [xs, list.map((b) => b.ttftP50), list.map((b) => b.ttfaP50)],
        series: [
          { label: 'TTFT p50', color: 'var(--phase-read)', fill: true },
          { label: 'First answer p50', color: 'var(--phase-think)' },
        ],
        yFormat: (v) => fmtLat(v),
      };
    }
    return {
      data: [xs, list.map((b) => b.cachePct)],
      series: [{ label: 'Cache hit', color: 'var(--phase-cache)', fill: true }],
      yFormat: (v) => (v == null ? '—' : `${v.toFixed(0)}%`),
    };
  });

  const anatomy = $derived.by(() => {
    const s = store.summary;
    const mk = (read, think, ans) => {
      const r = read ?? 0;
      const t = think ?? 0;
      const a = ans ?? 0;
      const tot = r + t + a;
      return {
        read: r, think: t, ans: a, tot,
        pRead: tot > 0 ? (r / tot) * 100 : 0,
        pThink: tot > 0 ? (t / tot) * 100 : 0,
        pAns: tot > 0 ? (a / tot) * 100 : 0,
      };
    };
    return {
      p50: mk(s.ttftP50, s.thinkP50, s.answerP50),
      p95: mk(s.ttftP95, s.thinkP95, s.answerP95),
    };
  });

  const hmapData = $derived.by(() => {
    const hm = store.heatmap;
    const metric = store.hmapMode;
    let maxVal = 0;
    for (const row of hm.cells) {
      for (const c of row) {
        const v = metric === 'tokens' ? c.tokens : metric === 'reqs' ? c.reqs : c.inp > 0 ? (c.cached / c.inp) * 100 : 0;
        if (v > maxVal) maxVal = v;
      }
    }
    return { ...hm, maxVal };
  });

  function hmLevel(c) {
    const metric = store.hmapMode;
    const v = metric === 'tokens' ? c.tokens : metric === 'reqs' ? c.reqs : c.inp > 0 ? (c.cached / c.inp) * 100 : 0;
    if (v <= 0 || hmapData.maxVal <= 0) return 0;
    const ratio = v / hmapData.maxVal;
    if (ratio >= 0.75) return 4;
    if (ratio >= 0.45) return 3;
    if (ratio >= 0.18) return 2;
    return 1;
  }

  const sortedMatrix = $derived.by(() => {
    const rows = store.matrix.slice();
    rows.sort((a, b) => {
      if (mSort === 'model' || mSort === 'client' || mSort === 'engine') {
        return collator.compare(a[mSort], b[mSort]) * mDir;
      }
      return ((a[mSort] ?? -Infinity) - (b[mSort] ?? -Infinity)) * mDir;
    });
    return rows;
  });
  const visibleMatrix = $derived(matrixShowAll ? sortedMatrix : sortedMatrix.slice(0, 8));

  function sortMatrix(col) {
    if (mSort === col) mDir *= -1;
    else {
      mSort = col;
      mDir = col === 'model' || col === 'client' || col === 'engine' ? 1 : -1;
    }
    store.announce(`Sorted by ${col} ${mDir === 1 ? 'ascending' : 'descending'}`);
  }

  const anatomyTip = $derived(
    store.summary.ttfaProvenance === 'measured'
      ? 'Measured Read, Thinking, and Answer phase durations'
      : store.summary.ttfaProvenance === 'mix'
        ? 'Mix of measured and token-ratio estimated phase durations'
        : 'Phase durations estimated from TTFT and reasoning token share'
  );
</script>

{#if store.currentRows.length === 0}
  <section class="panel">
    <div class="empty">
      <div class="empty-title">No requests match the current filters</div>
      <button type="button" class="btn btn-primary" onclick={() => store.resetFilters()}>Reset filters</button>
    </div>
  </section>
{:else}
  <KpiGrid {store} />

  <!-- Dominant Visual Anchor: Usage Over Time -->
  <section class="panel" aria-labelledby="hero-title">
    <div class="panel-hdr">
      <h2 class="panel-title" id="hero-title">Usage</h2>
      <div class="panel-controls">
        <div class="tabs" role="group" aria-label="Usage series">
          <button type="button" class="tab" aria-pressed={store.heroMode === 'tok-model'} onclick={() => { store.heroMode = 'tok-model'; }}>Models</button>
          <button type="button" class="tab" aria-pressed={store.heroMode === 'tok-client'} onclick={() => { store.heroMode = 'tok-client'; }}>Harnesses</button>
          {#if store.engineOptions.length > 1}
            <button type="button" class="tab" aria-pressed={store.heroMode === 'tok-engine'} onclick={() => { store.heroMode = 'tok-engine'; }}>Engines</button>
          {/if}
          <button type="button" class="tab" aria-pressed={store.heroMode === 'tok-mix'} onclick={() => { store.heroMode = 'tok-mix'; }}>Token mix</button>
          <button type="button" class="tab" aria-pressed={store.heroMode === 'traffic'} onclick={() => { store.heroMode = 'traffic'; }}>Traffic</button>
          <button type="button" class="tab" aria-pressed={store.heroMode === 'reqs'} onclick={() => { store.heroMode = 'reqs'; }}>Requests</button>
        </div>
        <div class="seg seg-sm" role="group" aria-label="Time interval">
          {#each [['auto', 'Auto'], ['5m', '5m'], ['hour', 'Hour'], ['day', 'Day']] as [id, lbl] (id)}
            <button type="button" aria-pressed={store.bucketMode === id} onclick={() => { store.bucketMode = id; }}>{lbl}</button>
          {/each}
        </div>
        <button type="button" class="btn btn-sm" aria-pressed={heroAsTable} onclick={() => { heroAsTable = !heroAsTable; }}>
          {heroAsTable ? 'Chart' : 'Table'}
        </button>
        <button
          type="button"
          class="explore-link"
          onclick={() => store.openExplore({
            metric: store.heroMode === 'reqs' ? 'reqs' : store.heroMode === 'tok-mix' ? 'output' : 'tokens',
            groupBy: store.heroMode === 'tok-client' ? 'client' : store.heroMode === 'tok-engine' ? 'engine' : store.heroMode === 'traffic' ? 'class' : 'model',
            subgroupBy: '',
          })}
        >Explore ›</button>
      </div>
    </div>

    {#if !heroAsTable}
      <UPlotChart
        data={heroChart.data}
        series={heroChart.series}
        stacked={heroChart.stacked}
        tz={store.meta.tz}
        height={240}
        isTime={true}
        xFormat={xTimeFormat}
        yFormat={heroChart.yFormat}
        themeKey={store.theme}
        enableBrush={true}
        onBrush={(lo, hi) => store.setBrushRange(lo, hi)}
        title="Drag across chart to zoom a time range"
        ariaLabel="Usage over time"
      />
    {:else}
      <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
      <div class="tbl-wrap" tabindex="0" role="region" aria-label="Usage by time interval">
        <table>
          <thead>
            <tr>
              <th scope="col">Time</th>
              <th scope="col" class="r">Requests</th>
              <th scope="col" class="r">Tokens</th>
              <th scope="col" class="r">Cache hit</th>
              <th scope="col" class="r">Est. cloud cost</th>
            </tr>
          </thead>
          <tbody>
            {#each store.buckets.list.filter((b) => b.reqs > 0).slice(-24).reverse() as b (b.ts)}
              <tr>
                <td class="num">{b.label}</td>
                <td class="r num">{fmtExact(b.reqs)}</td>
                <td class="r num">{fmtNum(b.total)}</td>
                <td class="r num">{b.cachePct != null ? `${b.cachePct.toFixed(1)}%` : '—'}</td>
                <td class="r num">{b.cloudMappedTok > 0 ? fmtMoney(b.cloudMoney, store.meta.cost) : '—'}</td>
              </tr>
            {/each}
          </tbody>
        </table>
      </div>
    {/if}
  </section>

  <!-- Top Models & Top Harnesses -->
  <div class="two-col-eq">
    <section class="panel" aria-labelledby="top-models-title">
      <div class="panel-hdr">
        <h2 class="panel-title" id="top-models-title">Top models</h2>
        <button type="button" class="explore-link" onclick={() => store.openExplore({ metric: 'tokens', groupBy: 'model', subgroupBy: '' })}>
          Explore ›
        </button>
      </div>
      <div class="top-card-list">
        {#each (showAllModels ? topModels : topModels.slice(0, 5)) as item, i (item.key)}
          <button
            type="button"
            class={['top-card-row', { active: store.model === item.key }]}
            title={cloudPriceTooltip(item.key, store.meta.cost)}
            onclick={() => store.setModel(store.model === item.key ? '' : item.key)}
          >
            <span class="rank-idx">{i + 1}</span>
            <EntityIcon kind="model" name={item.key} customIcons={store.meta.custom_icons} size={22} />
            <span class="top-card-info">
              <span class="top-card-name">{item.key}</span>
              <span class="top-card-desc num">
                <span>{fmtExact(item.reqs)} req</span>
                {#if item.decP50 != null}<span>{item.decP50.toFixed(1)} t/s</span>{/if}
                {#if item.hasCloud}<span>Est. {fmtMoney(item.cloudMoney, store.meta.cost)}</span>{/if}
              </span>
            </span>
            <span class="rank-val num">{fmtNum(item.total)}</span>
            <span class="row-cue" aria-hidden="true">›</span>
          </button>
        {/each}
      </div>
      {#if topModels.length > 5}
        <button type="button" class="btn btn-sm btn-ghost show-more-inline" onclick={() => { showAllModels = !showAllModels; }}>
          {showAllModels ? 'Show less' : `Show more (${topModels.length - 5})`}
        </button>
      {/if}
    </section>

    <section class="panel" aria-labelledby="top-harnesses-title">
      <div class="panel-hdr">
        <h2 class="panel-title" id="top-harnesses-title">Top harnesses</h2>
        <button type="button" class="explore-link" onclick={() => store.openExplore({ metric: 'tokens', groupBy: 'client', subgroupBy: '' })}>
          Explore ›
        </button>
      </div>
      <div class="top-card-list">
        {#each (showAllHarnesses ? topClients : topClients.slice(0, 5)) as item, i (item.key)}
          <button
            type="button"
            class={['top-card-row', { active: store.client === item.key }]}
            title={harnessMeta(item.key).desc}
            onclick={() => store.setClient(store.client === item.key ? '' : item.key)}
          >
            <span class="rank-idx">{i + 1}</span>
            <EntityIcon kind="harness" name={item.key} customIcons={store.meta.custom_icons} size={22} />
            <span class="top-card-info">
              <span class="top-card-name">{harnessMeta(item.key).name}</span>
              <span class="top-card-desc num">
                <span>{fmtExact(item.reqs)} req</span>
                <span>{fmtRatePct(item.cacheRate)} cache</span>
              </span>
            </span>
            <span class="rank-val num">{fmtNum(item.total)}</span>
            <span class="row-cue" aria-hidden="true">›</span>
          </button>
        {/each}
      </div>
      {#if topClients.length > 5}
        <button type="button" class="btn btn-sm btn-ghost show-more-inline" onclick={() => { showAllHarnesses = !showAllHarnesses; }}>
          {showAllHarnesses ? 'Show less' : `Show more (${topClients.length - 5})`}
        </button>
      {/if}
    </section>
  </div>

  <!-- Prompt Caching & Performance -->
  <div class="two-col-eq">
    <section class="panel" aria-labelledby="prompt-cache-title">
      <div class="panel-hdr">
        <h2 class="panel-title" id="prompt-cache-title">Prompt caching</h2>
        <div class="panel-controls">
          <button type="button" class="btn btn-sm" aria-pressed={cachingAsTable} onclick={() => { cachingAsTable = !cachingAsTable; }}>
            {cachingAsTable ? 'Chart' : 'Table'}
          </button>
          <button type="button" class="explore-link" onclick={() => store.openExplore({ metric: 'fresh', groupBy: 'client', subgroupBy: '' })}>Explore ›</button>
        </div>
      </div>
      {#if !cachingAsTable}
        <UPlotChart
          data={cachingChart.data}
          series={cachingChart.series}
          stacked={true}
          tz={store.meta.tz}
          height={210}
          isTime={true}
          xFormat={xTimeFormat}
          yFormat={(v) => fmtNum(v)}
          themeKey={store.theme}
          enableBrush={true}
          onBrush={(lo, hi) => store.setBrushRange(lo, hi)}
          title="Drag across chart to zoom a time range"
          ariaLabel="Cached versus uncached prompt tokens"
        />
      {:else}
        <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
        <div class="tbl-wrap" tabindex="0" role="region" aria-label="Prompt caching by interval">
          <table>
            <thead>
              <tr><th scope="col">Time</th><th scope="col" class="r">Cached</th><th scope="col" class="r">Uncached</th><th scope="col" class="r">Cache hit</th></tr>
            </thead>
            <tbody>
              {#each store.buckets.list.filter((b) => b.inp > 0).slice(-16).reverse() as b (b.ts)}
                <tr><td class="num">{b.label}</td><td class="r num">{fmtNum(b.cached)}</td><td class="r num">{fmtNum(b.fresh)}</td><td class="r num">{b.cachePct != null ? `${b.cachePct.toFixed(1)}%` : '—'}</td></tr>
              {/each}
            </tbody>
          </table>
        </div>
      {/if}
    </section>

    <section class="panel" aria-labelledby="perf-title">
      <div class="panel-hdr">
        <h2 class="panel-title" id="perf-title">Performance</h2>
        <div class="panel-controls">
          <div class="tabs" role="group" aria-label="Performance metric">
            <button type="button" class="tab" aria-pressed={store.perfMode === 'decode'} onclick={() => { store.perfMode = 'decode'; }}>Decode</button>
            <button type="button" class="tab" aria-pressed={store.perfMode === 'prefill'} onclick={() => { store.perfMode = 'prefill'; }}>Prefill</button>
            <button type="button" class="tab" aria-pressed={store.perfMode === 'ttft'} onclick={() => { store.perfMode = 'ttft'; }}>TTFT</button>
            <button type="button" class="tab" aria-pressed={store.perfMode === 'cache'} onclick={() => { store.perfMode = 'cache'; }}>Cache</button>
          </div>
          <button type="button" class="btn btn-sm" aria-pressed={perfAsTable} onclick={() => { perfAsTable = !perfAsTable; }}>
            {perfAsTable ? 'Chart' : 'Table'}
          </button>
          <button
            type="button"
            class="explore-link"
            onclick={() => store.openExplore({
              metric: store.perfMode === 'ttft' ? 'ttft' : store.perfMode === 'cache' ? 'cache_pct' : 'decode',
              groupBy: 'model',
              subgroupBy: '',
            })}
          >Explore ›</button>
        </div>
      </div>

      {#if !perfAsTable}
        <UPlotChart
          data={perfChart.data}
          series={perfChart.series}
          tz={store.meta.tz}
          height={210}
          isTime={true}
          xFormat={xTimeFormat}
          yFormat={perfChart.yFormat}
          themeKey={store.theme}
          enableBrush={true}
          onBrush={(lo, hi) => store.setBrushRange(lo, hi)}
          title="Drag across chart to zoom a time range"
          ariaLabel="Performance over time"
        />
      {:else}
        <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
        <div class="tbl-wrap" tabindex="0" role="region" aria-label="Performance by interval">
          <table>
            <thead><tr><th scope="col">Time</th><th scope="col" class="r">Decode p50</th><th scope="col" class="r">TTFT p50</th><th scope="col" class="r">Cache hit</th></tr></thead>
            <tbody>
              {#each store.buckets.list.filter((b) => b.reqs > 0).slice(-16).reverse() as b (b.ts)}
                <tr>
                  <td class="num">{b.label}</td>
                  <td class="r num">{b.decP50 != null ? `${b.decP50.toFixed(1)} t/s` : '—'}</td>
                  <td class="r num">{fmtLat(b.ttftP50)}</td>
                  <td class="r num">{b.cachePct != null ? `${b.cachePct.toFixed(1)}%` : '—'}</td>
                </tr>
              {/each}
            </tbody>
          </table>
        </div>
      {/if}
    </section>
  </div>

  <!-- Turn Latency & Activity Heatmap -->
  <div class="widgets-row">
    <section class="panel" aria-labelledby="anat-title">
      <div class="panel-hdr">
        <h2 class="panel-title" id="anat-title" title={anatomyTip}>Turn latency</h2>
      </div>

      <div class="anatomy-bars">
        <div class="anat-row">
          <div class="anat-lbl num">
            <span>Median (p50)</span>
            <strong>{fmtLat(anatomy.p50.tot || store.summary.turnP50)}</strong>
          </div>
          <div class="anat-track" role="img" aria-label="Median turn phase breakdown">
            <span class="anat-seg mem-seg-read" style:width="{anatomy.p50.pRead.toFixed(1)}%"></span>
            <span class="anat-seg mem-seg-think" style:width="{anatomy.p50.pThink.toFixed(1)}%"></span>
            <span class="anat-seg mem-seg-gen" style:width="{anatomy.p50.pAns.toFixed(1)}%"></span>
          </div>
        </div>

        <div class="anat-row">
          <div class="anat-lbl num">
            <span>Tail (p95)</span>
            <strong>{fmtLat(anatomy.p95.tot || store.summary.turnP95)}</strong>
          </div>
          <div class="anat-track" role="img" aria-label="95th percentile turn phase breakdown">
            <span class="anat-seg mem-seg-read" style:width="{anatomy.p95.pRead.toFixed(1)}%"></span>
            <span class="anat-seg mem-seg-think" style:width="{anatomy.p95.pThink.toFixed(1)}%"></span>
            <span class="anat-seg mem-seg-gen" style:width="{anatomy.p95.pAns.toFixed(1)}%"></span>
          </div>
        </div>

        <div class="anat-legend num">
          <span class="anat-leg-item"><span class="dot" style:background="var(--phase-read)"></span>Read {fmtLat(anatomy.p50.read)}</span>
          <span class="anat-leg-item"><span class="dot" style:background="var(--phase-think)"></span>Thinking {fmtLat(anatomy.p50.think)}</span>
          <span class="anat-leg-item"><span class="dot" style:background="var(--phase-gen)"></span>Answer {fmtLat(anatomy.p50.ans)}</span>
        </div>
      </div>

      <div class="econ-grid">
        <div class="econ-cell" title="Estimated cloud API savings from prefix cache hits at reference rates">
          <span class="econ-lbl">Est. cache savings</span>
          <span class="econ-val num txt-cache">{store.summary.cacheSaveMoney != null ? fmtMoney(store.summary.cacheSaveMoney, store.meta.cost) : '—'}</span>
          <span class="econ-sub num">{fmtNum(store.summary.cached)} cached</span>
        </div>
        <div class="econ-cell" title="Estimated cloud API cost avoided by running locally at reference rates">
          <span class="econ-lbl">Est. cloud equivalent</span>
          <span class="econ-val num txt-ok">
            {store.summary.cloudMoney != null ? fmtMoney(store.summary.cloudMoney, store.meta.cost) : '—'}
          </span>
          <span class="econ-sub num">avoided locally</span>
        </div>
      </div>
    </section>

    <section class="panel" aria-labelledby="hmap-title">
      <div class="panel-hdr">
        <h2 class="panel-title" id="hmap-title" title="Activity by day of week and hour in {store.meta.tz}">Activity by hour</h2>
        <div class="tabs" role="group" aria-label="Heatmap metric">
          <button type="button" class="tab" aria-pressed={store.hmapMode === 'tokens'} onclick={() => { store.hmapMode = 'tokens'; }}>Tokens</button>
          <button type="button" class="tab" aria-pressed={store.hmapMode === 'reqs'} onclick={() => { store.hmapMode = 'reqs'; }}>Requests</button>
          <button type="button" class="tab" aria-pressed={store.hmapMode === 'cache'} onclick={() => { store.hmapMode = 'cache'; }}>Cache</button>
        </div>
      </div>

      <div class="hm-wrap">
        <div class="hm-scroll">
          <div class="hm-grid" role="grid" aria-label="Activity by day and hour">
            <span></span>
            {#each Array.from({ length: 24 }, (_, h) => h) as h (h)}
              <span class="hm-hour">{h % 3 === 0 ? String(h) : ''}</span>
            {/each}

            {#each hmapData.cells as dayRow, dIdx (dIdx)}
              <span class="hm-day">{hmapData.days[dIdx]}</span>
              {#each dayRow as c (c.h)}
                <span
                  class="hm-cell hm-{hmLevel(c)}"
                  title="{c.day} {c.h}:00 — {fmtNum(c.tokens)} tok, {fmtExact(c.reqs)} req, {fmtPct(c.cached, c.inp)} cache"
                ></span>
              {/each}
            {/each}
          </div>
        </div>
        <div class="hm-foot">
          <span>Peak: <strong class="num">{store.hmapMode === 'tokens' ? `${fmtNum(hmapData.maxVal)} tok` : store.hmapMode === 'reqs' ? `${fmtExact(hmapData.maxVal)} req` : `${hmapData.maxVal.toFixed(1)}%`}</strong></span>
          <span class="hm-scale">
            <span>Less</span>
            <span class="hm-swatch hm-0"></span>
            <span class="hm-swatch hm-1"></span>
            <span class="hm-swatch hm-2"></span>
            <span class="hm-swatch hm-3"></span>
            <span class="hm-swatch hm-4"></span>
            <span>More</span>
          </span>
        </div>
      </div>
    </section>
  </div>

  <!-- Models by Harness Matrix -->
  <section class="panel panel-flush" aria-labelledby="matrix-title">
    <div class="panel-hdr">
      <h2 class="panel-title" id="matrix-title">Models by harness</h2>
      <div class="panel-controls">
        <button type="button" class="explore-link" onclick={() => store.openLogs('generations')}>
          View logs ›
        </button>
      </div>
    </div>

    <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
    <div class="tbl-wrap" tabindex="0" role="region" aria-labelledby="matrix-title">
      <table>
        <thead>
          <tr>
            <th scope="col" aria-sort={mSort === 'model' ? (mDir === 1 ? 'ascending' : 'descending') : undefined}>
              <!-- svelte-ignore a11y_role_supports_aria_props_implicit -->
              <button type="button" class="th-sort" aria-description="Sortable" onclick={() => sortMatrix('model')}>
                Model <span class="sort-ind" aria-hidden="true">{mSort === 'model' ? (mDir === 1 ? '▲' : '▼') : '⇅'}</span>
              </button>
            </th>
            <th scope="col" aria-sort={mSort === 'client' ? (mDir === 1 ? 'ascending' : 'descending') : undefined}>
              <!-- svelte-ignore a11y_role_supports_aria_props_implicit -->
              <button type="button" class="th-sort" aria-description="Sortable" onclick={() => sortMatrix('client')}>
                Harness <span class="sort-ind" aria-hidden="true">{mSort === 'client' ? (mDir === 1 ? '▲' : '▼') : '⇅'}</span>
              </button>
            </th>
            <th scope="col" aria-sort={mSort === 'engine' ? (mDir === 1 ? 'ascending' : 'descending') : undefined}>
              <!-- svelte-ignore a11y_role_supports_aria_props_implicit -->
              <button type="button" class="th-sort" aria-description="Sortable" onclick={() => sortMatrix('engine')}>
                Engine <span class="sort-ind" aria-hidden="true">{mSort === 'engine' ? (mDir === 1 ? '▲' : '▼') : '⇅'}</span>
              </button>
            </th>
            <th scope="col" class="r" aria-sort={mSort === 'reqs' ? (mDir === 1 ? 'ascending' : 'descending') : undefined}>
              <!-- svelte-ignore a11y_role_supports_aria_props_implicit -->
              <button type="button" class="th-sort" aria-description="Sortable" onclick={() => sortMatrix('reqs')}>
                Requests <span class="sort-ind" aria-hidden="true">{mSort === 'reqs' ? (mDir === 1 ? '▲' : '▼') : '⇅'}</span>
              </button>
            </th>
            <th scope="col" class="r" aria-sort={mSort === 'total' ? (mDir === 1 ? 'ascending' : 'descending') : undefined}>
              <!-- svelte-ignore a11y_role_supports_aria_props_implicit -->
              <button type="button" class="th-sort" aria-description="Sortable" onclick={() => sortMatrix('total')}>
                Tokens <span class="sort-ind" aria-hidden="true">{mSort === 'total' ? (mDir === 1 ? '▲' : '▼') : '⇅'}</span>
              </button>
            </th>
            <th scope="col" class="r" aria-sort={mSort === 'cacheRate' ? (mDir === 1 ? 'ascending' : 'descending') : undefined}>
              <!-- svelte-ignore a11y_role_supports_aria_props_implicit -->
              <button type="button" class="th-sort" aria-description="Sortable" onclick={() => sortMatrix('cacheRate')}>
                Cache hit <span class="sort-ind" aria-hidden="true">{mSort === 'cacheRate' ? (mDir === 1 ? '▲' : '▼') : '⇅'}</span>
              </button>
            </th>
            <th scope="col" class="r" aria-sort={mSort === 'decP50' ? (mDir === 1 ? 'ascending' : 'descending') : undefined}>
              <!-- svelte-ignore a11y_role_supports_aria_props_implicit -->
              <button type="button" class="th-sort" aria-description="Sortable" onclick={() => sortMatrix('decP50')}>
                Decode p50 <span class="sort-ind" aria-hidden="true">{mSort === 'decP50' ? (mDir === 1 ? '▲' : '▼') : '⇅'}</span>
              </button>
            </th>
            <th scope="col" class="r" aria-sort={mSort === 'ttftP50' ? (mDir === 1 ? 'ascending' : 'descending') : undefined}>
              <!-- svelte-ignore a11y_role_supports_aria_props_implicit -->
              <button type="button" class="th-sort" aria-description="Sortable" onclick={() => sortMatrix('ttftP50')}>
                TTFT p50 <span class="sort-ind" aria-hidden="true">{mSort === 'ttftP50' ? (mDir === 1 ? '▲' : '▼') : '⇅'}</span>
              </button>
            </th>
            <th scope="col" class="r" aria-sort={mSort === 'cloudMoney' ? (mDir === 1 ? 'ascending' : 'descending') : undefined}>
              <!-- svelte-ignore a11y_role_supports_aria_props_implicit -->
              <button type="button" class="th-sort" aria-description="Sortable" onclick={() => sortMatrix('cloudMoney')}>
                Est. cloud cost <span class="sort-ind" aria-hidden="true">{mSort === 'cloudMoney' ? (mDir === 1 ? '▲' : '▼') : '⇅'}</span>
              </button>
            </th>
            <th scope="col" class="col-cue" aria-label="Filter row"></th>
          </tr>
        </thead>
        <tbody>
          {#each visibleMatrix as row (row.key)}
            <tr class="clickable" title="Filter to {row.model} and {row.client}" onclick={() => store.filterPair(row.model, row.client, row.engine)}>
              <td title={cloudPriceTooltip(row.model, store.meta.cost)}>
                <span class="entity-cell">
                  <EntityIcon kind="model" name={row.model} customIcons={store.meta.custom_icons} size={18} />
                  <span class="entity-cell-txt">{row.model}</span>
                </span>
              </td>
              <td>
                <span class="entity-cell">
                  <EntityIcon kind="harness" name={row.client} customIcons={store.meta.custom_icons} size={18} />
                  <span>{harnessMeta(row.client).name}</span>
                </span>
              </td>
              <td class="muted">
                <span class="entity-cell">
                  <EntityIcon kind="engine" name={row.engine} customIcons={store.meta.custom_icons} size={18} />
                  <span>{row.engine}</span>
                </span>
              </td>
              <td class="r num">{fmtExact(row.reqs)}</td>
              <td class="r num">{fmtNum(row.total)}</td>
              <td class="r num">{fmtRatePct(row.cacheRate)}</td>
              <td class="r num">{row.decP50 != null ? `${row.decP50.toFixed(1)} t/s` : '—'}</td>
              <td class="r num">{fmtLat(row.ttftP50)}</td>
              <td class="r num">{row.hasCloud ? fmtMoney(row.cloudMoney, store.meta.cost) : '—'}</td>
              <td class="col-cue"><span class="row-cue" aria-hidden="true">›</span></td>
            </tr>
          {/each}
        </tbody>
      </table>
    </div>

    {#if sortedMatrix.length > 8}
      <div class="show-more-bar">
        <button type="button" class="btn btn-sm btn-ghost" onclick={() => { matrixShowAll = !matrixShowAll; }}>
          {matrixShowAll ? 'Show less' : `Show more (${sortedMatrix.length - 8})`}
        </button>
      </div>
    {/if}
  </section>
{/if}
