<script>
  import { fmtDepthShort } from '../../lib/benchCard.js';
  import { engineDisplayName, fmtGb, fmtMs, fmtPct, fmtTps, toComparisonMarkdown } from '../../lib/benchExport.js';
  import { fmtDurMs } from '../../lib/format.js';
  import EntityIcon from '../EntityIcon.svelte';
  import UPlotChart from '../UPlotChart.svelte';

  let { store } = $props();

  const SERIES_COLORS = ['var(--c0)', 'var(--c3)', 'var(--c2)', 'var(--c5)'];

  const bench = $derived(store.bench);
  const runs = $derived(bench.compareRuns || []);
  const anyHasCache = $derived(runs.some((r) => r.cache_hit_pct != null));
  const anyHasTemp = $derived(runs.some((r) => r.peak_temp_c != null));
  const multiHw = $derived(
    new Set(runs.map((r) => r.hardware_fingerprint || r.hardware_label).filter(Boolean)).size > 1 ||
      runs.some((r) => r.source === 'imported_json')
  );

  let chartMetric = $state('tg_tps');
  let copied = $state(false);

  const chartModel = $derived.by(() => {
    if (runs.length < 2) return null;
    const depthSet = new Set();
    for (const r of runs) {
      for (const p of r.points || []) {
        if (p.cold_vs_warm === 'cold' && p.target_depth > 0) {
          depthSet.add(p.target_depth);
        }
      }
    }
    const xs = [...depthSet].sort((a, b) => a - b);
    if (xs.length < 2) return null;

    const data = [xs];
    const series = [];
    runs.forEach((r, idx) => {
      const byDepth = new Map();
      for (const p of r.points || []) {
        if (p.cold_vs_warm !== 'cold') continue;
        byDepth.set(p.target_depth, p[chartMetric] ?? null);
      }
      data.push(xs.map((d) => byDepth.get(d) ?? null));
      const tag = r.quant ? `${r.model} (${r.quant})` : r.model;
      const suffix = multiHw && r.hardware_label ? r.hardware_label : engineDisplayName(r.engine);
      series.push({
        label: `${tag} — ${suffix}`,
        color: SERIES_COLORS[idx % SERIES_COLORS.length],
        spanGaps: true,
        width: 2,
      });
    });
    return { data, series };
  });

  function fmtY(v) {
    if (v == null || !Number.isFinite(v)) return '—';
    if (chartMetric === 'ttft_ms') return fmtMs(v);
    return `${fmtTps(v)} t/s`;
  }

  async function copyComparisonMarkdown() {
    const md = toComparisonMarkdown(runs);
    if (!md) return;
    try {
      if (navigator.clipboard && window.isSecureContext) {
        await navigator.clipboard.writeText(md);
      } else {
        // Fallback for non-secure contexts (e.g. http:// LAN hosts) where the
        // async Clipboard API is unavailable.
        const ta = document.createElement('textarea');
        ta.value = md;
        ta.style.position = 'fixed';
        ta.style.opacity = '0';
        document.body.appendChild(ta);
        ta.select();
        document.execCommand('copy');
        ta.remove();
      }
      copied = true;
      setTimeout(() => { copied = false; }, 2000);
    } catch {
      // Clipboard write may still fail; fail silently rather than breaking the panel.
    }
  }
</script>

