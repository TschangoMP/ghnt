<script>
  import { costSymbol, fmtDateTime, fmtExact, fmtLat, fmtNum, harnessMeta } from '../lib/format.js';
  import { buildBuckets, buildReliabilityReport, fmtFinishLabel, isSyntheticTraffic } from '../lib/metrics.js';
  import EntityIcon from './EntityIcon.svelte';

  let { store } = $props();

  let scopePref = $state('interactive');
  let showAllSources = $state(false);
  let showAllSamples = $state(false);

  const fullRep = $derived(store.reliability);
  const canToggleScope = $derived(
    store.cls === 'all' && fullRep.syntheticCount > 0 && fullRep.interactiveCount > 0
  );
  const excludeSynthetic = $derived(canToggleScope && scopePref === 'interactive');

  const scopedRows = $derived(
    excludeSynthetic ? store.currentRows.filter((r) => !isSyntheticTraffic(r)) : store.currentRows
  );
  const rep = $derived(
    excludeSynthetic ? buildReliabilityReport(store.currentRows, { excludeSynthetic: true }) : fullRep
  );
  const scopedBuckets = $derived(
    excludeSynthetic
      ? buildBuckets(scopedRows, store.bounds, store.bucketMode, store.range, store.meta.tz, store.meta.cost)
      : store.buckets
  );

  function shortAxisLabel(label) {
    if (!label) return '';
    const parts = String(label).split(' ');
    return parts.length > 1 ? parts[1] : label;
  }

  function silentBarColor(b) {
    if (!b.silentIssues) return 'var(--border-soft)';
    if (b.silentTrunc >= b.silentDisc && b.silentTrunc >= b.silentOther && b.silentTrunc > 0) {
      return 'var(--phase-think)';
    }
    if (b.silentOther >= b.silentDisc && b.silentOther > 0) return 'var(--c5)';
    return 'var(--c0)';
  }

  const hist = $derived.by(() => {
    const list = scopedBuckets.list;
    const slice = list.length > 16 ? list.slice(-16) : list;
    const maxHttp = Math.max(1, ...slice.map((b) => b.errs));
    const maxSilent = Math.max(1, ...slice.map((b) => b.silentIssues));
    const peakHttp = Math.max(0, ...slice.map((b) => b.errs));
    const peakSilent = Math.max(0, ...slice.map((b) => b.silentIssues));
    return {
      startLabel: shortAxisLabel(slice[0]?.label || ''),
      endLabel: shortAxisLabel(slice[slice.length - 1]?.label || ''),
      peakHttp,
      peakSilent,
      bars: slice.map((b) => ({
        ts: b.ts,
        label: b.label,
        errs: b.errs,
        silent: b.silentIssues,
        httpPct: b.errs > 0 ? Math.max(10, (b.errs / maxHttp) * 100) : 0,
        silentPct: b.silentIssues > 0 ? Math.max(10, (b.silentIssues / maxSilent) * 100) : 0,
        silentColor: silentBarColor(b),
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
  const httpRatePct = $derived(rep.total > 0 ? ((rep.counts.http_error / rep.total) * 100).toFixed(1) : '0.0');
  const silentRatePct = $derived(rep.total > 0 ? ((silentTotal / rep.total) * 100).toFixed(1) : '0.0');

  const thresholdSummary = $derived.by(() => {
    const parts = [];
    const th = store.thresholds;
    if (th.maxGpuTemp > 0) parts.push(`GPU ${th.maxGpuTemp}°C`);
    if (th.minCachePct > 0) parts.push(`Cache < ${th.minCachePct}%`);
    if (th.maxBudget > 0) parts.push(`Cloud ${costSymbol(store.meta.cost)}${th.maxBudget}`);
    if (th.maxTruncPct > 0) parts.push(`Trunc ${th.maxTruncPct}%`);
    return parts;
  });

  function issueLabel(issue) {
    if (issue === 'http_error') return 'HTTP error';
    if (issue === 'truncated') return 'Hit token limit';
    if (issue === 'disconnect') return 'Disconnected';
    if (issue === 'zero_output') return 'Zero output';
    if (issue === 'upstream_error') return 'Upstream error';
    return issue;
  }

  function formatStatusCell(r) {
    if (r.issue === 'http_error') return String(r.status);
    const fin = String(r.finish || '').trim();
    if (!fin || fin.toLowerCase() === 'unlogged') return String(r.status);
    return `${r.status} ${fin}`;
  }

  const visibleSources = $derived(showAllSources ? rep.sources : rep.sources.slice(0, 10));
  const visibleSamples = $derived(showAllSamples ? rep.samples : rep.samples.slice(0, 15));
</script>

{#if canToggleScope}
  <div class="rel-scope-bar">
    <div class="seg seg-sm" role="group" aria-label="Traffic scope">
      <button
        type="button"
        aria-pressed={scopePref === 'interactive'}
        onclick={() => { scopePref = 'interactive'; }}
        title="Exclude synthetic benchmark runs, eval harnesses, and raw unauthenticated probes"
      >
        <span>Interactive</span>
        <span class="muted num">{fmtExact(fullRep.interactiveCount)}</span>
      </button>
      <button
        type="button"
        aria-pressed={scopePref === 'all'}
        onclick={() => { scopePref = 'all'; }}
        title="Include benchmarks, evals, and probes alongside interactive sessions"
      >
        <span>All traffic</span>
        <span class="muted num">{fmtExact(fullRep.allTotal)}</span>
      </button>
    </div>
    {#if excludeSynthetic}
      <span class="muted num" style="font-size:12px;">
        Hiding {fmtExact(fullRep.syntheticCount)} benchmark/eval requests
      </span>
    {/if}
  </div>
{/if}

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
      <div class="guard-metric">
        <div class="guard-big-num num {rep.counts.http_error > 0 ? 'txt-err' : ''}">{fmtExact(rep.counts.http_error)}</div>
        <div class="guard-sub num">{httpRatePct}% of {fmtExact(rep.total)}</div>
      </div>
      <div class="guard-bars-wrap">
        <div class="guard-bars" role="img" aria-label="HTTP errors over time (peak {hist.peakHttp})">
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
        {#if hist.bars.length > 0}
          <div class="guard-bars-axis num">
            <span>{hist.startLabel}</span>
            <span>{hist.peakHttp > 0 ? `peak ${hist.peakHttp}` : '0 errors'}</span>
            <span>{hist.endLabel}</span>
          </div>
        {/if}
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
      <div class="guard-metric">
        <div class="guard-big-num num {silentTotal > 0 ? 'txt-warn' : ''}">{fmtExact(silentTotal)}</div>
        <div class="guard-sub num">{silentRatePct}% of {fmtExact(rep.total)}</div>
      </div>
      <div class="guard-bars-wrap">
        <div class="guard-bars" role="img" aria-label="Silent failures over time (peak {hist.peakSilent})">
          {#each hist.bars as b (b.ts)}
            <span
              class="guard-bar"
              style:height="{b.silentPct.toFixed(0)}%"
              style:background={b.silentColor}
              style:opacity={b.silent > 0 ? 1 : 0.35}
              title="{b.label}: {b.silent} silent failures"
            ></span>
          {/each}
        </div>
        {#if hist.bars.length > 0}
          <div class="guard-bars-axis num">
            <span>{hist.startLabel}</span>
            <span>{hist.peakSilent > 0 ? `peak ${hist.peakSilent}` : '0 silent'}</span>
            <span>{hist.endLabel}</span>
          </div>
        {/if}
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

<!-- Failures by Model & Harness + Finish Reasons -->
<div class={rep.sources.length > 0 ? 'rel-tables-grid' : ''}>
  {#if rep.sources.length > 0}
    <section class="panel panel-flush" aria-labelledby="fail-src-title">
      <div class="panel-hdr">
        <h2 class="panel-title" id="fail-src-title">Failures by model &amp; harness</h2>
      </div>
      <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
      <div class="tbl-wrap tbl-compact" tabindex="0" role="region" aria-labelledby="fail-src-title">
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
                <td class="cell-model">
                  <span class="entity-cell" title={s.model}>
                    <EntityIcon kind="model" name={s.model} customIcons={store.meta.custom_icons} size={18} />
                    <span class="entity-cell-txt">{s.model}</span>
                  </span>
                </td>
                <td class="cell-harness">
                  <span class="entity-cell" title={harnessMeta(s.client).name}>
                    <EntityIcon kind="harness" name={s.client} customIcons={store.meta.custom_icons} size={18} />
                    <span class="entity-cell-txt">{harnessMeta(s.client).name}</span>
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
      <div class="tbl-wrap tbl-compact" tabindex="0" role="region" aria-labelledby="fin-dist-title">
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
                <td class="num {f.status !== 200 ? 'txt-err' : ''}">{f.status}</td>
                <td class={f.finish === 'unlogged' ? 'muted' : ''}>{fmtFinishLabel(f.finish)}</td>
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
                <span class="entity-cell" title={r.model}>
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
              <td class="num muted">{formatStatusCell(r)}</td>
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

<!-- Collapsible Alert Thresholds (secondary settings tucked below primary diagnostics) -->
<details class="panel panel-disclosure" open={store.activeAlerts.length > 0}>
  <summary class="panel-disclosure-sum">
    <span class="panel-title" title="Saved in this browser. Set any threshold to 0 to disable it.">
      Alert thresholds
    </span>
    <span class="meta-row num">
      {#each thresholdSummary as part (part)}
        <span>{part}</span>
      {/each}
      {#if store.activeAlerts.length > 0}
        <span class="pill warn num">{store.activeAlerts.length} active</span>
      {/if}
    </span>
  </summary>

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
</details>
