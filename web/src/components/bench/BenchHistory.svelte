<script>
  import { engineDisplayName, fmtGb, fmtMs, fmtTps } from '../../lib/benchExport.js';
  import { fmtDateTime } from '../../lib/format.js';
  import EntityIcon from '../EntityIcon.svelte';

  let { store } = $props();

  const bench = $derived(store.bench);
  const page = $derived(bench.runsPage);
  const items = $derived(page.items || []);
  const totalPages = $derived(Math.max(1, Math.ceil((page.total || 0) / (page.limit || 50))));

  let searchDraft = $state('');
  let debounceTimer = null;

  $effect(() => {
    searchDraft = bench.historyQuery || '';
  });

  function onSearchInput(val) {
    searchDraft = val;
    clearTimeout(debounceTimer);
    debounceTimer = setTimeout(() => {
      bench.setHistoryQuery(val);
    }, 180);
  }

  function onRowKey(e, id) {
    if (e.key === 'Enter' || e.key === ' ') {
      e.preventDefault();
      bench.openRunDrawer(id);
    }
  }
</script>

<div class="explore-bar" role="region" aria-label="History filters">
  <div class="search-wrap">
    <input
      type="search"
      class="search-input"
      aria-label="Search benchmark runs"
      placeholder="Search model, engine, notes"
      value={searchDraft}
      oninput={(e) => onSearchInput(e.currentTarget.value)}
    />
  </div>

  <select
    aria-label="Suite"
    value={bench.historySuite}
    onchange={(e) => bench.setHistorySuite(e.currentTarget.value)}
  >
    <option value="all">All suites</option>
    <option value="standard">Standard</option>
    <option value="quick">Quick</option>
    <option value="context-sweep">Context sweep</option>
    <option value="agent-cache">Agent cache</option>
    <option value="harness-session">Observed sessions</option>
    <option value="harness-cli">CLI harness</option>
    <option value="llama-bench">llama-bench</option>
  </select>

  {#if (bench.leaderboard.facets?.engines?.length || 0) > 1 || bench.historyEngine}
    <select
      aria-label="Engine"
      value={bench.historyEngine}
      onchange={(e) => bench.setHistoryEngine(e.currentTarget.value)}
    >
      <option value="">All engines</option>
      {#each bench.leaderboard.facets?.engines || [] as eng (eng)}
        <option value={eng}>{engineDisplayName(eng)}</option>
      {/each}
    </select>
  {/if}

  <div class="seg" role="group" aria-label="Run status">
    <button
      type="button"
      aria-pressed={bench.historyStatus === 'completed'}
      onclick={() => bench.setHistoryStatus('completed')}
    >
      Completed
    </button>
    <button
      type="button"
      aria-pressed={bench.historyStatus === 'all'}
      onclick={() => bench.setHistoryStatus('all')}
    >
      All
    </button>
  </div>
</div>

<section class="panel panel-flush">
  {#if items.length === 0 && !bench.loading}
    <div class="empty">
      <div class="empty-title">No benchmark runs recorded yet</div>
      {#if bench.capabilities.can_run}
        <button type="button" class="btn" onclick={() => bench.openRunModal()}>
          Run benchmark
        </button>
      {/if}
    </div>
  {:else}
    <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
    <div class="tbl-wrap" tabindex="0" role="region" aria-labelledby="bench-hist-caption">
      <table>
        <caption id="bench-hist-caption" class="sr-only">Benchmark run history</caption>
        <thead>
          <tr>
            <th scope="col" class="bench-chk-col" aria-label="Compare"></th>
            <th scope="col">Date</th>
            <th scope="col">Model</th>
            <th scope="col">Suite</th>
            <th scope="col">Engine</th>
            <th scope="col" class="r">Decode</th>
            <th scope="col" class="r">Prefill</th>
            <th scope="col" class="r">TTFT</th>
            <th scope="col" class="r">VRAM</th>
            <th scope="col" class="col-cue" aria-label="Details"></th>
          </tr>
        </thead>
        <tbody>
          {#each items as r (r.id)}
            <tr
              class={['clickable', { 'is-selected': bench.selectedRunId === r.id || bench.compareIds.includes(r.id) }]}
              tabindex="0"
              onclick={() => bench.openRunDrawer(r.id)}
              onkeydown={(e) => onRowKey(e, r.id)}
            >
              <td class="bench-chk-col" onclick={(e) => e.stopPropagation()}>
                <input
                  type="checkbox"
                  aria-label="Compare {r.model}"
                  checked={bench.compareIds.includes(r.id)}
                  onchange={() => bench.toggleCompare(r.id)}
                />
              </td>
              <td class="num muted">{fmtDateTime(r.ts, store.meta.tz)}</td>
              <td>
                <div class="bench-model-cell">
                  <EntityIcon kind="model" name={r.model} customIcons={store.meta.custom_icons} size={20} />
                  <div class="bench-model-txt">
                    <span class="bench-model-name" title={r.model}>{r.model}</span>
                    {#if r.quant || r.kv_quant || r.status !== 'completed' || r.source === 'imported_json'}
                      <span class="bench-stack-meta">
                        {#if r.source === 'imported_json'}
                          <span class="pill">Imported</span>
                        {/if}
                        {#if r.quant}<span>{r.quant}</span>{/if}
                        {#if r.kv_quant}<span>{r.kv_quant} KV</span>{/if}
                        {#if r.status === 'cancelled'}
                          <span class="pill warn">Cancelled</span>
                        {:else if r.status === 'failed'}
                          <span class="pill err">Failed</span>
                        {/if}
                      </span>
                    {/if}
                  </div>
                </div>
              </td>
              <td class="muted">{r.suite_id}</td>
              <td>
                <span class="entity-cell">
                  <EntityIcon kind="engine" name={r.engine} customIcons={store.meta.custom_icons} size={18} />
                  <span class="entity-cell-txt">{engineDisplayName(r.engine)}</span>
                </span>
              </td>
              <td class="r num" style="font-weight:600;">
                <span class="txt-gen">{r.tg_tps != null ? `${fmtTps(r.tg_tps)} t/s` : '—'}</span>
              </td>
              <td class="r num">
                <span class="txt-read">{r.pp_tps != null ? `${fmtTps(r.pp_tps)} t/s` : '—'}</span>
              </td>
              <td class="r num">{r.ttft_ms != null ? fmtMs(r.ttft_ms) : '—'}</td>
              <td class="r num">{r.peak_vram_bytes != null ? fmtGb(r.peak_vram_bytes) : '—'}</td>
              <td class="col-cue"><span class="row-cue" aria-hidden="true">›</span></td>
            </tr>
          {/each}
        </tbody>
      </table>
    </div>

    {#if totalPages > 1}
      <div class="pager">
        <span class="num">Page {page.page} of {totalPages} ({page.total} runs)</span>
        <div class="pager-right">
          <button
            type="button"
            class="btn btn-sm"
            disabled={page.page <= 1}
            onclick={() => bench.setHistoryPage(page.page - 1)}
          >
            Previous
          </button>
          <button
            type="button"
            class="btn btn-sm"
            disabled={page.page >= totalPages}
            onclick={() => bench.setHistoryPage(page.page + 1)}
          >
            Next
          </button>
        </div>
      </div>
    {/if}
  {/if}
</section>
