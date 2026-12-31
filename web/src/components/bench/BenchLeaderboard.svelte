<script>
  import { engineDisplayName, fmtCtx, fmtGb, fmtMs, fmtPct, fmtTps, fmtTtfa } from '../../lib/benchExport.js';
  import { fmtDate } from '../../lib/format.js';
  import EntityIcon from '../EntityIcon.svelte';

  let { store } = $props();

  const COL_STORAGE = 'ghnt-bench-best-cols-v2';
  const DEFAULT_COLS = {
    ttfa: false,
    cache: true,
    tokW: true,
    itl: false,
    date: true,
    harness: false,
    hardware: false,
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

  function toggleCol(key) {
    cols = { ...cols, [key]: !cols[key] };
    try { localStorage.setItem(COL_STORAGE, JSON.stringify(cols)); } catch {}
  }

  const bench = $derived(store.bench);
  const lb = $derived(bench.leaderboard);
  const items = $derived(lb.items || []);
  const facets = $derived(lb.facets || { suites: [], engines: [], harnesses: [], depths: [], hardwares: [] });

  const distinctHwCount = $derived(new Set(items.map((it) => it.run.hardware_fingerprint).filter(Boolean)).size);
  const showHardwareCol = $derived(cols.hardware || (bench.hardware === 'all' && distinctHwCount > 1));
  const showHarnessCol = $derived(
    cols.harness ||
      bench.suiteId === 'harness-session' ||
      bench.suiteId === 'harness-cli' ||
      bench.suiteId === 'agent-cache'
  );
  const hasAnyCache = $derived(
    items.some((it) => rowVal(it, 'cache_hit_pct') != null || it.run.warm_ttft_ms != null)
  );
  const hasAnyTokW = $derived(items.some((it) => rowVal(it, 'tok_per_watt') != null));
  const showCacheCol = $derived((cols.cache && hasAnyCache) || bench.suiteId === 'agent-cache');
  const showTokWCol = $derived(cols.tokW && hasAnyTokW);

  const suiteOptions = $derived.by(() => {
    const map = new Map([
      ['standard', 'Standard'],
      ['quick', 'Quick'],
      ['context-sweep', 'Context sweep'],
      ['agent-cache', 'Agent cache'],
      ['harness-session', 'Observed sessions'],
      ['harness-cli', 'CLI harness'],
      ['llama-bench', 'llama-bench'],
    ]);
    for (const s of bench.suites || []) map.set(s.id, s.name);
    for (const s of facets.suites || []) {
      if (!map.has(s)) map.set(s, s);
    }
    return [...map.entries()];
  });

  function metricSortAttr(colKey) {
    if (bench.metric !== colKey) return undefined;
    return colKey === 'ttft_ms' || colKey === 'ttfa_ms' || colKey === 'peak_vram_bytes'
      ? 'ascending'
      : 'descending';
  }

  function rowVal(item, field) {
    if (item.point && item.point[field] != null) return item.point[field];
    return item.run[field] ?? null;
  }

  function rowTtfaTruncated(item) {
    if (item.point) return Boolean(item.point.extras?.ttfa_truncated);
    return Boolean(item.run.extras?.ttfa_truncated);
  }

  function stackMeta(run) {
    const parts = [];
    if (run.quant) parts.push(run.quant);
    if (run.kv_quant) parts.push(`${run.kv_quant} KV`);
    if (run.context_len) parts.push(fmtCtx(run.context_len));
    if (run.extras?.reasoning_mode === 'no_think') parts.push('no-think');
    return parts;
  }

  const displayRows = $derived(
    items.map((item) => ({
      item,
      r: item.run,
      stack: stackMeta(item.run),
      tg: rowVal(item, 'tg_tps'),
      pp: rowVal(item, 'pp_tps'),
      ttft: rowVal(item, 'ttft_ms'),
      ttfa: rowVal(item, 'ttfa_ms'),
      ttfaTrunc: rowTtfaTruncated(item),
      cache: rowVal(item, 'cache_hit_pct'),
      warmTtft: bench.depth == null ? (item.run.warm_ttft_ms ?? null) : null,
      tokW: rowVal(item, 'tok_per_watt'),
      itl: item.point?.extras?.itl_p50_ms ?? item.run.extras?.itl_p50_ms ?? null,
      vram: rowVal(item, 'peak_vram_bytes'),
    }))
  );

  function onRowKey(e, id) {
    if (e.key === 'Enter' || e.key === ' ') {
      e.preventDefault();
      bench.openRunDrawer(id);
    }
  }
</script>

<div class="explore-bar" role="region" aria-label="Leaderboard filters">
  <select
    aria-label="Suite"
    value={bench.suiteId}
    onchange={(e) => bench.setSuiteId(e.currentTarget.value)}
  >
    {#each suiteOptions as [id, label] (id)}
      <option value={id}>{label}</option>
    {/each}
    <option value="all">All suites</option>
  </select>

  <select
    aria-label="Hardware"
    title={bench.hardware === '' && bench.currentHwLabel ? bench.currentHwLabel : 'Filter by hardware'}
    value={bench.hardware}
    onchange={(e) => bench.setHardware(e.currentTarget.value)}
  >
    <option value="">This machine</option>
    <option value="all">All hardware</option>
    {#each facets.hardwares as hw (hw.fingerprint)}
      {#if hw.fingerprint !== bench.currentHwFingerprint}
        <option value={hw.fingerprint}>{hw.label} ({hw.runs})</option>
      {/if}
    {/each}
  </select>

  {#if (facets.engines?.length || 0) > 1 || bench.engine}
    <select
      aria-label="Engine"
      value={bench.engine}
      onchange={(e) => bench.setEngine(e.currentTarget.value)}
    >
      <option value="">All engines</option>
      {#each facets.engines as eng (eng)}
        <option value={eng}>{engineDisplayName(eng)}</option>
      {/each}
    </select>
  {/if}

  {#if (facets.depths?.length || 0) > 0 || bench.depth != null}
    <select
      aria-label="Prompt depth"
      value={bench.depth != null ? String(bench.depth) : ''}
      onchange={(e) => bench.setDepth(e.currentTarget.value ? Number(e.currentTarget.value) : null)}
    >
      <option value="">All depths (avg)</option>
      {#each facets.depths as d (d)}
        <option value={String(d)}>pp{d}</option>
      {/each}
    </select>
  {/if}

  {#if (facets.imported_runs || 0) > 0 || bench.includeImported}
    <div class="seg" role="group" aria-label="Benchmark source">
      <button
        type="button"
        aria-pressed={!bench.includeImported}
        onclick={() => bench.setIncludeImported(false)}
      >
        Local only
      </button>
      <button
        type="button"
        aria-pressed={bench.includeImported}
        onclick={() => bench.setIncludeImported(true)}
      >
        Include imported
      </button>
    </div>
  {/if}

  <span class="spacer"></span>

  {#if bench.compareIds.length === 1}
    <span class="muted" style="font-size:12px;">Select 1 more run to compare</span>
  {/if}

  <div class="col-picker-wrap">
    <button
      type="button"
      class="btn"
      aria-expanded={colMenuOpen}
      onclick={() => { colMenuOpen = !colMenuOpen; }}
    >
      Columns
    </button>
    {#if colMenuOpen}
      <div class="col-picker-menu" role="menu">
        <label class="col-opt">
          <input type="checkbox" checked={cols.ttfa} onchange={() => toggleCol('ttfa')} />
          <span>First answer</span>
        </label>
        <label class="col-opt">
          <input type="checkbox" checked={cols.cache} onchange={() => toggleCol('cache')} />
          <span>Warm cache</span>
        </label>
        <label class="col-opt">
          <input type="checkbox" checked={cols.tokW} onchange={() => toggleCol('tokW')} />
          <span>Tok/W</span>
        </label>
        <label class="col-opt">
          <input type="checkbox" checked={cols.itl} onchange={() => toggleCol('itl')} />
          <span>ITL p50</span>
        </label>
        <label class="col-opt">
          <input type="checkbox" checked={cols.date} onchange={() => toggleCol('date')} />
          <span>Date</span>
        </label>
        <label class="col-opt">
          <input type="checkbox" checked={cols.harness} onchange={() => toggleCol('harness')} />
          <span>Harness</span>
        </label>
        <label class="col-opt">
          <input type="checkbox" checked={cols.hardware} onchange={() => toggleCol('hardware')} />
          <span>Hardware</span>
        </label>
      </div>
    {/if}
  </div>
</div>

<section class="panel panel-flush">
  {#if items.length === 0 && !bench.loading}
    <div class="empty">
      <div class="empty-title">No completed benchmark runs match these filters</div>
      <div style="display:flex;gap:8px;flex-wrap:wrap;justify-content:center;">
        {#if bench.hardware === '' && (facets.hardwares?.length || 0) > 0}
          <button type="button" class="btn" onclick={() => bench.setHardware('all')}>
            Show all hardware
          </button>
        {/if}
        {#if bench.suiteId !== 'all' && (facets.suites?.length || 0) > 0}
          <button type="button" class="btn" onclick={() => bench.setSuiteId('all')}>
            Show all suites
          </button>
        {/if}
        {#if bench.capabilities.can_run}
          <button type="button" class="btn" onclick={() => bench.openRunModal()}>
            Run benchmark
          </button>
        {/if}
      </div>
    </div>
  {:else}
    <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
    <div class="tbl-wrap" tabindex="0" role="region" aria-labelledby="bench-best-caption">
      <table>
        <caption id="bench-best-caption" class="sr-only">Best benchmark runs</caption>
        <thead>
          <tr>
            <th scope="col" class="bench-chk-col" aria-label="Compare"></th>
            <th scope="col" class="r" style="width:36px;">#</th>
            <th scope="col">Model</th>
            <th scope="col">Engine</th>
            {#if showHarnessCol}
              <th scope="col">Harness</th>
            {/if}
            <th scope="col" class="r" aria-sort={metricSortAttr('tg_tps')}>
              <button type="button" class="th-sort" title="Rank by decode speed" onclick={() => bench.setMetric('tg_tps')}>
                <span>Decode</span>
                <span class="sort-ind" aria-hidden="true">{bench.metric === 'tg_tps' ? '↓' : '↕'}</span>
              </button>
            </th>
            <th scope="col" class="r" aria-sort={metricSortAttr('pp_tps')}>
              <button
                type="button"
                class="th-sort"
                title={bench.depth == null ? 'Rank by summary prefill speed across cold depths. Select a prompt depth filter to compare pp512, pp2048, or pp8192 individually.' : 'Rank by prefill speed at this depth'}
                onclick={() => bench.setMetric('pp_tps')}
              >
                <span>{bench.depth == null ? 'Prefill (avg)' : 'Prefill'}</span>
                <span class="sort-ind" aria-hidden="true">{bench.metric === 'pp_tps' ? '↓' : '↕'}</span>
              </button>
            </th>
            <th scope="col" class="r" aria-sort={metricSortAttr('ttft_ms')}>
              <button type="button" class="th-sort" title="Rank by cold TTFT" onclick={() => bench.setMetric('ttft_ms')}>
                <span>TTFT</span>
                <span class="sort-ind" aria-hidden="true">{bench.metric === 'ttft_ms' ? '↑' : '↕'}</span>
              </button>
            </th>
            {#if cols.ttfa}
              <th scope="col" class="r" aria-sort={metricSortAttr('ttfa_ms')}>
                <button type="button" class="th-sort" title="Rank by time to first answer" onclick={() => bench.setMetric('ttfa_ms')}>
                  <span>First ans</span>
                  <span class="sort-ind" aria-hidden="true">{bench.metric === 'ttfa_ms' ? '↑' : '↕'}</span>
                </button>
              </th>
            {/if}
            {#if showCacheCol}
              <th scope="col" class="r" aria-sort={metricSortAttr('cache_hit_pct')}>
                <button type="button" class="th-sort" title="Rank by warm prefix cache hit rate" onclick={() => bench.setMetric('cache_hit_pct')}>
                  <span>Warm cache</span>
                  <span class="sort-ind" aria-hidden="true">{bench.metric === 'cache_hit_pct' ? '↓' : '↕'}</span>
                </button>
              </th>
            {/if}
            {#if cols.itl}
              <th scope="col" class="r" title="Median inter-token latency">ITL p50</th>
            {/if}
            {#if showTokWCol}
              <th scope="col" class="r" aria-sort={metricSortAttr('tok_per_watt')}>
                <button type="button" class="th-sort" title="Rank by decode tokens per watt" onclick={() => bench.setMetric('tok_per_watt')}>
                  <span>Tok/W</span>
                  <span class="sort-ind" aria-hidden="true">{bench.metric === 'tok_per_watt' ? '↓' : '↕'}</span>
                </button>
              </th>
            {/if}
            <th scope="col" class="r" aria-sort={metricSortAttr('peak_vram_bytes')}>
              <button type="button" class="th-sort" title="Rank by lowest peak VRAM" onclick={() => bench.setMetric('peak_vram_bytes')}>
                <span>VRAM</span>
                <span class="sort-ind" aria-hidden="true">{bench.metric === 'peak_vram_bytes' ? '↑' : '↕'}</span>
              </button>
            </th>
            {#if cols.date}
              <th scope="col" class="r">Date</th>
            {/if}
            {#if showHardwareCol}
              <th scope="col">Hardware</th>
            {/if}
            <th scope="col" class="col-cue" aria-label="Details"></th>
          </tr>
        </thead>
        <tbody>
          {#each displayRows as row (row.r.id)}
            <tr
              class={['clickable', { 'is-selected': bench.selectedRunId === row.r.id || bench.compareIds.includes(row.r.id) }]}
              tabindex="0"
              onclick={() => bench.openRunDrawer(row.r.id)}
              onkeydown={(e) => onRowKey(e, row.r.id)}
            >
              <td class="bench-chk-col" onclick={(e) => e.stopPropagation()}>
                <input
                  type="checkbox"
                  aria-label="Compare {row.r.model}"
                  checked={bench.compareIds.includes(row.r.id)}
                  onchange={() => bench.toggleCompare(row.r.id)}
                />
              </td>
              <td class="r num muted">{row.item.rank}</td>
              <td>
                <div class="bench-model-cell">
                  <EntityIcon kind="model" name={row.r.model} customIcons={store.meta.custom_icons} size={22} />
                  <div class="bench-model-txt">
                    <span class="bench-model-name" title={row.r.model}>{row.r.model}</span>
                    <span class="bench-stack-meta">
                      {#if row.r.source === 'imported_json'}
                        <span class="pill">Imported</span>
                      {/if}
                      {#if row.stack.length > 0}
                        {#each row.stack as part (part)}
                          <span>{part}</span>
                        {/each}
                      {:else}
                        <span>Unrecorded config</span>
                      {/if}
                      {#if row.item.run_count_in_group > 1}
                        <span title="Best of {row.item.run_count_in_group} completed runs for this stack">
                          {row.item.run_count_in_group} runs
                        </span>
                      {/if}
                    </span>
                  </div>
                </div>
              </td>
              <td>
                <span class="entity-cell">
                  <EntityIcon kind="engine" name={row.r.engine} customIcons={store.meta.custom_icons} size={18} />
                  <span class="entity-cell-txt">{engineDisplayName(row.r.engine)}</span>
                  {#if row.r.engine_version}
                    <span class="muted num" style="font-size:11.5px;">{row.r.engine_version}</span>
                  {/if}
                </span>
              </td>
              {#if showHarnessCol}
                <td>
                  {#if row.r.harness && row.r.harness !== 'none'}
                    <span class="entity-cell">
                      <EntityIcon kind="harness" name={row.r.harness} customIcons={store.meta.custom_icons} size={18} />
                      <span class="entity-cell-txt">{row.r.harness}</span>
                    </span>
                  {:else}
                    <span class="muted">Direct</span>
                  {/if}
                </td>
              {/if}
              <td class="r num" style="font-weight:600;">
                <span class="txt-gen">{row.tg != null ? `${fmtTps(row.tg)} t/s` : '—'}</span>
              </td>
              <td class="r num">
                <span class="txt-read">{row.pp != null ? `${fmtTps(row.pp)} t/s` : '—'}</span>
              </td>
              <td class="r num">{row.ttft != null ? fmtMs(row.ttft) : '—'}</td>
              {#if cols.ttfa}
                <td class={['r', 'num', { 'txt-warn': row.ttfaTrunc }]}>
                  {row.ttfaTrunc || row.ttfa != null ? fmtTtfa(row.ttfa, row.ttfaTrunc) : '—'}
                </td>
              {/if}
              {#if showCacheCol}
                <td class="r num">
                  {#if row.cache != null || row.warmTtft != null}
                    <span class="txt-cache">{row.cache != null ? fmtPct(row.cache) : '—'}</span>
                    {#if row.warmTtft != null}
                      <span class="muted" style="font-size:11.5px;margin-left:5px;">{fmtMs(row.warmTtft)}</span>
                    {/if}
                  {:else}
                    <span class="muted">—</span>
                  {/if}
                </td>
              {/if}
              {#if cols.itl}
                <td class="r num muted">{row.itl != null ? `${row.itl.toFixed(1)} ms` : '—'}</td>
              {/if}
              {#if showTokWCol}
                <td class="r num">{row.tokW != null ? row.tokW.toFixed(2) : '—'}</td>
              {/if}
              <td class="r num">{row.vram != null ? fmtGb(row.vram) : '—'}</td>
              {#if cols.date}
                <td class="r num muted">{fmtDate(row.r.ts, store.meta.tz)}</td>
              {/if}
              {#if showHardwareCol}
                <td class="muted" style="max-width:250px;overflow:hidden;text-overflow:ellipsis;" title={row.r.hardware_label}>
                  {row.r.hardware_label || '—'}
                </td>
              {/if}
              <td class="col-cue"><span class="row-cue" aria-hidden="true">›</span></td>
            </tr>
          {/each}
        </tbody>
      </table>
    </div>
  {/if}
</section>
