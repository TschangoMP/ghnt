<script>
  import { fmtBytesGiB, fmtDurMs, fmtExact, fmtNum, fmtUptime } from '../lib/format.js';
  import {
    formatModelEngine,
    summarizeActiveModels,
    summarizeEngines,
    summarizeHardware,
  } from '../lib/runtime.js';
  import EntityIcon from './EntityIcon.svelte';

  let { store } = $props();

  let showIdleGpus = $state(false);
  let showOfflineEngines = $state(false);

  const GAUGE_R = 18;
  const GAUGE_CX = 26;
  const GAUGE_CY = 24;
  const SWEEP_DEG = 240;
  const START_RAD = (150 * Math.PI) / 180;
  const END_RAD = ((150 + SWEEP_DEG) * Math.PI) / 180;
  const ARC_PATH = `M${(GAUGE_CX + GAUGE_R * Math.cos(START_RAD)).toFixed(1)},${(GAUGE_CY + GAUGE_R * Math.sin(START_RAD)).toFixed(1)} A${GAUGE_R},${GAUGE_R} 0 1 1 ${(GAUGE_CX + GAUGE_R * Math.cos(END_RAD)).toFixed(1)},${(GAUGE_CY + GAUGE_R * Math.sin(END_RAD)).toFixed(1)}`;
  const ARC_CIRC = 2 * Math.PI * GAUGE_R * (SWEEP_DEG / 360);

  function dashOffset(pct) {
    const c = Math.max(0, Math.min(100, Number.isFinite(pct) ? pct : 0));
    return (ARC_CIRC * (1 - c / 100)).toFixed(1);
  }

  const rt = $derived(
    store.runtime || { ts: Math.floor(Date.now() / 1000), strata_up: false, llama_up: false, adapters: {}, active_models: [] }
  );
  const recent = $derived(
    store.recent || { tokens_5m: 0, reqs_5m: 0, prompt_5m: 0, output_5m: 0, tokens_60s: 0, reqs_60s: 0, tok_per_min_5m: 0 }
  );

  const fleet = $derived(summarizeActiveModels(rt.active_models || []));
  const engines = $derived(summarizeEngines(rt));

  const selectedIdx = $derived(
    fleet.count > 0 ? Math.min(Math.max(0, store.selectedActiveModelIdx), fleet.count - 1) : 0
  );
  const primaryItem = $derived(fleet.items[selectedIdx] || null);
  const primary = $derived(primaryItem?.raw || null);
  const liveObj = $derived(primary?.live || null);
  const primaryLive = $derived(primaryItem?.live || { phaseKey: 'idle', isBusy: false, label: 'Idle', liveTps: 0, kv: null });
  const activePhaseKey = $derived(primaryLive.phaseKey);
  const isGenerating = $derived(primaryLive.isBusy);

  // Prefer host-level merged hardware (contains all GPUs + engine vram_parts), falling back to focused model hardware
  const rawHw = $derived(rt.hardware || primary?.hardware || null);
  const hwSum = $derived(summarizeHardware(rawHw, showIdleGpus));

  const totalRamExpBytes = $derived(
    fleet.items.reduce((sum, item) => sum + ((item.raw?.ram_experts_mib || 0) * 1048576), 0)
  );
  const ramExpPct = $derived(hwSum.ramTotal > 0 ? Math.min(100, (totalRamExpBytes / hwSum.ramTotal) * 100) : 0);

  const displayedEngines = $derived(
    showOfflineEngines ? engines.all : engines.activeEngines
  );

  const gauges = $derived.by(() => {
    if (!hwSum.hasAny) return [];
    const list = [];
    const multi = hwSum.displayedGpus.length > 1;
    if (hwSum.gpuUtil != null) {
      list.push({
        id: 'gpu',
        label: 'GPU',
        pct: hwSum.gpuUtil,
        val: `${hwSum.gpuUtil}%`,
        tip: multi ? `Peak ${hwSum.gpuUtil}% (avg ${hwSum.avgGpuUtil}%) across ${hwSum.displayedGpus.length} GPUs` : `GPU utilization ${hwSum.gpuUtil}%`,
        color: hwSum.gpuUtil >= 90 ? 'var(--err)' : hwSum.gpuUtil >= 75 ? 'var(--phase-think)' : 'var(--phase-gen)',
      });
    }
    if (hwSum.gpuTemp != null) {
      list.push({
        id: 'temp',
        label: 'Temp',
        pct: (hwSum.gpuTemp / 95) * 100,
        val: `${hwSum.gpuTemp}°`,
        tip: multi ? `Max temperature ${hwSum.gpuTemp}°C across ${hwSum.displayedGpus.length} GPUs` : `GPU temperature ${hwSum.gpuTemp}°C`,
        color: hwSum.gpuTemp >= 85 ? 'var(--err)' : hwSum.gpuTemp >= 75 ? 'var(--phase-think)' : hwSum.gpuTemp >= 55 ? 'var(--phase-gen)' : 'var(--phase-read)',
      });
    }
    if (hwSum.gpuPower != null) {
      const lim = hwSum.gpuPowerLimit || 360;
      const pct = (hwSum.gpuPower / lim) * 100;
      list.push({
        id: 'pwr',
        label: 'Power',
        pct,
        val: `${Math.round(hwSum.gpuPower)}W`,
        tip: multi
          ? `Combined ${Math.round(hwSum.gpuPower)}W / ${Math.round(lim)}W across ${hwSum.displayedGpus.length} GPUs`
          : `${Math.round(hwSum.gpuPower)}W / ${Math.round(lim)}W`,
        color: pct >= 90 ? 'var(--err)' : pct >= 75 ? 'var(--phase-think)' : 'var(--c0)',
      });
    }
    if (hwSum.cpu != null) {
      list.push({
        id: 'cpu',
        label: 'CPU',
        pct: hwSum.cpu,
        val: `${Math.round(hwSum.cpu)}%`,
        tip: `Host CPU ${Math.round(hwSum.cpu)}%`,
        color: hwSum.cpu >= 85 ? 'var(--phase-think)' : 'var(--c1)',
      });
    }
    return list;
  });

  const tot = $derived(primary?.totals || { requests: 0, prompt_ms: 0, decode_ms: 0, mean_decode_tps: null, mean_prefill_tps: null, cache_hit_pct: null });
  const best = $derived(primary?.best || {});
  const lastR = $derived(primary?.last_req || null);
  const lastPre = $derived(primary?.last_prefill || null);

  const decStat = $derived.by(() => {
    if (isGenerating && (activePhaseKey === 'think' || activePhaseKey === 'gen')) {
      const liveTps = primaryLive.liveTps;
      return {
        val: liveTps > 0 ? `${liveTps.toFixed(1)} t/s` : '—',
        lbl: activePhaseKey === 'think' ? 'Thinking' : 'Generating',
        cls: activePhaseKey === 'think' ? 'is-think' : 'is-gen',
        sub: liveObj?.generated != null ? `${fmtExact(liveObj.generated)} tok` : 'Live',
        tip: liveObj?.elapsed_s != null ? `Elapsed ${liveObj.elapsed_s.toFixed(1)}s` : '',
      };
    }
    if (lastR?.decode_tok_s != null) {
      return {
        val: `${lastR.decode_tok_s.toFixed(1)} t/s`,
        lbl: 'Decode',
        cls: '',
        sub: tot.mean_decode_tps != null ? `mean ${tot.mean_decode_tps.toFixed(1)}` : '',
        tip: best.decode_tps != null ? `Peak ${best.decode_tps.toFixed(1)} t/s` : '',
      };
    }
    if (tot.mean_decode_tps != null) {
      return {
        val: `${tot.mean_decode_tps.toFixed(1)} t/s`,
        lbl: 'Decode',
        cls: '',
        sub: best.decode_tps != null ? `peak ${best.decode_tps.toFixed(1)}` : '',
        tip: `${fmtExact(tot.requests)} requests`,
      };
    }
    return { val: '—', lbl: 'Decode', cls: '', sub: '', tip: '' };
  });

  const preStat = $derived.by(() => {
    if (isGenerating && activePhaseKey === 'read' && liveObj?.prefill_tok_s_mean > 0) {
      return {
        val: `${fmtNum(liveObj.prefill_tok_s_mean)} t/s`,
        lbl: 'Reading',
        cls: 'is-read',
        sub: liveObj.prompt_tokens ? `${fmtNum(liveObj.prompt_tokens)} tok` : 'Live',
        tip: '',
      };
    }
    if (lastPre?.tok_s > 0) {
      return {
        val: `${fmtNum(lastPre.tok_s)} t/s`,
        lbl: 'Prefill',
        cls: '',
        sub: lastR?.ttft_s != null ? `TTFT ${lastR.ttft_s.toFixed(2)}s` : `${fmtNum(lastPre.read_tokens)} read`,
        tip: best.prefill_tps != null ? `Peak ${fmtNum(best.prefill_tps)} t/s` : '',
      };
    }
    if (tot.mean_prefill_tps != null) {
      return {
        val: `${fmtNum(tot.mean_prefill_tps)} t/s`,
        lbl: 'Prefill',
        cls: '',
        sub: lastR?.ttft_s != null ? `TTFT ${lastR.ttft_s.toFixed(2)}s` : '',
        tip: '',
      };
    }
    return {
      val: '—',
      lbl: 'Prefill',
      cls: '',
      sub: lastR?.ttft_s != null ? `TTFT ${lastR.ttft_s.toFixed(2)}s` : '',
      tip: '',
    };
  });

  const busyTot = $derived((tot.prompt_ms || 0) + (tot.decode_ms || 0));
  const readPct = $derived(busyTot > 0 ? ((tot.prompt_ms || 0) / busyTot) * 100 : 0);
  const genPct = $derived(busyTot > 0 ? ((tot.decode_ms || 0) / busyTot) * 100 : 0);

  function gpuTooltip(g) {
    const parts = [g.fullName];
    if (g.vram_parts) {
      parts.push(`Experts ${fmtBytesGiB(g.vram_parts.experts)}, KV ${fmtBytesGiB(g.vram_parts.kv)}, Other ${fmtBytesGiB(g.vram_parts.other)}`);
    }
    if (g.power != null && g.power_limit != null) {
      parts.push(`Power ${Math.round(g.power)}W / ${Math.round(g.power_limit)}W`);
    }
    if (g.sm_clock != null) parts.push(`SM ${g.sm_clock} MHz`);
    if (g.pcie_rx_mb != null || g.pcie_tx_mb != null) {
      parts.push(`PCIe RX ${(g.pcie_rx_mb ?? 0).toFixed(1)} / TX ${(g.pcie_tx_mb ?? 0).toFixed(1)} MB/s`);
    }
    return parts.join(' — ');
  }

  function gpuUtilTone(util) {
    if (util == null) return 'muted';
    if (util >= 90) return 'txt-err';
    if (util >= 75) return 'txt-think';
    if (util >= 5) return 'txt-gen';
    return 'muted';
  }

  function gpuTempTone(temp) {
    if (temp == null) return 'muted';
    if (temp >= 85) return 'txt-err';
    if (temp >= 75) return 'txt-think';
    return '';
  }

  function selectModel(idx) {
    store.selectedActiveModelIdx = idx;
  }

  function toggleEngineFilter(eng) {
    store.setEngine(store.engine === eng.kind ? '' : eng.kind);
  }
