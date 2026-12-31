<script>
  import { downloadBenchCardPng, fmtDepthShort, renderBenchCard } from '../../lib/benchCard.js';
  import {
    engineDisplayName,
    fmtCtx,
    fmtGb,
    fmtMs,
    fmtPct,
    fmtTps,
    fmtTtfa,
    toPortableJson,
    toRedditMarkdown,
  } from '../../lib/benchExport.js';
  import { fmtDateTime, fmtDurMs } from '../../lib/format.js';
  import EntityIcon from '../EntityIcon.svelte';
  import UPlotChart from '../UPlotChart.svelte';

  let { store } = $props();

  const bench = $derived(store.bench);
  const detail = $derived(bench.selectedDetail);
  const isOpen = $derived(Boolean(bench.selectedRunId));

  let dialogEl = $state(null);
  let cardCanvas = $state(null);
  let cardPreviewOpen = $state(false);
  let cardTheme = $state('dark');
  let chartMetric = $state('tg_tps');
  let copiedMd = $state(false);
  let copiedId = $state(false);
  let confirmDelete = $state(false);
  let confirmTimer = null;

  $effect(() => {
    const dlg = dialogEl;
    if (!dlg) return;
    if (isOpen && !dlg.open) {
      confirmDelete = false;
      copiedMd = false;
      copiedId = false;
      cardTheme = store.theme === 'light' ? 'light' : 'dark';
      dlg.showModal();
    } else if (!isOpen && dlg.open) {
      dlg.close();
    }
  });

  $effect(() => {
    if (cardPreviewOpen && cardCanvas && detail) {
      const canvasEl = cardCanvas;
      const runDetail = detail;
      const themeMode = cardTheme;
      renderBenchCard(canvasEl, runDetail, { theme: themeMode });
      let cancelled = false;
      if (typeof document !== 'undefined' && document.fonts?.ready) {
        document.fonts.ready.then(() => {
          if (!cancelled && canvasEl.isConnected) {
            renderBenchCard(canvasEl, runDetail, { theme: themeMode });
          }
        });
      }
      return () => { cancelled = true; };
    }
  });

  // Safari fallback for closedby="any"
  $effect(() => {
    const dlg = dialogEl;
    if (!dlg || 'closedBy' in HTMLDialogElement.prototype) return;
    let pressedOutside = false;
    const isOutside = (e) => {
      const r = dlg.getBoundingClientRect();
      return e.clientX < r.left || e.clientX > r.right || e.clientY < r.top || e.clientY > r.bottom;
    };
    const onDown = (e) => { pressedOutside = isOutside(e); };
    const onUp = (e) => {
      if (pressedOutside && isOutside(e) && dlg.open) dlg.close();
    };
    dlg.addEventListener('pointerdown', onDown);
    dlg.addEventListener('pointerup', onUp);
    return () => {
      dlg.removeEventListener('pointerdown', onDown);
      dlg.removeEventListener('pointerup', onUp);
    };
  });

  function handleClose() {
    if (dialogEl) dialogEl.returnValue = '';
    confirmDelete = false;
    clearTimeout(confirmTimer);
    if (bench.selectedRunId) bench.closeRunDrawer();
  }

  const points = $derived(
    (detail?.points || []).map((p) => ({ p, trunc: Boolean(p.extras?.ttfa_truncated) }))
  );
  const warnings = $derived(Array.isArray(detail?.extras?.validity_warnings) ? detail.extras.validity_warnings : []);
  const showTtfaCol = $derived(
    points.some(({ p, trunc }) => trunc || (p.ttfa_ms != null && (p.ttft_ms == null || Math.abs(p.ttfa_ms - p.ttft_ms) >= 50)))
  );
  const showCacheCol = $derived(
    points.some(({ p }) => p.cold_vs_warm !== 'cold' || (p.cache_hit_pct != null && p.cache_hit_pct > 0.05))
  );
  const agentCacheMeta = $derived(detail?.extras?.agent_cache || null);

  const depthChart = $derived.by(() => {
    const cold = (detail?.points || [])
      .filter((p) => p.cold_vs_warm === 'cold' && p.target_depth > 0)
      .sort((a, b) => a.target_depth - b.target_depth);
    const uniq = new Set(cold.map((p) => p.target_depth));
    if (uniq.size < 2) return null;
    const xs = cold.map((p) => Math.log2(p.target_depth));
    const ys = cold.map((p) => p[chartMetric] ?? null);
    const color =
      chartMetric === 'pp_tps'
        ? 'var(--phase-read)'
        : chartMetric === 'ttft_ms'
          ? 'var(--phase-think)'
          : 'var(--phase-gen)';
    const label =
      chartMetric === 'pp_tps' ? 'Prefill' : chartMetric === 'ttft_ms' ? 'TTFT' : 'Decode';
    return {
      data: [xs, ys],
      series: [{ label, color, width: 2 }],
    };
  });

  function fmtLog2Depth(v) {
    if (v == null || !Number.isFinite(v)) return '';
    const rounded = Math.round(v);
    if (Math.abs(v - rounded) > 0.05) return '';
    return fmtDepthShort(2 ** rounded);
  }

  function fmtChartY(v) {
    if (v == null || !Number.isFinite(v)) return '—';
    if (chartMetric === 'ttft_ms') return fmtMs(v);
    return `${fmtTps(v)} t/s`;
  }

  function onDownloadPng() {
    if (!detail) return;
    downloadBenchCardPng(detail, { theme: cardTheme });
    store.announce('Downloaded benchmark stat card PNG');
  }

  function onOpenCardFullSize() {
    if (!cardCanvas) return;
    const openUrl = (url, revoke) => {
      window.open(url, '_blank', 'noopener');
      if (revoke) setTimeout(() => URL.revokeObjectURL(url), 60000);
    };
    if (cardCanvas.toBlob) {
      cardCanvas.toBlob((blob) => {
        if (!blob) return;
        openUrl(URL.createObjectURL(blob), true);
      }, 'image/png');
    } else {
      openUrl(cardCanvas.toDataURL('image/png'), false);
    }
  }

  function copyRunId() {
    if (!detail?.id) return;
    const done = () => {
      copiedId = true;
      store.announce('Copied run ID');
      setTimeout(() => { copiedId = false; }, 1600);
    };
    if (navigator.clipboard?.writeText) {
      navigator.clipboard.writeText(detail.id).then(done).catch(() => fallbackCopy(detail.id, done));
    } else {
      fallbackCopy(detail.id, done);
    }
  }

  function warningLabel(code) {
    if (code === 'concurrent_traffic') return 'Concurrent traffic';
    if (code === 'thermal_throttle') return 'Thermal throttle (>=83°C)';
    if (code === 'low_ram_headroom') return 'Low RAM headroom';
    if (code === 'reasoning_budget') return 'Reasoning budget reached; try --no-think';
    return code;
  }

  function reasoningLabel(mode) {
    if (mode === 'no_think') return 'Disabled';
    if (mode === 'thinking') return 'Thinking';
    return 'Default';
  }

  function copyMarkdownSync() {
    if (!detail) return;
    const md = toRedditMarkdown(detail);
    const finish = () => {
      copiedMd = true;
      store.announce('Copied Reddit Markdown to clipboard');
      setTimeout(() => { copiedMd = false; }, 1800);
    };
    if (navigator.clipboard?.writeText) {
      navigator.clipboard.writeText(md).then(finish).catch(() => fallbackCopy(md, finish));
    } else {
      fallbackCopy(md, finish);
    }
  }

  function fallbackCopy(text, onDone) {
    try {
      const ta = document.createElement('textarea');
      ta.value = text;
      ta.style.position = 'fixed';
      ta.style.opacity = '0';
      document.body.appendChild(ta);
      ta.select();
      document.execCommand('copy');
      ta.remove();
      onDone();
    } catch {
      // clipboard blocked
    }
  }

  function exportJson() {
    if (!detail) return;
    const obj = toPortableJson(detail);
    const blob = new Blob([JSON.stringify(obj, null, 2)], { type: 'application/json;charset=utf-8' });
    const url = URL.createObjectURL(blob);
    const slug = String(detail.model || 'bench').replace(/[^a-zA-Z0-9._-]+/g, '-');
    const day = new Date((detail.ts || 0) * 1000).toISOString().slice(0, 10);
    const a = document.createElement('a');
    a.href = url;
    a.download = `ghnt-bench-${slug}-${day}.json`;
    document.body.appendChild(a);
    a.click();
    a.remove();
    setTimeout(() => URL.revokeObjectURL(url), 1000);
    store.announce('Exported portable benchmark JSON');
  }

  async function onDeleteClick() {
    if (!detail) return;
    if (!confirmDelete) {
      confirmDelete = true;
      clearTimeout(confirmTimer);
      confirmTimer = setTimeout(() => { confirmDelete = false; }, 4000);
      return;
    }
    clearTimeout(confirmTimer);
    confirmDelete = false;
    await bench.deleteRun(detail.id);
  }

  function onRerunClick() {
    if (!detail) return;
    const copy = { ...detail };
    bench.closeRunDrawer();
    bench.openRunModal(copy);
  }
