<script>
  import { cloudPriceTooltip, fmtCompactMoney, fmtDateTime, fmtExact, fmtLat, fmtNum, fmtRatePct, harnessMeta } from '../lib/format.js';
  import { estCloudMoney } from '../lib/metrics.js';
  import EntityIcon from './EntityIcon.svelte';

  let { store } = $props();

  let dialogEl = $state(null);
  let copiedField = $state('');

  const rec = $derived(store.selectedRecord);

  $effect(() => {
    const dlg = dialogEl;
    if (!dlg) return;
    if (rec && !dlg.open) {
      dlg.showModal();
    } else if (!rec && dlg.open) {
      dlg.close();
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
    if (store.selectedRecord) store.selectedRecord = null;
  }

  const phases = $derived.by(() => {
    if (!rec) return null;
    const read = rec.ttftS ?? 0;
    const dur = rec.durS ?? (rec.estTtfaS ?? read);
    const gen = Math.max(0, dur - read);
    let think = 0;
    let answer = gen;
    let measured = false;
    if (rec.ttfaMeasured && rec.ttfaS != null && rec.ttfaS >= read) {
      think = Math.min(gen, Math.max(0, rec.ttfaS - read));
      answer = Math.max(0, gen - think);
      measured = true;
    } else if (rec.out > 0 && rec.reasoning > 0) {
      const share = Math.min(1, rec.reasoning / rec.out);
      think = gen * share;
      answer = gen - think;
    } else if (rec.reasoning === 0 && rec.ttftS != null) {
      measured = true;
    }
    const tot = Math.max(0.001, read + think + answer);
    return {
      read,
      think,
      answer,
      tot: dur,
      pRead: (read / tot) * 100,
      pThink: (think / tot) * 100,
      pAns: (answer / tot) * 100,
      measured,
    };
  });

  const cloudCost = $derived(rec ? estCloudMoney(rec, store.meta.cost) : null);

  function issueLabel(issue) {
    if (issue === 'http_error') return 'HTTP error';
    if (issue === 'truncated') return 'Hit token limit';
    if (issue === 'disconnect') return 'Disconnected';
    if (issue === 'zero_output') return 'Zero output';
    if (issue === 'upstream_error') return 'Upstream error';
    return issue;
  }

  async function copyText(label, text) {
    try {
      await navigator.clipboard.writeText(text);
      copiedField = label;
      setTimeout(() => { if (copiedField === label) copiedField = ''; }, 1500);
    } catch {
      // clipboard unavailable
    }
  }
</script>

<dialog
  bind:this={dialogEl}
  class="drawer"
  closedby="any"
  aria-labelledby="req-drawer-title"
  onclose={handleClose}
>
  {#if rec}
    <div class="dlg-hdr">
      <div class="entity-cell" style="gap:10px;min-width:0;">
        <EntityIcon kind="model" name={rec.model} customIcons={store.meta.custom_icons} size={26} />
        <div style="min-width:0;">
          <h1 class="dlg-title" id="req-drawer-title" style="overflow:hidden;text-overflow:ellipsis;white-space:nowrap;">{rec.model}</h1>
          <div class="meta-row num">
            <span>{fmtDateTime(rec.ts, store.meta.tz)}</span>
            <span>{harnessMeta(rec.client).name}</span>
            <span>{rec.engine}</span>
          </div>
        </div>
      </div>
      <form method="dialog">
        <!-- svelte-ignore a11y_autofocus -->
        <button type="submit" class="btn btn-sm" autofocus>Close</button>
      </form>
    </div>

    <div class="dlg-body">
      <!-- Exception Pill Only When Non-OK; Normal Metadata Plain -->
      <div class="meta-row" style="font-size:12.5px;">
        {#if rec.issue !== 'ok'}
          <span class="pill {rec.issue === 'http_error' ? 'err' : 'warn'}">{issueLabel(rec.issue)}</span>
        {/if}
        <span class="num">HTTP {rec.status}</span>
        <span>Finish: {rec.finish}</span>
        <span>{rec.interactive ? 'Interactive' : 'Batch'}</span>
        <span>{rec.via}</span>
      </div>

      <!-- Phase Latency Breakdown -->
      {#if phases}
        <section style="display:flex;flex-direction:column;gap:8px;">
          <div style="display:flex;align-items:baseline;justify-content:space-between;gap:8px;">
            <strong style="font-size:13px;" title={phases.measured ? 'Measured phase timings' : 'Estimated from TTFT and reasoning token share'}>
              Phase breakdown
            </strong>
            <span class="num muted" style="font-size:12px;">Total {fmtLat(phases.tot)}</span>
          </div>
          <div class="anat-track" style="height:14px;">
            <span class="anat-seg mem-seg-read" style:width="{phases.pRead.toFixed(1)}%" title="Read: {fmtLat(phases.read)}"></span>
            <span class="anat-seg mem-seg-think" style:width="{phases.pThink.toFixed(1)}%" title="Thinking: {fmtLat(phases.think)}"></span>
            <span class="anat-seg mem-seg-gen" style:width="{phases.pAns.toFixed(1)}%" title="Answer: {fmtLat(phases.answer)}"></span>
          </div>
          <div class="anat-legend num">
            <span class="anat-leg-item"><span class="dot" style:background="var(--phase-read)"></span>Read {fmtLat(phases.read)}</span>
            <span class="anat-leg-item"><span class="dot" style:background="var(--phase-think)"></span>Thinking {fmtLat(phases.think)}</span>
            <span class="anat-leg-item"><span class="dot" style:background="var(--phase-gen)"></span>Answer {fmtLat(phases.answer)}</span>
          </div>
        </section>
      {/if}

      <!-- Flat Key-Value Metrics -->
      <div class="kv-grid">
        <div class="kv-item">
          <span class="kv-k">Prompt tokens</span>
          <span class="kv-v num">{fmtExact(rec.inp)}</span>
        </div>
        <div class="kv-item" title="{fmtExact(rec.cached)} cached, {fmtExact(rec.fresh)} uncached">
          <span class="kv-k">Cache hit</span>
          <span class="kv-v num txt-cache">{fmtRatePct(rec.cacheRate)} ({fmtNum(rec.cached)})</span>
        </div>
        <div class="kv-item" title="{fmtExact(rec.reasoning)} thinking, {fmtExact(rec.answer)} answer">
          <span class="kv-k">Output tokens</span>
          <span class="kv-v num">{fmtExact(rec.out)}</span>
        </div>
        <div class="kv-item">
          <span class="kv-k">Decode speed</span>
          <span class="kv-v num txt-gen">{rec.decode != null ? `${rec.decode.toFixed(1)} t/s` : '—'}</span>
        </div>
        <div class="kv-item" title="Estimated from uncached prompt tokens divided by TTFT">
          <span class="kv-k">Prefill speed</span>
          <span class="kv-v num txt-read">{rec.prefillTps != null ? `${fmtNum(rec.prefillTps)} t/s` : '—'}</span>
        </div>
        <div class="kv-item" title="Time to first token">
          <span class="kv-k">TTFT</span>
          <span class="kv-v num">{fmtLat(rec.ttftS)}</span>
        </div>
        <div class="kv-item" title={rec.ttfaMeasured ? 'Measured time to first answer token' : 'Estimated time to first answer token'}>
          <span class="kv-k">First answer</span>
          <span class="kv-v num">{fmtLat(rec.estTtfaS)}</span>
        </div>
        <div class="kv-item" title={`Estimated cloud API equivalent — ${cloudPriceTooltip(rec.model, store.meta.cost)}`}>
          <span class="kv-k">
            <span>Est. cloud cost</span>
            {#if store.meta.live && cloudCost == null}
              <button
                type="button"
                class="btn btn-sm btn-ghost"
                style="height:20px;padding:0 6px;font-size:11px;"
                onclick={() => store.openPricing(rec.model)}
              >
                Map price
              </button>
            {/if}
          </span>
          <span class="kv-v num">{cloudCost != null ? fmtCompactMoney(cloudCost, store.meta.cost) : 'Unmapped'}</span>
        </div>
      </div>

      <!-- Literal Machine IDs -->
      {#if rec.session || rec.trace}
        <div class="kv-grid">
          <div class="kv-item">
            <span class="kv-k">
              <span>Session ID</span>
              {#if rec.session}
                <button type="button" class="btn btn-sm btn-ghost" style="height:20px;padding:0 6px;font-size:11px;" onclick={() => copyText('session', rec.session)}>
                  {copiedField === 'session' ? 'Copied' : 'Copy'}
                </button>
              {/if}
            </span>
            <span class="kv-v mono" title={rec.session || ''}>{rec.session || '—'}</span>
          </div>
          <div class="kv-item">
            <span class="kv-k">
              <span>Trace ID</span>
              {#if rec.trace}
                <button type="button" class="btn btn-sm btn-ghost" style="height:20px;padding:0 6px;font-size:11px;" onclick={() => copyText('trace', rec.trace)}>
                  {copiedField === 'trace' ? 'Copied' : 'Copy'}
                </button>
              {/if}
            </span>
            <span class="kv-v mono" title={rec.trace || ''}>{rec.trace || '—'}</span>
          </div>
        </div>
      {/if}
    </div>

    <div class="dlg-foot">
      {#if rec.session}
        <button type="button" class="btn" onclick={() => store.openSession(rec.session)}>Open session</button>
      {/if}
      <button type="button" class="btn btn-primary" onclick={() => store.filterPair(rec.model, rec.client, rec.engine)}>
        Filter model &amp; harness
      </button>
    </div>
  {/if}
</dialog>