</script>

{#if store.meta.live}
  <section class="live-cluster" aria-label="Live runtime and hardware">
    <div class="live-strip">
      <!-- Zone 1: Focused Active Model & KV Occupancy -->
      <div class="live-zone">
        <div class="live-zone-lbl">
          <span>{fleet.showMultiModel ? 'Focused model' : 'Active engine'}</span>
          {#if !primary && !engines.anyUp && engines.all.length}
            <span class="pill err"><span class="pill-dot" aria-hidden="true"></span>Offline</span>
          {:else if !primary}
            <span class="muted">{store.meta.proxy_url ? 'Proxy ready' : 'Idle'}</span>
          {:else if activePhaseKey === 'read'}
            <span class="pill phase-read"><span class="pill-dot" aria-hidden="true"></span>Reading</span>
          {:else if activePhaseKey === 'think'}
            <span class="pill phase-think"><span class="pill-dot" aria-hidden="true"></span>Thinking</span>
          {:else if activePhaseKey === 'gen'}
            <span class="pill phase-gen"><span class="pill-dot" aria-hidden="true"></span>Generating</span>
          {:else if activePhaseKey === 'loading'}
            <span class="pill warn"><span class="pill-dot" aria-hidden="true"></span>Loading</span>
          {:else}
            <span class="muted">Idle</span>
          {/if}
        </div>

        <div class="live-zone-main">
          {#if primary}
            <EntityIcon kind="model" name={primary.model} customIcons={store.meta.custom_icons} size={20} />
            <span class="live-model-name" title={primary.model}>{primary.model}</span>
          {:else if store.meta.proxy_url}
            <span class="live-model-name mono">{store.meta.proxy_url}</span>
          {:else}
            <span class="muted">No model loaded</span>
          {/if}
        </div>

        {#if primary}
          <div class="meta-row num">
            <span>{formatModelEngine(primary)}</span>
            {#if primary.quant}<span>{primary.quant}</span>{/if}
            {#if primary.context}<span>{fmtNum(primary.context)} ctx</span>{/if}
            {#if primary.total_slots > 0}<span>{primary.active_slots}/{primary.total_slots} slots</span>{/if}
            {#if primary.started}<span>up {fmtUptime(primary.started, rt.ts)}</span>{/if}
          </div>

          {#if primaryLive.kv}
            <div class="mem-row" style="margin-top:2px;">
              <div class="mem-lbl num">
                <span>KV cache {fmtNum(primaryLive.kv.used)} / {fmtNum(primaryLive.kv.cap)}</span>
                <span class="muted">{primaryLive.kv.pct.toFixed(0)}%</span>
              </div>
              <div class="mem-bar mem-bar-thin" role="img" aria-label="KV cache occupancy {primaryLive.kv.pct.toFixed(0)} percent">
                <span class="mem-seg mem-seg-kv" style:width="{primaryLive.kv.pct.toFixed(1)}%"></span>
              </div>
            </div>
          {/if}
        {:else if engines.all.length}
          <div class="meta-row">
            {#each engines.all as eng (eng.id)}
              <span>{eng.name} {eng.up ? 'up' : 'down'}</span>
            {/each}
          </div>
        {/if}
      </div>

      <!-- Zone 2: Hardware Summary (Single GPU or Aggregate Multi-GPU) -->
      <div class="live-zone">
        <div class="live-zone-lbl">
          <span>Hardware</span>
          <span class="live-lbl-end">
            {#if hwSum.showMultiGpu}
              <span class="num">{hwSum.displayedGpus.length} GPUs</span>
            {:else if hwSum.primaryName}
              <span class="muted live-hw-name" title={hwSum.primaryName}>{hwSum.primaryName}</span>
            {/if}
            {#if hwSum.idleGpus.length > 0 && hwSum.allGpus.length > 1}
              <button
                type="button"
                class="inline-toggle"
                aria-pressed={showIdleGpus}
                onclick={() => { showIdleGpus = !showIdleGpus; }}
              >
                {showIdleGpus ? 'Hide idle' : `+${hwSum.hiddenIdleCount} idle`}
              </button>
            {/if}
          </span>
        </div>

        {#if hwSum.hasAny}
          {#if hwSum.vramTotal > 0}
            <div class="mem-row" title={hwSum.vramParts ? `Experts ${fmtBytesGiB(hwSum.vramParts.experts)}, KV ${fmtBytesGiB(hwSum.vramParts.kv)}, Other ${fmtBytesGiB(hwSum.vramParts.other)}` : hwSum.showMultiGpu ? `Combined VRAM across ${hwSum.displayedGpus.length} GPUs` : undefined}>
              <div class="mem-lbl num">
                <span>VRAM {fmtBytesGiB(hwSum.vramUsed)} / {fmtBytesGiB(hwSum.vramTotal)}</span>
                <span class="muted">{hwSum.vramPct.toFixed(0)}%</span>
              </div>
              <div class="mem-bar" role="img" aria-label="VRAM usage {hwSum.vramPct.toFixed(0)} percent">
                {#if hwSum.vramParts}
                  <span class="mem-seg mem-seg-exp" style:width="{((hwSum.vramParts.experts / hwSum.vramTotal) * 100).toFixed(1)}%"></span>
                  <span class="mem-seg mem-seg-kv" style:width="{((hwSum.vramParts.kv / hwSum.vramTotal) * 100).toFixed(1)}%"></span>
                  <span class="mem-seg mem-seg-oth" style:width="{((hwSum.vramParts.other / hwSum.vramTotal) * 100).toFixed(1)}%"></span>
                {:else}
                  <span class="mem-seg mem-seg-exp" style:width="{hwSum.vramPct.toFixed(1)}%"></span>
                {/if}
              </div>
            </div>
          {/if}

          {#if hwSum.ramTotal > 0}
            <div class="mem-row" title={totalRamExpBytes > 0 ? `Model experts in RAM: ${(totalRamExpBytes / 1073741824).toFixed(1)}G` : undefined}>
              <div class="mem-lbl num">
                <span>RAM {fmtBytesGiB(hwSum.ramUsed)} / {fmtBytesGiB(hwSum.ramTotal)}</span>
                <span class="muted">{hwSum.ramPct.toFixed(0)}%</span>
              </div>
              <div class="mem-bar" role="img" aria-label="RAM usage {hwSum.ramPct.toFixed(0)} percent">
                {#if ramExpPct > 0}
                  <span class="mem-seg mem-seg-ram-exp" style:width="{ramExpPct.toFixed(1)}%"></span>
                {/if}
                <span class="mem-seg mem-seg-oth" style:width="{Math.max(0, hwSum.ramPct - ramExpPct).toFixed(1)}%"></span>
              </div>
            </div>
          {/if}

          {#if gauges.length}
            <div class="gauge-row">
              {#each gauges as g (g.id)}
                <div class="gauge-item" title={g.tip}>
                  <svg class="gauge-svg" viewBox="0 0 52 44" role="img" aria-label="{g.label} {g.val}">
                    <path class="gauge-track" d={ARC_PATH} />
                    <path
                      class="gauge-arc"
                      d={ARC_PATH}
                      stroke={g.color}
                      stroke-dasharray={ARC_CIRC.toFixed(1)}
                      stroke-dashoffset={dashOffset(g.pct)}
                    />
                    <text class="gauge-val num" x={GAUGE_CX} y={GAUGE_CY + 2} text-anchor="middle">{g.val}</text>
                    <text class="gauge-lbl" x={GAUGE_CX} y="42" text-anchor="middle">{g.label}</text>
                  </svg>
                </div>
              {/each}
            </div>
          {/if}
        {:else}
          <div class="meta-row">Hardware metrics unavailable</div>
        {/if}
      </div>

      <!-- Zone 3: Live Speed & Phases -->
      <div class="live-zone">
        <div class="live-zone-lbl">
          <span>Throughput</span>
          <span class="phase-track" aria-label="Active phase">
            <span class={['phase-seg', 'read', { 'is-active': activePhaseKey === 'read' }]}>Read</span>
            <span class={['phase-seg', 'think', { 'is-active': activePhaseKey === 'think' }]}>Think</span>
            <span class={['phase-seg', 'gen', { 'is-active': activePhaseKey === 'gen' }]}>Answer</span>
          </span>
        </div>

        <div class="speed-pair">
          <div class="speed-col" title={decStat.tip || undefined}>
            <span class="speed-col-lbl">
              <span class="dot" style:background={activePhaseKey === 'think' ? 'var(--phase-think)' : 'var(--phase-gen)'}></span>
              {decStat.lbl}
            </span>
            <span class="speed-col-val num {decStat.cls}">{decStat.val}</span>
            {#if decStat.sub}<span class="speed-col-sub num">{decStat.sub}</span>{/if}
          </div>
          <div class="speed-col" title={preStat.tip || undefined}>
            <span class="speed-col-lbl">
              <span class="dot" style:background="var(--phase-read)"></span>
              {preStat.lbl}
            </span>
            <span class="speed-col-val num {preStat.cls}">{preStat.val}</span>
            {#if preStat.sub}<span class="speed-col-sub num">{preStat.sub}</span>{/if}
          </div>
        </div>

        {#if fleet.busyCount > 1 && fleet.totalLiveTps > 0}
          <div class="fleet-speed-row num">
            <span class="muted">Combined ({fleet.busyCount} models)</span>
            <strong class="txt-gen">{fleet.totalLiveTps.toFixed(1)} t/s</strong>
          </div>
        {/if}

        {#if busyTot > 0}
          <div class="mem-row" style="margin-top:auto;">
            <div class="mem-bar mem-bar-thin" role="img" aria-label="Busy time: {readPct.toFixed(0)}% reading, {genPct.toFixed(0)}% generating">
              <span class="mem-seg mem-seg-read" style:width="{readPct.toFixed(1)}%"></span>
              <span class="mem-seg mem-seg-gen" style:width="{genPct.toFixed(1)}%"></span>
            </div>
            <div class="meta-row num">
              <span><strong class="txt-read">{fmtDurMs(tot.prompt_ms)}</strong> read</span>
              <span><strong class="txt-gen">{fmtDurMs(tot.decode_ms)}</strong> answer</span>
            </div>
          </div>
        {/if}
      </div>

      <!-- Zone 4: Rolling 5m Consumption -->
      <div class="live-zone">
        <div class="live-zone-lbl">
          <span>Last 5 min</span>
          <span class="num">{fmtNum(recent.tok_per_min_5m)}/min</span>
        </div>
        <div class="live-zone-main num">
          <span class="live-hero-num">{fmtNum(recent.tokens_5m)} tok</span>
          <span class="muted">{fmtExact(recent.reqs_5m)} req</span>
        </div>
        <div class="meta-row num" style="margin-top:auto;">
          <span>{fmtNum(recent.prompt_5m)} in</span>
          <span>{fmtNum(recent.output_5m)} out</span>
          {#if recent.tokens_60s > 0}<span>60s: {fmtNum(recent.tokens_60s)}</span>{/if}
        </div>
      </div>
    </div>

    <!-- Conditional Band 1: Multiple Active Models (hidden when <= 1 model loaded) -->
    {#if fleet.showMultiModel}
      <div class="live-band" role="region" aria-label="Active models">
        <div class="live-band-hdr">
          <span class="live-band-title">Active models</span>
          <span class="muted num">
            {fleet.busyCount > 0 ? `${fleet.busyCount} of ${fleet.count} active` : `${fleet.count} loaded`}
          </span>
        </div>
        <div class="live-band-grid live-models-grid">
          {#each fleet.items as item (item.key)}
            <button
              type="button"
              class="live-tile live-model-tile"
              aria-pressed={item.index === selectedIdx}
              onclick={() => selectModel(item.index)}
            >
              <div class="live-tile-top">
                <span class="live-tile-id">
                  <EntityIcon kind="model" name={item.model} customIcons={store.meta.custom_icons} size={16} />
                  <span class="live-tile-name" title={item.model}>{item.model}</span>
                </span>
                {#if item.live.phaseKey === 'read'}
                  <span class="pill phase-read"><span class="pill-dot" aria-hidden="true"></span>Reading</span>
                {:else if item.live.phaseKey === 'think'}
                  <span class="pill phase-think"><span class="pill-dot" aria-hidden="true"></span>Thinking</span>
                {:else if item.live.phaseKey === 'gen'}
                  <span class="pill phase-gen"><span class="pill-dot" aria-hidden="true"></span>Generating</span>
                {:else if item.live.phaseKey === 'loading'}
                  <span class="pill warn"><span class="pill-dot" aria-hidden="true"></span>Loading</span>
                {:else}
                  <span class="live-idle-txt">Idle</span>
                {/if}
              </div>

              <div class="live-tile-meta num">
                <span class="live-tile-eng">
                  <EntityIcon kind="engine" name={item.engineKind} customIcons={store.meta.custom_icons} size={13} />
                  <span>{item.engineLabel}</span>
                  {#if item.quant}<span class="muted">{item.quant}</span>{/if}
                  {#if item.totalSlots > 0}<span class="muted">{item.activeSlots}/{item.totalSlots} slots</span>{/if}
                </span>
                <span class={item.live.isBusy ? (item.live.phaseKey === 'think' ? 'txt-think' : item.live.phaseKey === 'read' ? 'txt-read' : 'txt-gen') : 'muted'}>
                  {#if item.live.isBusy && item.live.liveTps > 0}
                    {item.live.liveTps.toFixed(1)} t/s
                  {:else if item.live.phaseKey === 'read' && item.raw?.live?.prefill_tok_s_mean > 0}
                    {fmtNum(item.raw.live.prefill_tok_s_mean)} t/s
                  {:else if item.lastDecodeTps != null}
                    {item.lastDecodeTps.toFixed(1)} t/s
                  {:else if item.context}
                    {fmtNum(item.context)} ctx
                  {/if}
                </span>
              </div>

              {#if item.live.kv}
                <div class="live-tile-kv">
                  <div class="mem-bar mem-bar-thin" role="img" aria-label="KV cache {item.live.kv.pct.toFixed(0)} percent">
                    <span class="mem-seg mem-seg-kv" style:width="{item.live.kv.pct.toFixed(1)}%"></span>
                  </div>
                  <span class="muted num live-kv-pct">KV {item.live.kv.pct.toFixed(0)}%</span>
                </div>
              {/if}
            </button>
          {/each}
        </div>
      </div>
    {/if}

    <!-- Conditional Band 2: Multiple Active Inference Engines (hidden when <= 1 online/used engine) -->
    {#if engines.showMultiEngine}
      <div class="live-band" role="region" aria-label="Inference engines">
        <div class="live-band-hdr">
          <span class="live-band-title">Inference engines</span>
          <span class="live-lbl-end">
            <span class="muted num">{engines.activeEngines.length} online</span>
            {#if engines.offlineEngines.length > 0}
              <button
                type="button"
                class="inline-toggle"
                aria-pressed={showOfflineEngines}
                onclick={() => { showOfflineEngines = !showOfflineEngines; }}
              >
                {showOfflineEngines ? 'Hide offline' : `+${engines.offlineEngines.length} offline`}
              </button>
            {/if}
          </span>
        </div>
        <div class="live-band-grid live-engines-grid">
          {#each displayedEngines as eng (eng.id)}
            <button
              type="button"
              class={['live-tile', 'live-engine-tile', { 'is-offline': !eng.up }]}
              aria-pressed={store.engine === eng.kind}
              title="Filter dashboard to {eng.displayName} ({eng.name})"
              onclick={() => toggleEngineFilter(eng)}
            >
              <span class="live-tile-id">
                <EntityIcon kind="engine" name={eng.kind} customIcons={store.meta.custom_icons} size={16} />
                <span class="live-tile-name">{eng.displayName}</span>
                {#if eng.name && eng.name.toLowerCase() !== eng.kind && eng.name.toLowerCase() !== eng.displayName.toLowerCase()}
                  <span class="muted live-eng-alias">{eng.name}</span>
                {/if}
              </span>
              <span class="live-eng-right num">
                {#if !eng.up}
                  <span class="muted">Offline</span>
                {:else if eng.busyCount > 0 && eng.phaseKey === 'read'}
                  <span class="txt-read">Reading</span>
                {:else if eng.busyCount > 0 && eng.liveTokS > 0}
                  <span class={eng.phaseKey === 'think' ? 'txt-think' : 'txt-gen'}>{eng.liveTokS.toFixed(1)} t/s</span>
                {:else if eng.modelCount > 0}
                  <span class="muted">{eng.modelCount} {eng.modelCount === 1 ? 'model' : 'models'}</span>
                {:else}
                  <span class="muted">Ready</span>
                {/if}
                <span class="row-cue" aria-hidden="true">›</span>
              </span>
            </button>
          {/each}
        </div>
      </div>
    {/if}

    <!-- Conditional Band 3: Multiple GPUs (hidden unless >= 2 GPUs are present and used, or user expanded idle GPUs) -->
    {#if hwSum.showMultiGpu}
      <div class="live-band" role="region" aria-label="Active GPUs">
        <div class="live-band-hdr">
          <span class="live-band-title">GPUs</span>
          <span class="live-lbl-end">
            <span class="muted num">
              {hwSum.usedGpus.length} of {hwSum.allGpus.length} active
            </span>
            {#if hwSum.idleGpus.length > 0}
              <button
                type="button"
                class="inline-toggle"
                aria-pressed={showIdleGpus}
                onclick={() => { showIdleGpus = !showIdleGpus; }}
              >
                {showIdleGpus ? 'Hide idle' : `+${hwSum.hiddenIdleCount} idle`}
              </button>
            {/if}
          </span>
        </div>
        <div class="live-band-grid live-gpus-grid">
          {#each hwSum.displayedGpus as g (g.index)}
            <div class={['live-tile', 'live-gpu-tile', { 'is-idle-gpu': !g.used }]} title={gpuTooltip(g)}>
              <div class="live-tile-top">
                <span class="live-tile-id">
                  <span class="gpu-idx num">GPU {g.index}</span>
                  <span class="live-tile-name">{g.shortName}</span>
                </span>
                <span class="gpu-stats num">
                  {#if g.util != null}<span class={gpuUtilTone(g.util)}>{g.util}%</span>{/if}
                  {#if g.temp != null}<span class={gpuTempTone(g.temp)}>{g.temp}°C</span>{/if}
                  {#if g.power != null}<span class="muted">{Math.round(g.power)}W</span>{/if}
                </span>
              </div>

              {#if g.vramTotal > 0}
                <div class="mem-row">
                  <div class="mem-lbl num">
                    <span>{fmtBytesGiB(g.vramUsed)} / {fmtBytesGiB(g.vramTotal)}</span>
                    <span class="muted">{g.vramPct.toFixed(0)}%</span>
                  </div>
                  <div class="mem-bar mem-bar-thin" role="img" aria-label="GPU {g.index} VRAM {g.vramPct.toFixed(0)} percent">
                    {#if g.vram_parts}
                      <span class="mem-seg mem-seg-exp" style:width="{((g.vram_parts.experts / g.vramTotal) * 100).toFixed(1)}%"></span>
                      <span class="mem-seg mem-seg-kv" style:width="{((g.vram_parts.kv / g.vramTotal) * 100).toFixed(1)}%"></span>
                      <span class="mem-seg mem-seg-oth" style:width="{((g.vram_parts.other / g.vramTotal) * 100).toFixed(1)}%"></span>
                    {:else}
                      <span class="mem-seg mem-seg-exp" style:width="{g.vramPct.toFixed(1)}%"></span>
                    {/if}
                  </div>
                </div>
              {/if}
            </div>
          {/each}
        </div>
      </div>
    {/if}
  </section>
{/if}
