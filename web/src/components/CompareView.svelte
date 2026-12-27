<script>
  import { fmtExact, fmtLat, fmtMoney, fmtNum, fmtRatePct } from '../lib/format.js';
  import { CONTEXT_BINS } from '../lib/metrics.js';
  import EntityIcon from './EntityIcon.svelte';
  import UPlotChart from './UPlotChart.svelte';

  let { store } = $props();

  const PALETTE = ['var(--c0)', 'var(--c2)', 'var(--c3)'];
  const cmp = $derived(store.comparison);

  function toggleCandidate(id) {
    const cur = cmp.selectedIds.slice();
    const idx = cur.indexOf(id);
    if (idx >= 0) {
      if (cur.length > 1) cur.splice(idx, 1);
    } else if (cur.length < 3) {
      cur.push(id);
    } else {
      cur[2] = id;
    }
    store.compareIds = cur;
  }

  const curveChart = $derived.by(() => {
    if (!cmp.items.length) return null;
    const xs = CONTEXT_BINS.map((_, i) => i);
    const ys = cmp.items.map((item) => item.ctxCurve.map((b) => b.decP50));
    const series = cmp.items.map((item, i) => ({
      label: `${item.model} (${item.engine})`,
      color: PALETTE[i % PALETTE.length],
    }));
    return { xs, ys, series };
  });

  const scaleMax = $derived.by(() => {
    let m = 0.1;
    for (const it of cmp.items) {
      const t = (it.summary.ttftP50 ?? 0) + (it.summary.thinkP50 ?? 0) + (it.summary.answerP50 ?? 0);
      if (t > m) m = t;
    }
    return m;
  });

  const phaseRows = $derived(
    cmp.items.map((it) => {
      const r = it.summary.ttftP50 ?? 0;
      const th = it.summary.thinkP50 ?? 0;
      const a = it.summary.answerP50 ?? 0;
      return { it, r, th, a, tot: r + th + a };
    })
  );
</script>

