<script>
  import { fmtExact, fmtLat, fmtMoney, fmtNum, fmtRatePct } from '../lib/format.js';
  import { buildModelComparison, CONTEXT_BINS, isSyntheticTraffic } from '../lib/metrics.js';
  import EntityIcon from './EntityIcon.svelte';
  import UPlotChart from './UPlotChart.svelte';

  let { store } = $props();

  const PALETTE = ['var(--c0)', 'var(--c2)', 'var(--c3)'];
  let showOtherCandidates = $state(false);
  let scopePref = $state('interactive');
  let ctxMetric = $state('decode');

  const syntheticCount = $derived(store.reliability.syntheticCount);
  const interactiveCount = $derived(store.reliability.interactiveCount);
  const canToggleScope = $derived(store.cls === 'all' && syntheticCount > 0 && interactiveCount > 0);
  const excludeSynthetic = $derived(canToggleScope && scopePref === 'interactive');
  const scopedRows = $derived(
    excludeSynthetic ? store.currentRows.filter((r) => !isSyntheticTraffic(r)) : store.currentRows
  );

  const cmp = $derived(
    excludeSynthetic || showOtherCandidates
      ? buildModelComparison(scopedRows, store.compareIds, store.meta.cost, { includeNoise: showOtherCandidates })
      : store.comparison
  );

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
    const field = ctxMetric === 'prefill' ? 'preP50' : ctxMetric === 'ttft' ? 'ttftP50' : 'decP50';
    const ys = cmp.items.map((item) => item.ctxCurve.map((b) => b[field]));
    const single = cmp.items.length === 1 ? cmp.items[0] : null;
    const series = cmp.items.map((item, i) => ({
      label: `${item.model} (${item.engine})`,
      color: PALETTE[i % PALETTE.length],
    }));
    return { xs, ys, series, single };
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
      const tot = r + th + a;
      const den = tot > 0 ? tot : 1;
      return {
        it,
        r,
        th,
        a,
        tot,
        pRead: Math.round((r / den) * 100),
        pThink: Math.round((th / den) * 100),
        pAns: Math.round((a / den) * 100),
        modeled: it.summary.ttfaProvenance === 'modeled',
      };
    })
  );

  function fmtBinX(v) {
    if (!Number.isInteger(v)) return '';
    const bin = CONTEXT_BINS[v];
    if (!bin) return '';
    if (curveChart?.single) {
      const b = curveChart.single.ctxCurve[v];
      const n = ctxMetric === 'prefill' ? (b?.preN || 0) : (b?.n || 0);
      return n > 0 ? `${bin.label} (n=${n})` : bin.label;
    }
    return bin.label;
  }

  function fmtCurveY(v) {
    if (v == null || !Number.isFinite(v)) return '—';
    if (ctxMetric === 'ttft') return fmtLat(v);
    if (ctxMetric === 'prefill') return `${fmtNum(v)} t/s`;
    return `${v.toFixed(1)} t/s`;
  }

  function fmtCurvePoint(v) {
    if (v == null || !Number.isFinite(v)) return '';
    if (ctxMetric === 'ttft') return fmtLat(v);
    if (ctxMetric === 'prefill') return fmtNum(v);
    return v.toFixed(1);
  }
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
      <div class="panel-controls">
        {#if canToggleScope}
          <div class="seg seg-sm" role="group" aria-label="Traffic scope">
            <button
              type="button"
              aria-pressed={scopePref === 'interactive'}
              onclick={() => { scopePref = 'interactive'; }}
              title="Exclude synthetic benchmark runs and evals"
            >
              Interactive
            </button>
            <button
              type="button"
              aria-pressed={scopePref === 'all'}
              onclick={() => { scopePref = 'all'; }}
              title="Include benchmarks and evals"
            >
              All traffic
            </button>
          </div>
        {/if}
        {#if cmp.hiddenCandidates.length > 0 || showOtherCandidates}
          <button
            type="button"
            class="btn btn-sm btn-ghost"
            aria-pressed={showOtherCandidates}
            onclick={() => { showOtherCandidates = !showOtherCandidates; }}
            title="Show or hide embeddings, unknown probes, and proxy-duplicate entries"
          >
            {showOtherCandidates ? 'Hide non-chat' : `Show ${cmp.hiddenCandidates.length} non-chat`}
          </button>
        {/if}
      </div>
    </div>

    <div class="tabs tabs-balanced" role="group" aria-label="Models to compare">
      {#each cmp.candidates.slice(0, 12) as c (c.id)}
        <button
          type="button"
          class="tab"
          aria-pressed={cmp.selectedIds.includes(c.id)}
          onclick={() => toggleCandidate(c.id)}
          title="{fmtExact(c.reqs)} requests"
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
              <span class="anat-row-right">
                {#if row.modeled}
                  <span class="muted" title="Thinking vs answer split is estimated from reasoning token ratio because SSE TTFA was not recorded">
                    Estimated split
                  </span>
                {/if}
                <strong>{fmtLat(row.tot || row.it.summary.turnP50)}</strong>
              </span>
            </div>
            <div class="anat-track" title="Read {fmtLat(row.r)} ({row.pRead}%), Thinking {fmtLat(row.th)} ({row.pThink}%), Answer {fmtLat(row.a)} ({row.pAns}%)">
              <span class="anat-seg mem-seg-read" style:width="{((row.r / scaleMax) * 100).toFixed(1)}%"></span>
              <span class="anat-seg mem-seg-think" style:width="{((row.th / scaleMax) * 100).toFixed(1)}%"></span>
              <span class="anat-seg mem-seg-gen" style:width="{((row.a / scaleMax) * 100).toFixed(1)}%"></span>
            </div>
            <div class="anat-legend num">
              <span class="anat-leg-item">
                <span class="dot" style:background="var(--phase-read)"></span>
                Read {fmtLat(row.r)} ({row.pRead}%)
              </span>
              <span class="anat-leg-item">
                <span class="dot" style:background="var(--phase-think)"></span>
                Thinking {fmtLat(row.th)} ({row.pThink}%)
              </span>
              <span class="anat-leg-item">
                <span class="dot" style:background="var(--phase-gen)"></span>
                Answer {fmtLat(row.a)} ({row.pAns}%)
              </span>
            </div>
          </div>
        {/each}
      </div>

      <!-- Flat Scorecards (zero nested borders) -->
      <div class={['compare-grid', { 'is-single': cmp.items.length === 1 }]}>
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
            <div class={['kv-grid', { 'kv-grid-3': cmp.items.length === 1 }]}>
              <div class="kv-item">
                <span class="kv-k">Decode p50 / p95</span>
                <span class="kv-v num txt-gen">{it.summary.decP50 != null ? `${it.summary.decP50.toFixed(1)} / ${it.summary.decP95?.toFixed(1) ?? '—'} t/s` : '—'}</span>
              </div>
              <div class="kv-item" title="Median prefill across {it.summary.preN} turns with ≥128 fresh tokens">
                <span class="kv-k">Prefill p50</span>
                <span class="kv-v num txt-read">{it.summary.preP50 != null ? `${fmtNum(it.summary.preP50)} t/s` : '—'}</span>
              </div>
              <div class="kv-item" title={it.summary.ttfaProvenance === 'modeled' ? 'First answer estimated from reasoning tokens' : 'Measured time to first answer'}>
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
              {#if it.summary.decN > 0}
                <span>{fmtExact(it.summary.decN)} decode samples</span>
              {/if}
            </div>
          </article>
        {/each}
      </div>
    {/if}
  </section>

  {#if curveChart}
    <section class="panel" aria-labelledby="ctx-deg-title">
      <div class="panel-hdr">
        <h2 class="panel-title" id="ctx-deg-title">
          {ctxMetric === 'prefill'
            ? 'Prefill speed by prompt length'
            : ctxMetric === 'ttft'
              ? 'TTFT by prompt length'
              : 'Decode speed by prompt length'}
        </h2>
        <div class="seg seg-sm" role="group" aria-label="Prompt length curve metric">
          <button type="button" aria-pressed={ctxMetric === 'decode'} onclick={() => { ctxMetric = 'decode'; }}>
            Decode
          </button>
          <button type="button" aria-pressed={ctxMetric === 'prefill'} onclick={() => { ctxMetric = 'prefill'; }}>
            Prefill
          </button>
          <button type="button" aria-pressed={ctxMetric === 'ttft'} onclick={() => { ctxMetric = 'ttft'; }}>
            TTFT
          </button>
        </div>
      </div>
      <UPlotChart
        data={[curveChart.xs, ...curveChart.ys]}
        series={curveChart.series}
        isTime={false}
        discreteX={true}
        tightY={ctxMetric === 'decode'}
        showPointLabels={cmp.items.length <= 2}
        xLabel="Prompt length"
        height={240}
        xFormat={fmtBinX}
        yFormat={fmtCurveY}
        pointLabelFormat={fmtCurvePoint}
        themeKey={store.theme}
        ariaLabel="Throughput or TTFT by prompt length"
      />
    </section>
  {/if}
{/if}
