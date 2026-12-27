<script>
  import { fmtDateTime, fmtDurMs, fmtExact, fmtLat, fmtMoney, fmtNum, fmtRatePct, harnessMeta } from '../lib/format.js';
  import EntityIcon from './EntityIcon.svelte';
  import UPlotChart from './UPlotChart.svelte';

  let { store } = $props();

  let selectedSessionId = $state('');
  let showAllTurns = $state(false);
  let showAllSessions = $state(false);
  let capturingBench = $state(false);
  let capturedBenchId = $state('');
  let captureBenchErr = $state('');

  const activeSession = $derived.by(() => {
    const list = store.sessions;
    if (!list.length) return null;
    if (store.sessionFilter) {
      const m = list.find((s) => s.id === store.sessionFilter);
      if (m) return m;
    }
    if (selectedSessionId) {
      const m = list.find((s) => s.id === selectedSessionId);
      if (m) return m;
    }
    return list[0];
  });

  const turnChart = $derived.by(() => {
    if (!activeSession) return null;
    const turns = activeSession.turns;
    return {
      data: [
        turns.map((t) => t.turn),
        turns.map((t) => t.cached),
        turns.map((t) => t.fresh),
      ],
      series: [
        { label: 'Cached', color: 'var(--phase-cache)' },
        { label: 'Uncached', color: 'var(--phase-read)' },
      ],
    };
  });

  const ttftChart = $derived.by(() => {
    if (!activeSession) return null;
    const turns = activeSession.turns;
    return {
      data: [
        turns.map((t) => t.turn),
        turns.map((t) => t.ttftS),
        turns.map((t) => t.ttfaS),
      ],
      series: [
        { label: 'TTFT', color: 'var(--phase-read)', fill: true },
        { label: 'First answer', color: 'var(--phase-think)' },
      ],
    };
  });

  const activeSessionTimedTurns = $derived(
    activeSession
      ? (activeSession.turns || []).filter((t) => t.decode != null || t.ttftS != null).length
      : 0
  );

  const activeSessionId = $derived(activeSession?.id || '');
  let lastTrackedSessionId = '';

  $effect(() => {
    const id = activeSessionId;
    if (id !== lastTrackedSessionId) {
      lastTrackedSessionId = id;
      capturedBenchId = '';
      captureBenchErr = '';
    }
  });

  async function saveSessionAsBenchmark() {
    if (!activeSession || capturingBench) return;
    const targetSession = activeSession;
    selectedSessionId = targetSession.id;
    lastTrackedSessionId = targetSession.id;
    capturingBench = true;
    captureBenchErr = '';
    const payload = targetSession.inferred
      ? {
          model: targetSession.primaryModel,
          client: targetSession.client,
          since: targetSession.startTs,
          until: targetSession.endTs,
        }
      : { session_key: targetSession.id };
    const res = await store.bench.captureSession(payload);
    capturingBench = false;
    if (res.ok && res.detail?.id) {
      capturedBenchId = res.detail.id;
    } else {
      captureBenchErr = res.error || 'Could not save session as benchmark';
    }
  }

  function openCapturedBenchmark() {
    if (!capturedBenchId) return;
    const id = capturedBenchId;
    store.bench.setSuiteId('harness-session');
    store.setView('bench');
    store.bench.openRunDrawer(id);
  }

  const visibleTurns = $derived(
    activeSession ? (showAllTurns ? activeSession.turns : activeSession.turns.slice(0, 15)) : []
  );
  const visibleSessions = $derived(
    showAllSessions ? store.sessions : store.sessions.slice(0, 20)
  );
</script>

