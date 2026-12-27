<script>
  import { costSymbol, fmtDateTime, fmtExact, fmtLat, fmtNum, harnessMeta } from '../lib/format.js';
  import EntityIcon from './EntityIcon.svelte';

  let { store } = $props();

  const rep = $derived(store.reliability);

  let showAllSources = $state(false);
  let showAllSamples = $state(false);

  const hist = $derived.by(() => {
    const list = store.buckets.list;
    const slice = list.length > 16 ? list.slice(-16) : list;
    const maxHttp = Math.max(1, ...slice.map((b) => b.errs));
    const maxSilent = Math.max(1, ...slice.map((b) => b.silentIssues));
    return {
      bars: slice.map((b) => ({
        ts: b.ts,
        label: b.label,
        errs: b.errs,
        silent: b.silentIssues,
        httpPct: b.errs > 0 ? Math.max(8, (b.errs / maxHttp) * 100) : 0,
        silentPct: b.silentIssues > 0 ? Math.max(8, (b.silentIssues / maxSilent) * 100) : 0,
      })),
    };
  });

  let maxGpuTemp = $state(82);
  let minCachePct = $state(0);
  let maxBudget = $state(0);
  let maxTruncPct = $state(10);

  $effect(() => {
    const th = store.thresholds;
    maxGpuTemp = th.maxGpuTemp;
    minCachePct = th.minCachePct;
    maxBudget = th.maxBudget;
    maxTruncPct = th.maxTruncPct;
  });

  function saveThresholds(e) {
    e.preventDefault();
    store.updateThresholds({
      maxGpuTemp: Number(maxGpuTemp) || 0,
      minCachePct: Number(minCachePct) || 0,
      maxBudget: Number(maxBudget) || 0,
      maxTruncPct: Number(maxTruncPct) || 0,
    });
    store.announce('Saved alert thresholds');
  }

  const silentTotal = $derived(
    rep.counts.truncated + rep.counts.disconnect + rep.counts.zero_output + rep.counts.upstream_error
  );

  function issueLabel(issue) {
    if (issue === 'http_error') return 'HTTP error';
    if (issue === 'truncated') return 'Hit token limit';
    if (issue === 'disconnect') return 'Disconnected';
    if (issue === 'zero_output') return 'Zero output';
    if (issue === 'upstream_error') return 'Upstream error';
    return issue;
  }

  const visibleSources = $derived(showAllSources ? rep.sources : rep.sources.slice(0, 10));
  const visibleSamples = $derived(showAllSamples ? rep.samples : rep.samples.slice(0, 15));
</script>