</script>

<dialog
  bind:this={dialogEl}
  class="drawer bench-drawer"
  closedby="any"
  aria-labelledby="bench-drawer-title"
  onclose={handleClose}
>
  {#if bench.detailLoading && !detail}
    <div class="dlg-hdr">
      <h1 class="dlg-title" id="bench-drawer-title">Benchmark run</h1>
      <form method="dialog">
        <!-- svelte-ignore a11y_autofocus -->
        <button type="submit" class="btn btn-sm" autofocus>Close</button>
      </form>
    </div>
    <div class="dlg-body">
      <div class="empty">Loading run details…</div>
    </div>
  {:else if detail}
    <div class="dlg-hdr">
      <div class="entity-cell" style="gap:10px;min-width:0;">
        <EntityIcon kind="model" name={detail.model} customIcons={store.meta.custom_icons} size={26} />
        <div style="min-width:0;">
          <h1 class="dlg-title" id="bench-drawer-title" style="overflow:hidden;text-overflow:ellipsis;white-space:nowrap;">
            {detail.model}
          </h1>
          <div class="meta-row num">
            <span>{fmtDateTime(detail.ts, store.meta.tz)}</span>
            <span>{engineDisplayName(detail.engine)}{detail.engine_version ? ` ${detail.engine_version}` : ''}</span>
            <span>{detail.suite_id} v{detail.suite_version}</span>
            <span>{detail.harness && detail.harness !== 'none' ? detail.harness : 'Direct'}</span>
          </div>
        </div>
      </div>
      <form method="dialog">
        <!-- svelte-ignore a11y_autofocus -->
        <button type="submit" class="btn btn-sm" autofocus>Close</button>
      </form>
    </div>

    <div class="dlg-body">
      {#if detail.status !== 'completed' || warnings.length > 0 || detail.source === 'imported_json'}
        <div class="meta-row">
          {#if detail.source === 'imported_json'}
            <span class="pill">Imported community run</span>
          {/if}
          {#if detail.status === 'cancelled'}
            <span class="pill warn">Cancelled (partial)</span>
          {:else if detail.status === 'failed'}
            <span class="pill err">Failed</span>
          {/if}
          {#each warnings as w (w)}
            <span class="pill warn">{warningLabel(w)}</span>
          {/each}
        </div>
      {/if}

      <div class="kv-grid">
        <div class="kv-item">
          <span class="kv-k">Decode</span>
          <span class="kv-v num txt-gen">
            {detail.tg_tps != null ? `${fmtTps(detail.tg_tps, detail.tg_stddev)} t/s` : '—'}
          </span>
        </div>
        <div class="kv-item">
          <span class="kv-k">{detail.extras?.pp_tps_method === 'token_weighted_cold' ? 'Prefill (weighted)' : 'Prefill'}</span>
          <span class="kv-v num txt-read">
            {detail.pp_tps != null ? `${fmtTps(detail.pp_tps, detail.pp_stddev)} t/s` : '—'}
          </span>
        </div>
        <div class="kv-item">
          <span class="kv-k">TTFT</span>
          <span class="kv-v num">{detail.ttft_ms != null ? fmtMs(detail.ttft_ms) : '—'}</span>
        </div>
        <div class="kv-item">
          <span class="kv-k">First answer</span>
          <span class={['kv-v', 'num', { 'txt-warn': Boolean(detail.extras?.ttfa_truncated) }]}>
            {detail.extras?.ttfa_truncated || detail.ttfa_ms != null
              ? fmtTtfa(detail.ttfa_ms, Boolean(detail.extras?.ttfa_truncated))
              : '—'}
          </span>
        </div>
        <div class="kv-item">
          <span class="kv-k">Peak VRAM</span>
          <span class="kv-v num">{detail.peak_vram_bytes != null ? fmtGb(detail.peak_vram_bytes) : '—'}</span>
        </div>
        <div class="kv-item" title={detail.avg_power_w != null ? `Decode average power: ${detail.avg_power_w.toFixed(1)} W` : ''}>
          <span class="kv-k">Efficiency</span>
          <span class="kv-v num">
            {detail.tok_per_watt != null
              ? `${detail.tok_per_watt.toFixed(2)} tok/W`
              : detail.avg_power_w != null
                ? `${detail.avg_power_w.toFixed(0)} W`
                : '—'}
          </span>
        </div>
        {#if detail.cache_hit_pct != null || detail.warm_ttft_ms != null}
          <div class="kv-item">
            <span class="kv-k">Warm cache hit</span>
            <span class="kv-v num txt-cache">
              {detail.cache_hit_pct != null ? fmtPct(detail.cache_hit_pct) : '—'}
              {#if detail.warm_ttft_ms != null}
                <span class="muted" style="font-weight:450;"> ({fmtMs(detail.warm_ttft_ms)})</span>
              {/if}
            </span>
          </div>
        {/if}
        <div class="kv-item">
          <span class="kv-k">Hardware</span>
          <span class="kv-v" title={detail.hardware_label}>{detail.hardware_label || '—'}</span>
        </div>
      </div>

      {#if agentCacheMeta}
        <div class="kv-grid">
          <div class="kv-item">
            <span class="kv-k">Warm TTFT speedup</span>
            <span class="kv-v num txt-gen">
              {agentCacheMeta.warm_speedup_x != null ? `${agentCacheMeta.warm_speedup_x}x` : '—'}
            </span>
          </div>
          <div class="kv-item">
            <span class="kv-k">Parked KV retention</span>
            <span class={['kv-v', 'num', { 'txt-warn': Boolean(agentCacheMeta.kv_evicted) }]}>
              {agentCacheMeta.kv_evicted
                ? 'Evicted'
                : agentCacheMeta.parked_cache_hit_pct != null
                  ? `${fmtPct(agentCacheMeta.parked_cache_hit_pct)} retained`
                  : 'Retained'}
            </span>
          </div>
        </div>
      {/if}

      {#if depthChart}
        <section style="display:flex;flex-direction:column;gap:8px;">
          <div style="display:flex;align-items:center;justify-content:space-between;gap:8px;">
            <strong style="font-size:13px;">Scaling by context depth (log₂)</strong>
            <div class="seg seg-sm" role="group" aria-label="Depth curve metric">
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
          </div>
          <UPlotChart
            data={depthChart.data}
            series={depthChart.series}
            height={170}
            isTime={false}
            log2X={true}
            tightY={chartMetric === 'tg_tps'}
            showPointLabels={true}
            showLegend={false}
            xLabel="Context depth"
            xFormat={fmtLog2Depth}
            yFormat={fmtChartY}
            pointLabelFormat={(v) => (chartMetric === 'ttft_ms' ? fmtMs(v) : fmtTps(v))}
            themeKey={store.theme}
            ariaLabel="Throughput or TTFT across context depth (log2)"
          />
        </section>
      {/if}

      {#if points.length > 0}
        <section style="display:flex;flex-direction:column;gap:8px;">
          <strong style="font-size:13px;">Measured points</strong>
          <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
          <div class="tbl-wrap tbl-compact bench-sub-tbl" tabindex="0" role="region" aria-label="Per-depth breakdown">
            <table>
              <thead>
                <tr>
                  <th scope="col">Depth</th>
                  <th scope="col" class="r">Prefill</th>
                  <th scope="col" class="r">Decode</th>
                  <th scope="col" class="r">TTFT</th>
                  {#if showTtfaCol}
                    <th scope="col" class="r">First ans</th>
                  {/if}
                  {#if showCacheCol}
                    <th scope="col" class="r">Cache</th>
                  {/if}
                  <th scope="col" class="r">VRAM</th>
                </tr>
              </thead>
              <tbody>
                {#each points as { p, trunc } (p.seq)}
                  <tr>
                    <td title="Actual prompt: {p.prompt_depth} tokens, generated: {p.gen_tokens} tokens, reps: {p.reps}">
                      {p.label}
                    </td>
                    <td class="r num txt-read">{fmtTps(p.pp_tps, p.pp_stddev)}</td>
                    <td class="r num txt-gen" style="font-weight:600;">{fmtTps(p.tg_tps, p.tg_stddev)}</td>
                    <td class="r num">{fmtMs(p.ttft_ms)}</td>
                    {#if showTtfaCol}
                      <td class={['r', 'num', { 'txt-warn': trunc }]}>{fmtTtfa(p.ttfa_ms, trunc)}</td>
                    {/if}
                    {#if showCacheCol}
                      <td class="r num txt-cache">{fmtPct(p.cache_hit_pct)}</td>
                    {/if}
                    <td class="r num">{fmtGb(p.peak_vram_bytes)}</td>
                  </tr>
                {/each}
              </tbody>
            </table>
          </div>
        </section>
      {/if}

      <div class="kv-grid">
        <div class="kv-item">
          <span class="kv-k">Quantization</span>
          <span class="kv-v">{detail.quant || '—'}</span>
        </div>
        <div class="kv-item">
          <span class="kv-k">KV cache</span>
          <span class="kv-v">{detail.kv_quant || '—'}</span>
        </div>
        <div class="kv-item">
          <span class="kv-k">Context</span>
          <span class="kv-v num">{detail.context_len ? fmtCtx(detail.context_len) : '—'}</span>
        </div>
        <div class="kv-item">
          <span class="kv-k">Duration</span>
          <span class="kv-v num">{detail.duration_ms ? fmtDurMs(detail.duration_ms) : '—'}</span>
        </div>
        {#if detail.peak_ram_bytes != null && detail.peak_ram_bytes > 0}
          <div class="kv-item">
            <span class="kv-k">Peak RAM</span>
            <span class="kv-v num">
              {fmtGb(detail.peak_ram_bytes)}
              {#if detail.ram_total_bytes > 0}
                <span class="muted" style="font-weight:450;"> / {fmtGb(detail.ram_total_bytes)}</span>
              {/if}
            </span>
          </div>
        {/if}
        {#if detail.avg_power_w != null}
          <div class="kv-item">
            <span class="kv-k">Avg GPU power</span>
            <span class="kv-v num">{detail.avg_power_w.toFixed(0)} W</span>
          </div>
        {/if}
        {#if detail.peak_temp_c != null}
          <div class="kv-item">
            <span class="kv-k">Peak GPU temp</span>
            <span class="kv-v num">{detail.peak_temp_c}°C</span>
          </div>
        {/if}
        {#if detail.extras?.itl_p50_ms != null}
          <div class="kv-item">
            <span class="kv-k">ITL p50 / p95</span>
            <span class="kv-v num">
              {detail.extras.itl_p50_ms} ms / {detail.extras.itl_p95_ms ?? '—'} ms
            </span>
          </div>
        {/if}
        {#if detail.cpu_model}
          <div class="kv-item">
            <span class="kv-k">CPU</span>
            <span class="kv-v" title={detail.cpu_model}>{detail.cpu_model}</span>
          </div>
        {/if}
        {#if detail.extras?.reasoning_chunks != null || detail.extras?.answer_chunks != null}
          <div class="kv-item" title="Reasoning and answer stream chunks">
            <span class="kv-k">Reason / answer chunks</span>
            <span class="kv-v num">
              {detail.extras?.reasoning_chunks ?? '—'} / {detail.extras?.answer_chunks ?? '—'}
            </span>
          </div>
        {/if}
        {#if detail.extras?.reasoning_mode && detail.extras.reasoning_mode !== 'default'}
          <div class="kv-item">
            <span class="kv-k">Reasoning</span>
            <span class="kv-v">{reasoningLabel(detail.extras?.reasoning_mode)}</span>
          </div>
        {/if}
      </div>

      <div class="bench-id-strip">
        <span class="muted">Run ID</span>
        <code class="mono" title={detail.id}>{detail.id.length > 16 ? `${detail.id.slice(0, 8)}…${detail.id.slice(-6)}` : detail.id}</code>
        <button type="button" class="btn btn-sm btn-ghost" onclick={copyRunId}>
          {copiedId ? 'Copied' : 'Copy ID'}
        </button>
      </div>

      {#if detail.notes}
        <div class="kv-item">
          <span class="kv-k">Notes</span>
          <span style="font-size:12.5px;color:var(--fg);">{detail.notes}</span>
        </div>
      {/if}

      <details
        class="bench-adv bench-card-box"
        ontoggle={(e) => { cardPreviewOpen = e.currentTarget.open; }}
      >
        <summary>Shareable stat card (1200×630 PNG)</summary>
        {#if cardPreviewOpen}
          <div class="bench-card-preview">
            <div style="display:flex;align-items:center;justify-content:space-between;gap:8px;flex-wrap:wrap;">
              <div class="seg seg-sm" role="group" aria-label="Card theme">
                <button type="button" aria-pressed={cardTheme === 'dark'} onclick={() => { cardTheme = 'dark'; }}>
                  Dark
                </button>
                <button type="button" aria-pressed={cardTheme === 'light'} onclick={() => { cardTheme = 'light'; }}>
                  Light
                </button>
              </div>
              <div style="display:flex;align-items:center;gap:6px;">
                <button type="button" class="btn btn-sm" onclick={onOpenCardFullSize}>
                  Full size
                </button>
                <button type="button" class="btn btn-sm" onclick={onDownloadPng}>
                  Download PNG
                </button>
              </div>
            </div>
            <canvas bind:this={cardCanvas} class="bench-card-canvas" aria-label="Benchmark stat card preview"></canvas>
          </div>
        {/if}
      </details>
    </div>

    <div class="dlg-foot bench-drawer-foot">
      {#if bench.capabilities.can_delete}
        <button
          type="button"
          class={['btn', { 'btn-danger-confirm': confirmDelete }]}
          onclick={onDeleteClick}
        >
          {confirmDelete ? 'Confirm delete' : 'Delete'}
        </button>
      {/if}
      <span class="spacer"></span>
      {#if bench.capabilities.can_run && detail.source === 'synthetic_runner'}
        <button type="button" class="btn" disabled={bench.status.running} onclick={onRerunClick}>
          Rerun
        </button>
      {/if}
      <button type="button" class="btn" onclick={onDownloadPng}>PNG</button>
      <button type="button" class="btn" onclick={exportJson}>JSON</button>
      <button type="button" class="btn btn-primary" onclick={copyMarkdownSync}>
        {copiedMd ? 'Copied Markdown' : 'Copy Reddit Markdown'}
      </button>
    </div>
  {/if}
</dialog>