{#if cmp.candidates.length === 0}
  <section class="panel">
    <div class="empty">
      <div class="empty-title">No models match the current filters</div>
      <button type="button" class="btn btn-primary" onclick={() => store.resetFilters()}>Reset filters</button>
    </div>
  </section>
{:else}
  <section class="panel" aria-labelledby="cmp-title">
    <div class="panel-hdr">
      <h2 class="panel-title" id="cmp-title" title="Select up to 3 model and engine pairs to compare">Model comparison</h2>
    </div>

    <div class="tabs" role="group" aria-label="Models to compare">
      {#each cmp.candidates.slice(0, 12) as c (c.id)}
        <button
          type="button"
          class="tab"
          aria-pressed={cmp.selectedIds.includes(c.id)}
          onclick={() => toggleCandidate(c.id)}
        >
          <EntityIcon kind="model" name={c.model} customIcons={store.meta.custom_icons} size={16} />
          <span>{c.model}</span>
          <span class="muted">{c.engine}</span>
        </button>
      {/each}
    </div>

    {#if cmp.items.length > 0}
      <!-- Phase Latency Bars -->
      <div class="anatomy-bars">
        {#each phaseRows as row (row.it.id)}
          <div class="anat-row">
            <div class="anat-lbl num">
              <span class="entity-cell">
                <EntityIcon kind="model" name={row.it.model} customIcons={store.meta.custom_icons} size={18} />
                <strong>{row.it.model}</strong>
                <span class="muted">{row.it.engine}</span>
              </span>
              <strong>{fmtLat(row.tot || row.it.summary.turnP50)}</strong>
            </div>
            <div class="anat-track" title="Read {fmtLat(row.r)}, Thinking {fmtLat(row.th)}, Answer {fmtLat(row.a)}">
              <span class="anat-seg mem-seg-read" style:width="{((row.r / scaleMax) * 100).toFixed(1)}%"></span>
              <span class="anat-seg mem-seg-think" style:width="{((row.th / scaleMax) * 100).toFixed(1)}%"></span>
              <span class="anat-seg mem-seg-gen" style:width="{((row.a / scaleMax) * 100).toFixed(1)}%"></span>
            </div>
          </div>
        {/each}
        <div class="anat-legend">
          <span class="anat-leg-item"><span class="dot" style:background="var(--phase-read)"></span>Read</span>
          <span class="anat-leg-item"><span class="dot" style:background="var(--phase-think)"></span>Thinking</span>
          <span class="anat-leg-item"><span class="dot" style:background="var(--phase-gen)"></span>Answer</span>
        </div>
      </div>

      <!-- Flat Scorecards (zero nested borders) -->
      <div class="compare-grid">
        {#each cmp.items as it (it.id)}
          <article class="score-card">
            <div style="display:flex;align-items:center;justify-content:space-between;gap:8px;">
              <strong class="entity-cell">
                <EntityIcon kind="model" name={it.model} customIcons={store.meta.custom_icons} size={20} />
                <span class="entity-cell-txt">{it.model}</span>
              </strong>
              <span class="entity-cell muted" style="font-size:12px;">
                <EntityIcon kind="engine" name={it.engine} customIcons={store.meta.custom_icons} size={16} />
                <span>{it.engine}</span>
              </span>
            </div>
            <div class="kv-grid">
              <div class="kv-item">
                <span class="kv-k">Decode p50 / p95</span>
                <span class="kv-v num">{it.summary.decP50 != null ? `${it.summary.decP50.toFixed(1)} / ${it.summary.decP95?.toFixed(1) ?? '—'} t/s` : '—'}</span>
              </div>
              <div class="kv-item">
                <span class="kv-k">Prefill p50</span>
                <span class="kv-v num">{it.summary.preP50 != null ? `${fmtNum(it.summary.preP50)} t/s` : '—'}</span>
              </div>
              <div class="kv-item">
                <span class="kv-k">TTFT / First answer</span>
                <span class="kv-v num">{fmtLat(it.summary.ttftP50)} / {fmtLat(it.summary.ttfaP50)}</span>
              </div>
              <div class="kv-item">
                <span class="kv-k">Cache hit</span>
                <span class="kv-v num txt-cache">{fmtRatePct(it.summary.cacheRate)}</span>
              </div>
              <div class="kv-item">
                <span class="kv-k">Truncated / Errors</span>
                <span class="kv-v num {it.truncRate > 0.05 || it.errRate > 0.05 ? 'txt-err' : ''}">
                  {(it.truncRate * 100).toFixed(1)}% / {(it.errRate * 100).toFixed(1)}%
                </span>
              </div>
              <div class="kv-item" title="Estimated cloud API equivalent per 1M tokens at reference rates">
                <span class="kv-k">Est. cloud / 1M</span>
                <span class="kv-v num">{it.cloudPer1M != null ? fmtMoney(it.cloudPer1M, store.meta.cost) : '—'}</span>
              </div>
            </div>
            <div class="meta-row num">
              <span>{fmtExact(it.summary.reqs)} req</span>
              <span>{fmtNum(it.summary.total)} tok</span>
            </div>
          </article>
        {/each}
      </div>
    {/if}
  </section>

  {#if curveChart}
    <section class="panel" aria-labelledby="ctx-deg-title">
      <div class="panel-hdr">
        <h2 class="panel-title" id="ctx-deg-title">Decode speed by prompt length</h2>
      </div>
      <UPlotChart
        data={[curveChart.xs, ...curveChart.ys]}
        series={curveChart.series}
        isTime={false}
        discreteX={true}
        xLabel="Prompt length"
        height={240}
        xFormat={(v) => (Number.isInteger(v) ? (CONTEXT_BINS[v]?.label ?? '') : '')}
        yFormat={(v) => (v == null ? '—' : `${v.toFixed(1)} t/s`)}
        themeKey={store.theme}
        ariaLabel="Decode speed by prompt length"
      />
    </section>
  {/if}
{/if}