{#if !activeSession}
  <section class="panel">
    <div class="empty">
      <div class="empty-title">No sessions match the current filters</div>
      <button type="button" class="btn btn-primary" onclick={() => store.resetFilters()}>Reset filters</button>
    </div>
  </section>
{:else}
  <!-- Selected Session Detail -->
  <section class="panel" aria-labelledby="sess-title">
    <div class="panel-hdr">
      <div class="panel-title-wrap">
        <h2
          class="panel-title"
          id="sess-title"
          title={activeSession.inferred ? 'Grouped by harness and model with 10-minute idle gaps' : `Session ID: ${activeSession.id}`}
        >
          <span class="mono">{activeSession.shortId}</span>
        </h2>
        <div class="meta-row num">
          <span>{harnessMeta(activeSession.client).name}</span>
          <span>{activeSession.model}</span>
          <span>{activeSession.turnCount} {activeSession.turnCount === 1 ? 'turn' : 'turns'}</span>
          <span>Peak {fmtNum(activeSession.peakCtx)}</span>
          <span>{fmtRatePct(activeSession.cacheRate)} cache</span>
          <span>{fmtDurMs(activeSession.wallS * 1000)}</span>
        </div>
      </div>
      <div class="panel-controls">
        {#if store.meta.live}
          {#if capturedBenchId}
            <button type="button" class="btn btn-sm" onclick={openCapturedBenchmark}>
              Saved — View benchmark ›
            </button>
          {:else}
            <button
              type="button"
              class="btn btn-sm"
              disabled={capturingBench || activeSessionTimedTurns === 0}
              title={activeSessionTimedTurns === 0
                ? 'Session has no timed turns — route harness through ghnt serve --proxy to capture decode/TTFT'
                : 'Promote this timed session into Observed sessions benchmarks'}
              onclick={saveSessionAsBenchmark}
            >
              {capturingBench ? 'Saving…' : 'Save as benchmark'}
            </button>
          {/if}
        {/if}
        {#if !activeSession.inferred}
          <button
            type="button"
            class="btn btn-sm"
            onclick={() => store.setSessionFilter(store.sessionFilter === activeSession.id ? '' : activeSession.id)}
          >
            {store.sessionFilter === activeSession.id ? 'Clear session filter' : 'Filter session'}
          </button>
        {/if}
      </div>
    </div>

    {#if captureBenchErr}
      <div class="banner warn" role="alert">
        <span class="banner-body">{captureBenchErr}</span>
        <button type="button" class="banner-dismiss" aria-label="Dismiss" onclick={() => { captureBenchErr = ''; }}>×</button>
      </div>
    {/if}

    <div class="two-col-eq">
      <div>
        <div class="panel-title" style="font-size:13px;margin-bottom:8px;">Prompt growth</div>
        {#if turnChart}
          <UPlotChart
            data={turnChart.data}
            series={turnChart.series}
            stacked={true}
            isTime={false}
            discreteX={true}
            xLabel="Turn"
            height={210}
            xFormat={(v) => (Number.isInteger(v) && v >= 1 ? `T${v}` : '')}
            yFormat={(v) => fmtNum(v)}
            themeKey={store.theme}
            ariaLabel="Session prompt growth by turn"
          />
        {/if}
      </div>

      <div>
        <div class="panel-title" style="font-size:13px;margin-bottom:8px;">Turn latency</div>
        {#if ttftChart}
          <UPlotChart
            data={ttftChart.data}
            series={ttftChart.series}
            isTime={false}
            discreteX={true}
            xLabel="Turn"
            height={210}
            xFormat={(v) => (Number.isInteger(v) && v >= 1 ? `T${v}` : '')}
            yFormat={(v) => fmtLat(v)}
            themeKey={store.theme}
            ariaLabel="Session TTFT and first answer latency by turn"
          />
        {/if}
      </div>
    </div>

    <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
    <div class="tbl-wrap" tabindex="0" role="region" aria-label="Session turns">
      <table>
        <thead>
          <tr>
            <th scope="col">Turn</th>
            <th scope="col">Time</th>
            <th scope="col">Status</th>
            <th scope="col" class="r">Prompt</th>
            <th scope="col" class="r">Uncached</th>
            <th scope="col" class="r">Cache hit</th>
            <th scope="col" class="r">Output</th>
            <th scope="col" class="r">Decode</th>
            <th scope="col" class="r">TTFT</th>
            <th scope="col" class="r">Duration</th>
            <th scope="col" class="col-cue" aria-label="Inspect"></th>
          </tr>
        </thead>
        <tbody>
          {#each visibleTurns as t (t.rec.key)}
            <tr class="clickable" onclick={() => { store.selectedRecord = t.rec; }}>
              <td class="num muted">{t.turn}</td>
              <td class="num muted">{fmtDateTime(t.ts, store.meta.tz)}</td>
              <td>
                {#if t.issue === 'ok'}
                  <span class="num muted">{t.status}</span>
                {:else}
                  <span class="pill {t.issue === 'http_error' ? 'err' : 'warn'}">{t.finish || t.issue}</span>
                {/if}
              </td>
              <td class="r num">{fmtNum(t.inp)}</td>
              <td class="r num {t.fresh >= 4096 && (t.cachePct ?? 100) < 60 ? 'txt-warn' : ''}">{fmtNum(t.fresh)}</td>
              <td class="r num">{t.cachePct != null ? `${t.cachePct.toFixed(1)}%` : '—'}</td>
              <td class="r num">{fmtExact(t.out)}</td>
              <td class="r num">{t.decode != null ? `${t.decode.toFixed(1)} t/s` : '—'}</td>
              <td class="r num">{fmtLat(t.ttftS)}</td>
              <td class="r num">{fmtLat(t.durS)}</td>
              <td class="col-cue"><span class="row-cue" aria-hidden="true">›</span></td>
            </tr>
          {/each}
        </tbody>
      </table>
    </div>
    {#if activeSession.turns.length > 15}
      <button type="button" class="btn btn-sm btn-ghost show-more-inline" onclick={() => { showAllTurns = !showAllTurns; }}>
        {showAllTurns ? 'Show less' : `Show more (${activeSession.turns.length - 15})`}
      </button>
    {/if}
  </section>

  <!-- All Sessions List -->
  <section class="panel panel-flush" aria-labelledby="sess-list-title">
    <div class="panel-hdr">
      <h2 class="panel-title" id="sess-list-title" title="Grouped by session ID, or by harness and model with 10-minute idle gaps">Sessions</h2>
    </div>
    <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
    <div class="tbl-wrap" tabindex="0" role="region" aria-labelledby="sess-list-title">
      <table>
        <thead>
          <tr>
            <th scope="col">Session</th>
            <th scope="col">Harness</th>
            <th scope="col">Model</th>
            <th scope="col" class="r">Turns</th>
            <th scope="col" class="r">Peak context</th>
            <th scope="col" class="r">Tokens</th>
            <th scope="col" class="r">Cache hit</th>
            <th scope="col" class="r">Est. cloud cost</th>
            <th scope="col" class="r">Last active</th>
            <th scope="col" class="col-cue" aria-label="Select session"></th>
          </tr>
        </thead>
        <tbody>
          {#each visibleSessions as s (s.id)}
            <tr
              class={['clickable', { 'is-selected': activeSession?.id === s.id }]}
              onclick={() => { selectedSessionId = s.id; showAllTurns = false; }}
            >
              <td title={s.inferred ? 'Grouped by time gap' : s.id}>
                <span class="entity-cell">
                  <span class="mono">{s.shortId}</span>
                  {#if s.truncated > 0}
                    <span class="pill warn">{s.truncated} truncated</span>
                  {/if}
                </span>
              </td>
              <td>
                <span class="entity-cell">
                  <EntityIcon kind="harness" name={s.client} customIcons={store.meta.custom_icons} size={18} />
                  <span>{harnessMeta(s.client).name}</span>
                </span>
              </td>
              <td>
                <span class="entity-cell">
                  <EntityIcon kind="model" name={s.primaryModel} customIcons={store.meta.custom_icons} size={18} />
                  <span class="entity-cell-txt">{s.model}</span>
                </span>
              </td>
              <td class="r num">{s.turnCount}</td>
              <td class="r num">{fmtNum(s.peakCtx)}</td>
              <td class="r num">{fmtNum(s.total)}</td>
              <td class="r num">{fmtRatePct(s.cacheRate)}</td>
              <td class="r num">{s.cloudMoney != null ? fmtMoney(s.cloudMoney, store.meta.cost) : '—'}</td>
              <td class="r num muted">{fmtDateTime(s.endTs, store.meta.tz)}</td>
              <td class="col-cue"><span class="row-cue" aria-hidden="true">›</span></td>
            </tr>
          {/each}
        </tbody>
      </table>
    </div>
    {#if store.sessions.length > 20}
      <div class="show-more-bar">
        <button type="button" class="btn btn-sm btn-ghost" onclick={() => { showAllSessions = !showAllSessions; }}>
          {showAllSessions ? 'Show less' : `Show more (${store.sessions.length - 20})`}
        </button>
      </div>
    {/if}
  </section>
{/if}