{#if runs.length >= 2}
  <section class="panel" aria-label="Benchmark run comparison">
    <div class="panel-hdr">
      <div class="panel-title-wrap">
        <h2 class="panel-title">Comparing {runs.length} runs</h2>
      </div>
      <div class="panel-controls">
        {#if chartModel}
          <div class="seg seg-sm" role="group" aria-label="Comparison chart metric">
            <button type="button" aria-pressed={chartMetric === 'tg_tps'} onclick={() => { chartMetric = 'tg_tps'; }}>
              Decode
            </button>
            <button type="button" aria-pressed={chartMetric === 'pp_tps'} onclick={() => { chartMetric = 'pp_tps'; }}>
              Prefill
            </button>
            <button type="button" aria-pressed={chartMetric === 'ttft_ms'} onclick={() => { chartMetric = 'ttft_ms'; }}>
              TTFT
            </button>
          </div>
        {/if}
        <button type="button" class="btn btn-sm" onclick={copyComparisonMarkdown}>
          {copied ? 'Copied!' : 'Copy comparison Markdown'}
        </button>
        <button type="button" class="btn btn-sm" onclick={() => bench.clearCompare()}>
          Clear selection
        </button>
      </div>
    </div>

    {#if chartModel}
      <UPlotChart
        data={chartModel.data}
        series={chartModel.series}
        height={195}
        isTime={false}
        xLabel="Prompt depth"
        xFormat={(v) => fmtDepthShort(v)}
        yFormat={fmtY}
        themeKey={store.theme}
        ariaLabel="Multi-run throughput and latency scaling across prompt depth"
      />
    {/if}

    <div class="compare-grid">
      {#each runs as r, idx (r.id)}
        <div class="score-card">
          <div style="display:flex;align-items:center;justify-content:space-between;gap:8px;min-width:0;">
            <button
              type="button"
              class="bench-cmp-head"
              onclick={() => bench.openRunDrawer(r.id)}
            >
              <span class="dot" style:background={SERIES_COLORS[idx % SERIES_COLORS.length]}></span>
              <EntityIcon kind="model" name={r.model} customIcons={store.meta.custom_icons} size={18} />
              <span class="bench-cmp-name" title={r.model}>{r.model}</span>
            </button>
            <button
              type="button"
              class="btn btn-sm btn-ghost"
              aria-label="Remove {r.model} from comparison"
              onclick={() => bench.toggleCompare(r.id)}
            >
              ×
            </button>
          </div>

          <div class="meta-row">
            {#if r.source === 'imported_json'}<span class="pill">Imported</span>{/if}
            <span>{engineDisplayName(r.engine)}{r.engine_version ? ` ${r.engine_version}` : ''}</span>
            {#if r.quant}<span>{r.quant}</span>{/if}
            {#if r.kv_quant}<span>{r.kv_quant} KV</span>{/if}
            {#if multiHw && r.hardware_label}<span>{r.hardware_label}</span>{/if}
            <span>{r.suite_id}</span>
          </div>

          <div class="kv-grid bench-cmp-kv">
            <div class="kv-item">
              <span class="kv-k">Decode</span>
              <span class="kv-v num txt-gen">{r.tg_tps != null ? `${fmtTps(r.tg_tps)} t/s` : '—'}</span>
            </div>
            <div class="kv-item">
              <span class="kv-k">Prefill</span>
              <span class="kv-v num txt-read">{r.pp_tps != null ? `${fmtTps(r.pp_tps)} t/s` : '—'}</span>
            </div>
            <div class="kv-item">
              <span class="kv-k">TTFT</span>
              <span class="kv-v num">{r.ttft_ms != null ? fmtMs(r.ttft_ms) : '—'}</span>
            </div>
            <div class="kv-item">
              <span class="kv-k">Peak VRAM</span>
              <span class="kv-v num">{r.peak_vram_bytes != null ? fmtGb(r.peak_vram_bytes) : '—'}</span>
            </div>
            <div class="kv-item">
              <span class="kv-k">Efficiency</span>
              <span class="kv-v num">{r.tok_per_watt != null ? `${r.tok_per_watt.toFixed(2)} tok/W` : '—'}</span>
            </div>
            {#if anyHasCache}
              <div class="kv-item">
                <span class="kv-k">Cache hit</span>
                <span class="kv-v num txt-cache">{r.cache_hit_pct != null ? fmtPct(r.cache_hit_pct) : '—'}</span>
              </div>
            {:else if anyHasTemp}
              <div class="kv-item">
                <span class="kv-k">Peak temp</span>
                <span class="kv-v num">{r.peak_temp_c != null ? `${r.peak_temp_c}°C` : '—'}</span>
              </div>
            {:else}
              <div class="kv-item">
                <span class="kv-k">Duration</span>
                <span class="kv-v num">{r.duration_ms ? fmtDurMs(r.duration_ms) : '—'}</span>
              </div>
            {/if}
          </div>
        </div>
      {/each}
    </div>
  </section>
{/if}
