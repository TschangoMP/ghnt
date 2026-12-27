<script>
  import { fmtDateTime, fmtExact, fmtLat, fmtMoney, fmtNum, fmtRatePct, harnessMeta } from '../lib/format.js';
  import EntityIcon from './EntityIcon.svelte';
  import UPlotChart from './UPlotChart.svelte';

  let { store } = $props();

  let scatterY = $state('ttft');
  let showAllOffenders = $state(false);

  const diag = $derived(store.cacheDiagnostics);

  const scatterPlot = $derived.by(() => {
    const pts = diag.scatter
      .filter((p) => (scatterY === 'ttft' ? p.ttftS != null : p.decode != null && p.decode > 0))
      .slice()
      .sort((a, b) => a.inp - b.inp);

    const xs = pts.map((p) => p.inp);
    const ys = pts.map((p) => (scatterY === 'ttft' ? p.ttftS : p.decode));
    const colors = pts.map((p) =>
      p.cachePct >= 80 ? 'var(--phase-cache)' : p.cachePct >= 40 ? 'var(--phase-think)' : 'var(--err)'
    );

    return { pts, xs, ys, colors };
  });

  const visibleOffenders = $derived(showAllOffenders ? diag.offenders : diag.offenders.slice(0, 10));
</script>

{#if store.currentRows.length === 0}
  <section class="panel">
    <div class="empty">
      <div class="empty-title">No requests match the current filters</div>
      <button type="button" class="btn btn-primary" onclick={() => store.resetFilters()}>Reset filters</button>
    </div>
  </section>
{:else}
  <!-- Dominant Visual Anchor: Context vs. Latency Scatter -->
  <section class="panel" aria-labelledby="cache-title">
    <div class="panel-hdr">
      <h2 class="panel-title" id="cache-title" title="Click any point to inspect that request">
        Prompt length vs. {scatterY === 'ttft' ? 'TTFT' : 'decode speed'}
      </h2>
      <div class="panel-controls">
        <div class="tabs" role="group" aria-label="Y axis">
          <button type="button" class="tab" aria-pressed={scatterY === 'ttft'} onclick={() => { scatterY = 'ttft'; }}>TTFT</button>
          <button type="button" class="tab" aria-pressed={scatterY === 'decode'} onclick={() => { scatterY = 'decode'; }}>Decode speed</button>
        </div>
      </div>
    </div>

    <div class="anat-legend">
      <span class="anat-leg-item"><span class="dot" style:background="var(--phase-cache)"></span>80%+ cached</span>
      <span class="anat-leg-item"><span class="dot" style:background="var(--phase-think)"></span>40–79% cached</span>
      <span class="anat-leg-item"><span class="dot" style:background="var(--err)"></span>Under 40% cached</span>
      {#if diag.offenderCount > 0}
        <span class="spacer"></span>
        <span class="num muted">{fmtExact(diag.offenderCount)} severe {diag.offenderCount === 1 ? 'miss' : 'misses'} ({(diag.missFreshShare * 100).toFixed(1)}% of uncached tokens)</span>
      {/if}
    </div>

    {#if scatterPlot.xs.length > 0}
      <UPlotChart
        data={[scatterPlot.xs, scatterPlot.ys]}
        series={[{ label: scatterY === 'ttft' ? 'TTFT' : 'Decode', color: 'var(--phase-cache)' }]}
        scatter={true}
        scatterColors={scatterPlot.colors}
        isTime={false}
        xLabel="Prompt tokens"
        height={280}
        xFormat={(v) => fmtNum(v)}
        yFormat={(v) => (scatterY === 'ttft' ? fmtLat(v) : v == null ? '—' : `${v.toFixed(1)} t/s`)}
        themeKey={store.theme}
        onPointClick={(idx) => {
          const pt = scatterPlot.pts[idx];
          if (pt?.rec) store.selectedRecord = pt.rec;
        }}
        title="Click a point to inspect the request"
        ariaLabel="Prompt length versus latency scatter plot"
      />
    {:else}
      <div class="empty">Not enough timing samples in this range</div>
    {/if}
  </section>

  <!-- Context-Length Bands -->
  <section class="panel panel-flush" aria-labelledby="ctx-bins-title">
    <div class="panel-hdr">
      <h2 class="panel-title" id="ctx-bins-title">By prompt length</h2>
    </div>
    <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
    <div class="tbl-wrap" tabindex="0" role="region" aria-labelledby="ctx-bins-title">
      <table>
        <thead>
          <tr>
            <th scope="col">Prompt length</th>
            <th scope="col" class="r">Requests</th>
            <th scope="col" class="r">Cache hit</th>
            <th scope="col" class="r">Avg uncached</th>
            <th scope="col" class="r">TTFT p50</th>
            <th scope="col" class="r">Decode p50</th>
          </tr>
        </thead>
        <tbody>
          {#each diag.bins as b (b.id)}
            <tr>
              <td class="num">{b.label}</td>
              <td class="r num">{fmtExact(b.reqs)}</td>
              <td class="r num">{fmtRatePct(b.cacheRate)}</td>
              <td class="r num">{b.reqs ? fmtNum(b.avgFresh) : '—'}</td>
              <td class="r num">{fmtLat(b.ttftP50)}</td>
              <td class="r num">{b.decP50 != null ? `${b.decP50.toFixed(1)} t/s` : '—'}</td>
            </tr>
          {/each}
        </tbody>
      </table>
    </div>
  </section>

  <!-- Cache-Miss Offenders (hidden when none exist) -->
  {#if diag.offenders.length > 0}
    <section class="panel panel-flush" aria-labelledby="offenders-title">
      <div class="panel-hdr">
        <h2
          class="panel-title"
          id="offenders-title"
          title="Requests with at least 1,024 uncached prompt tokens and under 70% cache hit"
        >Cache-miss offenders</h2>
      </div>
      <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
      <div class="tbl-wrap" tabindex="0" role="region" aria-labelledby="offenders-title">
        <table>
          <thead>
            <tr>
              <th scope="col">Time</th>
              <th scope="col">Model</th>
              <th scope="col">Harness</th>
              <th scope="col">Session</th>
              <th scope="col" class="r">Uncached</th>
              <th scope="col" class="r">Prompt</th>
              <th scope="col" class="r">Cache hit</th>
              <th scope="col" class="r">TTFT</th>
              <th scope="col" class="r" title="Estimated extra cloud API cost from uncached prompt tokens at reference rates">Est. extra cloud</th>
              <th scope="col" class="col-cue" aria-label="Inspect"></th>
            </tr>
          </thead>
          <tbody>
            {#each visibleOffenders as o (o.rec.key)}
              <tr class="clickable" onclick={() => { store.selectedRecord = o.rec; }}>
                <td class="num muted">{fmtDateTime(o.rec.ts, store.meta.tz)}</td>
                <td>
                  <span class="entity-cell">
                    <EntityIcon kind="model" name={o.rec.model} customIcons={store.meta.custom_icons} size={18} />
                    <span class="entity-cell-txt">{o.rec.model}</span>
                  </span>
                </td>
                <td>
                  <span class="entity-cell">
                    <EntityIcon kind="harness" name={o.rec.client} customIcons={store.meta.custom_icons} size={18} />
                    <span>{harnessMeta(o.rec.client).name}</span>
                  </span>
                </td>
                <td class="mono muted" title={o.rec.session || ''}>{o.rec.session ? (o.rec.session.length > 20 ? `${o.rec.session.slice(0, 19)}…` : o.rec.session) : '—'}</td>
                <td class="r num txt-err">{fmtNum(o.fresh)}</td>
                <td class="r num">{fmtNum(o.inp)}</td>
                <td class="r num">{o.cachePct.toFixed(1)}%</td>
                <td class="r num">{fmtLat(o.ttftS)}</td>
                <td class="r num">{o.wastedCloud != null ? fmtMoney(o.wastedCloud, store.meta.cost) : '—'}</td>
                <td class="col-cue"><span class="row-cue" aria-hidden="true">›</span></td>
              </tr>
            {/each}
          </tbody>
        </table>
      </div>
      {#if diag.offenders.length > 10}
        <div class="show-more-bar">
          <button type="button" class="btn btn-sm btn-ghost" onclick={() => { showAllOffenders = !showAllOffenders; }}>
            {showAllOffenders ? 'Show less' : `Show more (${diag.offenders.length - 10})`}
          </button>
        </div>
      {/if}
    </section>
  {/if}
{/if}