<!-- Two-Card Failure Summary -->
<section class="guard-grid" aria-label="Failure summary">
  <article class="guard-card">
    <div class="guard-head">
      <h2 class="panel-title" title="Requests returning a non-200 HTTP status ({(rep.cleanRate * 100).toFixed(1)}% clean overall)">
        HTTP errors
      </h2>
      <button type="button" class="explore-link" onclick={() => store.openExplore({ metric: 'errors', groupBy: 'model', subgroupBy: '' })}>
        Explore ›
      </button>
    </div>

    <div class="guard-mid">
      <div class="guard-big-num num {rep.counts.http_error > 0 ? 'txt-err' : ''}">{fmtExact(rep.counts.http_error)}</div>
      <div class="guard-bars" role="img" aria-label="HTTP errors over time">
        {#each hist.bars as b (b.ts)}
          <span
            class="guard-bar"
            style:height="{b.httpPct.toFixed(0)}%"
            style:background={b.errs > 0 ? 'var(--err)' : 'var(--border-soft)'}
            style:opacity={b.errs > 0 ? 1 : 0.35}
            title="{b.label}: {b.errs} HTTP errors"
          ></span>
        {/each}
      </div>
    </div>

    <div class="guard-breakdown">
      <div class="guard-row">
        <span class="guard-row-lbl"><span class="dot" style:background="var(--err)"></span>Non-200 responses</span>
        <strong class="num">{fmtExact(rep.counts.http_error)}</strong>
      </div>
      <div class="guard-row">
        <span class="guard-row-lbl"><span class="dot" style:background="var(--ok)"></span>Clean completions</span>
        <strong class="num">{fmtExact(rep.counts.ok)}</strong>
      </div>
    </div>
  </article>

  <article class="guard-card">
    <div class="guard-head">
      <h2 class="panel-title" title="HTTP 200 responses that hit token limits, disconnected, or returned empty output">
        Silent failures
      </h2>
      <button type="button" class="explore-link" onclick={() => store.openLogs('failures')}>
        Logs ›
      </button>
    </div>

    <div class="guard-mid">
      <div class="guard-big-num num {silentTotal > 0 ? 'txt-warn' : ''}">{fmtExact(silentTotal)}</div>
      <div class="guard-bars" role="img" aria-label="Silent failures over time">
        {#each hist.bars as b (b.ts)}
          <span
            class="guard-bar"
            style:height="{b.silentPct.toFixed(0)}%"
            style:background={b.silent > 0 ? 'var(--c0)' : 'var(--border-soft)'}
            style:opacity={b.silent > 0 ? 1 : 0.35}
            title="{b.label}: {b.silent} silent failures"
          ></span>
        {/each}
      </div>
    </div>

    <div class="guard-breakdown">
      <div class="guard-row">
        <span class="guard-row-lbl"><span class="dot" style:background="var(--phase-think)"></span>Hit token limit</span>
        <strong class="num">{fmtExact(rep.counts.truncated)}</strong>
      </div>
      <div class="guard-row">
        <span class="guard-row-lbl"><span class="dot" style:background="var(--c0)"></span>Client disconnected</span>
        <strong class="num">{fmtExact(rep.counts.disconnect)}</strong>
      </div>
      <div class="guard-row">
        <span class="guard-row-lbl"><span class="dot" style:background="var(--c5)"></span>Zero output or upstream error</span>
        <strong class="num">{fmtExact(rep.counts.zero_output + rep.counts.upstream_error)}</strong>
      </div>
    </div>
  </article>
</section>

<!-- Alert Thresholds (1 label per input, zero sublabel walls) -->
<section class="panel" aria-labelledby="alerts-cfg-title">
  <div class="panel-hdr">
    <h2 class="panel-title" id="alerts-cfg-title" title="Saved in this browser. Set any threshold to 0 to disable it.">
      Alert thresholds
    </h2>
    {#if store.activeAlerts.length > 0}
      <span class="pill warn num">{store.activeAlerts.length} active</span>
    {/if}
  </div>

  <form class="form-grid" onsubmit={saveThresholds}>
    <div class="field">
      <label for="th-temp">GPU temperature (°C)</label>
      <input id="th-temp" type="number" min="0" max="110" step="1" placeholder="0 (off)" title="Set to 0 to disable" bind:value={maxGpuTemp} />
    </div>
    <div class="field">
      <label for="th-cache">Minimum cache hit (%)</label>
      <input id="th-cache" type="number" min="0" max="100" step="1" placeholder="0 (off)" title="Set to 0 to disable" bind:value={minCachePct} />
    </div>
    <div class="field">
      <label for="th-budget">Est. cloud cost alert ({costSymbol(store.meta.cost)})</label>
      <input id="th-budget" type="number" min="0" step="0.5" placeholder="0 (off)" title="Alert when estimated cloud-equivalent cost reaches this threshold. Set to 0 to disable." bind:value={maxBudget} />
    </div>
    <div class="field">
      <label for="th-trunc">Truncation rate (%)</label>
      <input id="th-trunc" type="number" min="0" max="100" step="1" placeholder="0 (off)" title="Set to 0 to disable" bind:value={maxTruncPct} />
    </div>
    <div class="field">
      <button type="submit" class="btn btn-primary">Save thresholds</button>
    </div>
  </form>
</section>

<!-- Failures by Model & Harness + Finish Reasons -->
<div class={rep.sources.length > 0 ? 'two-col' : ''}>
  {#if rep.sources.length > 0}
    <section class="panel panel-flush" aria-labelledby="fail-src-title">
      <div class="panel-hdr">
        <h2 class="panel-title" id="fail-src-title">Failures by model &amp; harness</h2>
      </div>
      <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
      <div class="tbl-wrap" tabindex="0" role="region" aria-labelledby="fail-src-title">
        <table>
          <thead>
            <tr>
              <th scope="col">Model</th>
              <th scope="col">Harness</th>
              <th scope="col" class="r">HTTP</th>
              <th scope="col" class="r">Limit</th>
              <th scope="col" class="r">Abort</th>
              <th scope="col" class="r">Empty</th>
              <th scope="col" class="r">Rate</th>
              <th scope="col" class="col-cue" aria-label="Filter row"></th>
            </tr>
          </thead>
          <tbody>
            {#each visibleSources as s (s.key)}
              <tr class="clickable" onclick={() => store.filterPair(s.model, s.client, s.engine)}>
                <td>
                  <span class="entity-cell">
                    <EntityIcon kind="model" name={s.model} customIcons={store.meta.custom_icons} size={18} />
                    <span class="entity-cell-txt">{s.model}</span>
                  </span>
                </td>
                <td>
                  <span class="entity-cell">
                    <EntityIcon kind="harness" name={s.client} customIcons={store.meta.custom_icons} size={18} />
                    <span>{harnessMeta(s.client).name}</span>
                  </span>
                </td>
                <td class="r num {s.httpErr ? 'txt-err' : 'muted'}">{s.httpErr}</td>
                <td class="r num {s.truncated ? 'txt-warn' : 'muted'}">{s.truncated}</td>
                <td class="r num {s.disconnect ? 'txt-warn' : 'muted'}">{s.disconnect}</td>
                <td class="r num {s.zeroOut ? 'txt-warn' : 'muted'}">{s.zeroOut}</td>
                <td class="r num"><strong>{(s.issueRate * 100).toFixed(1)}%</strong></td>
                <td class="col-cue"><span class="row-cue" aria-hidden="true">›</span></td>
              </tr>
            {/each}
          </tbody>
        </table>
      </div>
      {#if rep.sources.length > 10}
        <div class="show-more-bar">
          <button type="button" class="btn btn-sm btn-ghost" onclick={() => { showAllSources = !showAllSources; }}>
            {showAllSources ? 'Show less' : `Show more (${rep.sources.length - 10})`}
          </button>
        </div>
      {/if}
    </section>
  {/if}

  {#if rep.finishes.length > 0}
    <section class="panel panel-flush" aria-labelledby="fin-dist-title">
      <div class="panel-hdr">
        <h2 class="panel-title" id="fin-dist-title">Completion status</h2>
      </div>
      <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
      <div class="tbl-wrap" tabindex="0" role="region" aria-labelledby="fin-dist-title">
        <table>
          <thead>
            <tr>
              <th scope="col">HTTP</th>
              <th scope="col">Finish reason</th>
              <th scope="col" class="r">Requests</th>
              <th scope="col" class="r">Share</th>
            </tr>
          </thead>
          <tbody>
            {#each rep.finishes as f (f.status + ':' + f.finish)}
              <tr>
                <td class="num">{f.status}</td>
                <td>{f.finish}</td>
                <td class="r num">{fmtExact(f.count)}</td>
                <td class="r num muted">{rep.total ? ((f.count / rep.total) * 100).toFixed(1) : '0.0'}%</td>
              </tr>
            {/each}
          </tbody>
        </table>
      </div>
    </section>
  {/if}
</div>

<!-- Recent Failure Samples (hidden when zero issues) -->
{#if rep.samples.length > 0}
  <section class="panel panel-flush" aria-labelledby="fail-samples-title">
    <div class="panel-hdr">
      <h2 class="panel-title" id="fail-samples-title">Recent failures</h2>
    </div>
    <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
    <div class="tbl-wrap" tabindex="0" role="region" aria-labelledby="fail-samples-title">
      <table>
        <thead>
          <tr>
            <th scope="col">Time</th>
            <th scope="col">Issue</th>
            <th scope="col">Model</th>
            <th scope="col">Harness</th>
            <th scope="col" class="r">Prompt</th>
            <th scope="col" class="r">Output</th>
            <th scope="col" class="r">Duration</th>
            <th scope="col">Status</th>
            <th scope="col" class="col-cue" aria-label="Inspect"></th>
          </tr>
        </thead>
        <tbody>
          {#each visibleSamples as r (r.key)}
            <tr class="clickable" onclick={() => { store.selectedRecord = r; }}>
              <td class="num muted">{fmtDateTime(r.ts, store.meta.tz)}</td>
              <td><span class="pill {r.issue === 'http_error' ? 'err' : 'warn'}">{issueLabel(r.issue)}</span></td>
              <td>
                <span class="entity-cell">
                  <EntityIcon kind="model" name={r.model} customIcons={store.meta.custom_icons} size={18} />
                  <span class="entity-cell-txt">{r.model}</span>
                </span>
              </td>
              <td>
                <span class="entity-cell">
                  <EntityIcon kind="harness" name={r.client} customIcons={store.meta.custom_icons} size={18} />
                  <span>{harnessMeta(r.client).name}</span>
                </span>
              </td>
              <td class="r num">{fmtNum(r.inp)}</td>
              <td class="r num">{fmtExact(r.out)}</td>
              <td class="r num">{fmtLat(r.durS)}</td>
              <td class="num muted">{r.issue === 'http_error' ? r.status : `${r.status} ${r.finish}`}</td>
              <td class="col-cue"><span class="row-cue" aria-hidden="true">›</span></td>
            </tr>
          {/each}
        </tbody>
      </table>
    </div>
    {#if rep.samples.length > 15}
      <div class="show-more-bar">
        <button type="button" class="btn btn-sm btn-ghost" onclick={() => { showAllSamples = !showAllSamples; }}>
          {showAllSamples ? 'Show less' : `Show more (${rep.samples.length - 15})`}
        </button>
      </div>
    {/if}
  </section>
{/if}
