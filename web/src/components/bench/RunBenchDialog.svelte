<script>
  import { engineDisplayName } from '../../lib/benchExport.js';
  import { harnessMeta } from '../../lib/format.js';

  let { store } = $props();

  const bench = $derived(store.bench);
  let dialogEl = $state(null);

  let modalMode = $state('synthetic'); // 'synthetic' | 'session'
  let suiteId = $state('standard');
  let sweepCeiling = $state('32768');
  let targetChoice = $state('');
  let customUrl = $state('');
  let modelChoice = $state('');
  let customModel = $state('');
  let disableThinking = $state(false);
  let notes = $state('');
  let quant = $state('');
  let kvQuant = $state('');
  let contextLen = $state('');
  let reps = $state('');
  let maxDepth = $state('');
  let flashAttn = $state(''); // '' | 'true' | 'false'
  let speculativeMode = $state('');
  let engineVersion = $state('');

  // Capture session tab state
  let sessionChoice = $state('');
  let captureBusy = $state(false);
  let captureError = $state('');

  const targets = $derived(bench.targets || []);
  const selectedTargetObj = $derived(targets.find((t) => t.name === targetChoice) || null);
  const targetModels = $derived(selectedTargetObj?.models || []);
  const useCustomUrl = $derived(targetChoice === '__custom__' || targets.length === 0);
  const useCustomModel = $derived(useCustomUrl || modelChoice === '__custom__' || targetModels.length === 0);

  const sessionOptions = $derived(
    (store.sessions || []).slice(0, 40).map((s) => {
      const timedTurns = (s.turns || []).filter((t) => t.decode != null || t.ttftS != null).length;
      return { session: s, timedTurns };
    })
  );
  const selectedSessionEntry = $derived(
    sessionOptions.find((o) => o.session.id === sessionChoice) || sessionOptions[0] || null
  );

  $effect(() => {
    const dlg = dialogEl;
    if (!dlg) return;
    if (bench.runModalOpen && !dlg.open) {
      initFormFromPrefill();
      dlg.showModal();
    } else if (!bench.runModalOpen && dlg.open) {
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

  function initFormFromPrefill() {
    const pf = bench.rerunPrefill;
    modalMode = pf?.mode === 'session' ? 'session' : 'synthetic';
    captureError = '';
    const defaultSuite =
      pf?.suite_id && pf.suite_id !== 'harness-session'
        ? pf.suite_id
        : bench.suiteId !== 'all' && bench.suiteId !== 'harness-session'
          ? bench.suiteId
          : 'standard';
    suiteId = defaultSuite;
    sweepCeiling = '32768';
    disableThinking = pf?.extras?.reasoning_mode === 'no_think';
    notes = pf?.notes || '';
    quant = pf?.quant || '';
    kvQuant = pf?.kv_quant || '';
    contextLen = pf?.context_len ? String(pf.context_len) : '';
    reps = '';
    maxDepth = '';
    flashAttn = pf?.flash_attn != null ? String(pf.flash_attn) : '';
    speculativeMode = pf?.speculative_mode || '';
    engineVersion = pf?.engine_version || '';

    const firstTimed = sessionOptions.find((o) => o.timedTurns > 0) || sessionOptions[0];
    sessionChoice = pf?.sessionId || firstTimed?.session?.id || '';

    const list = bench.targets || [];
    if (list.length > 0) {
      const matched = pf?.engine
        ? list.find((t) => t.kind === pf.engine || t.name === pf.engine)
        : list.find((t) => t.up && (t.models?.length || 0) > 0) || list.find((t) => t.up) || list[0];
      targetChoice = (matched || list[0]).name;
      const models = (matched || list[0]).models || [];
      if (pf?.model && models.some((m) => m.id === pf.model)) {
        modelChoice = pf.model;
        customModel = '';
      } else if (pf?.model) {
        modelChoice = '__custom__';
        customModel = pf.model;
      } else if (models.length > 0) {
        modelChoice = models[0].id;
        customModel = '';
      } else {
        modelChoice = '__custom__';
        customModel = '';
      }
    } else {
      targetChoice = '__custom__';
      customUrl = 'http://127.0.0.1:11434';
      modelChoice = '__custom__';
      customModel = pf?.model || '';
    }
  }

  function onTargetChange(nextName) {
    targetChoice = nextName;
    if (nextName === '__custom__') {
      if (!customUrl) customUrl = 'http://127.0.0.1:11434';
      modelChoice = '__custom__';
      return;
    }
    const obj = targets.find((t) => t.name === nextName);
    const ms = obj?.models || [];
    if (ms.length > 0) {
      modelChoice = ms[0].id;
      customModel = '';
    } else {
      modelChoice = '__custom__';
    }
  }

  function handleClose() {
    if (dialogEl) dialogEl.returnValue = '';
    if (bench.runModalOpen) bench.closeRunModal();
  }

  async function onSubmit(e) {
    e.preventDefault();
    if (modalMode === 'session') {
      if (!selectedSessionEntry) return;
      captureBusy = true;
      captureError = '';
      const s = selectedSessionEntry.session;
      const payload = s.inferred
        ? {
            model: s.primaryModel,
            client: s.client,
            since: s.startTs,
            until: s.endTs,
            quant: quant.trim() || undefined,
            kv_quant: kvQuant.trim() || undefined,
            notes: notes.trim() || undefined,
          }
        : {
            session_key: s.id,
            quant: quant.trim() || undefined,
            kv_quant: kvQuant.trim() || undefined,
            notes: notes.trim() || undefined,
          };
      const res = await bench.captureSession(payload);
      captureBusy = false;
      if (!res.ok) {
        captureError = res.error || 'Could not capture session';
        return;
      }
      bench.closeRunModal();
      if (res.detail?.id) bench.openRunDrawer(res.detail.id);
      return;
    }

    const targetVal = useCustomUrl ? customUrl.trim() : targetChoice;
    const modelVal = useCustomModel ? customModel.trim() : modelChoice;
    const effMaxDepth = maxDepth
      ? Number(maxDepth) || undefined
      : suiteId === 'context-sweep'
        ? Number(sweepCeiling) || 32768
        : undefined;

    const payload = {
      suite_id: suiteId,
      target: targetVal || undefined,
      model: modelVal || undefined,
      reasoning_mode: disableThinking ? 'no_think' : 'default',
      notes: notes.trim() || undefined,
      quant: quant.trim() || undefined,
      kv_quant: kvQuant.trim() || undefined,
      context_len: contextLen ? Number(contextLen) || undefined : undefined,
      reps_override: reps ? Number(reps) || undefined : undefined,
      max_depth_override: effMaxDepth,
      flash_attn: flashAttn === '' ? undefined : flashAttn === 'true',
      speculative_mode: speculativeMode.trim() || undefined,
      engine_version: engineVersion.trim() || undefined,
    };
    await bench.startRun(payload);
  }
</script>

<dialog
  bind:this={dialogEl}
  class="modal-box"
  closedby="any"
  aria-labelledby="run-bench-title"
  onclose={handleClose}
>
  <div class="dlg-hdr">
    <h1 class="dlg-title" id="run-bench-title">Run benchmark</h1>
    <form method="dialog">
      <button type="submit" class="btn btn-sm">Close</button>
    </form>
  </div>

  <div class="bench-modal-tabs" role="tablist" aria-label="Benchmark source">
    <button
      type="button"
      role="tab"
      class="subtab"
      aria-selected={modalMode === 'synthetic'}
      onclick={() => { modalMode = 'synthetic'; captureError = ''; }}
    >
      Synthetic suite
    </button>
    <button
      type="button"
      role="tab"
      class="subtab"
      aria-selected={modalMode === 'session'}
      onclick={() => { modalMode = 'session'; captureError = ''; }}
    >
      Capture session
    </button>
  </div>

  <form class="bench-form" onsubmit={onSubmit}>
    <div class="dlg-body">
      {#if modalMode === 'synthetic'}
        {#if bench.modalError}
          <div class="banner err" role="alert">
            <span class="banner-body">{bench.modalError}</span>
          </div>
        {/if}

        <div class="field">
          <label for="bench-suite">Suite</label>
          <!-- svelte-ignore a11y_autofocus -->
          <select
            id="bench-suite"
            class="bench-full"
            autofocus
            value={suiteId}
            onchange={(e) => { suiteId = e.currentTarget.value; }}
          >
            <option value="standard">Standard (~1–2 min, 512 / 2K / 8K + warm)</option>
            <option value="quick">Quick (~20 s, 512 / 2K smoke test)</option>
            <option value="context-sweep">Context sweep (~3–6 min, 512 to 32K+)</option>
            <option value="agent-cache">Agent cache (~2 min, 12K cold / warm / parked)</option>
            <option value="concurrency">Concurrency (~3 min, c=1/2/4/8 multi-stream)</option>
          </select>
        </div>

        {#if suiteId === 'context-sweep'}
          <div class="field">
            <label for="bench-sweep-cap">Sweep depth ceiling</label>
            <select
              id="bench-sweep-cap"
              class="bench-full"
              value={sweepCeiling}
              onchange={(e) => { sweepCeiling = e.currentTarget.value; }}
            >
              <option value="32768">Up to 32K (default)</option>
              <option value="65536">Up to 64K</option>
              <option value="131072">Up to 128K</option>
            </select>
          </div>
        {/if}

        <div class="field">
          <label for="bench-target">Target engine</label>
          <select
            id="bench-target"
            class="bench-full"
            value={targetChoice}
            onchange={(e) => onTargetChange(e.currentTarget.value)}
          >
            {#each targets as t (t.name)}
              <option value={t.name}>
                {t.name} ({engineDisplayName(t.kind)}){t.up ? '' : ' — offline'}
              </option>
            {/each}
            <option value="__custom__">Custom loopback URL</option>
          </select>
        </div>

        {#if useCustomUrl}
          <div class="field">
            <label for="bench-url">Target URL</label>
            <input
              id="bench-url"
              type="text"
              class="bench-input mono"
              placeholder="http://127.0.0.1:11434"
              bind:value={customUrl}
              required
            />
          </div>
        {/if}

        {#if !useCustomUrl && targetModels.length > 0}
          <div class="field">
            <label for="bench-model-sel">Model</label>
            <select
              id="bench-model-sel"
              class="bench-full"
              value={modelChoice}
              onchange={(e) => { modelChoice = e.currentTarget.value; }}
            >
              {#each targetModels as m (m.id)}
                <option value={m.id}>{m.id}{m.quant ? ` (${m.quant})` : ''}</option>
              {/each}
              <option value="__custom__">Custom model ID</option>
            </select>
          </div>
        {/if}

        {#if useCustomModel}
          <div class="field">
            <label for="bench-model-txt">Model ID</label>
            <input
              id="bench-model-txt"
              type="text"
              class="bench-input mono"
              placeholder="Leave empty to auto-detect from /v1/models"
              bind:value={customModel}
            />
          </div>
        {/if}

        <label class="bench-check" title="Requests non-thinking output when supported by the engine">
          <input type="checkbox" bind:checked={disableThinking} />
          <span>Disable thinking</span>
        </label>

        <div class="field">
          <label for="bench-notes">Notes</label>
          <input
            id="bench-notes"
            type="text"
            class="bench-input"
            maxlength="240"
            placeholder="Optional note (e.g. fp8 KV, stock power limit)"
            bind:value={notes}
          />
        </div>

        <details class="bench-adv">
          <summary>Advanced overrides</summary>
          <div class="bench-adv-grid">
            <div class="field">
              <label for="bench-quant">Quantization</label>
              <input id="bench-quant" type="text" class="bench-input" placeholder="Auto" bind:value={quant} />
            </div>
            <div class="field">
              <label for="bench-kv">KV cache quant</label>
              <input id="bench-kv" type="text" class="bench-input" placeholder="Auto" bind:value={kvQuant} />
            </div>
            <div class="field">
              <label for="bench-ctx">Context length</label>
              <input id="bench-ctx" type="number" class="bench-input" min="512" step="1024" placeholder="Auto" bind:value={contextLen} />
            </div>
            <div class="field">
              <label for="bench-reps">Cold reps (1–10)</label>
              <input id="bench-reps" type="number" class="bench-input" min="1" max="10" placeholder="Suite default" bind:value={reps} />
            </div>
            <div class="field">
              <label for="bench-depth">Max depth (tokens)</label>
              <input id="bench-depth" type="number" class="bench-input" min="512" max="262144" step="512" placeholder="Suite default" bind:value={maxDepth} />
            </div>
            <div class="field">
              <label for="bench-flash-attn">Flash attention</label>
              <select id="bench-flash-attn" class="bench-full" value={flashAttn} onchange={(e) => { flashAttn = e.currentTarget.value; }}>
                <option value="">Auto</option>
                <option value="true">Enabled</option>
                <option value="false">Disabled</option>
              </select>
            </div>
            <div class="field">
              <label for="bench-speculative">Speculative mode</label>
              <input id="bench-speculative" type="text" class="bench-input" placeholder="Auto (e.g. MTP, EAGLE)" bind:value={speculativeMode} />
            </div>
            <div class="field">
              <label for="bench-engine-version">Engine version</label>
              <input id="bench-engine-version" type="text" class="bench-input mono" placeholder="Auto-detected" bind:value={engineVersion} />
            </div>
          </div>
        </details>

        <div class="muted" style="font-size:12px;">
          {suiteId === 'agent-cache'
            ? 'Synthetic 12K agent prefix (cold, warm, and parked after side request). Prompts are never stored.'
            : suiteId === 'concurrency'
              ? 'Multi-stream concurrency sweep (c=1/2/4/8). Reports aggregate tok/s, per-stream tok/s, and TTFT under load.'
              : 'Direct API run (temperature 0.2, seed 42). Prompts are never stored.'}
        </div>
      {:else}
        {#if captureError}
          <div class="banner err" role="alert">
            <span class="banner-body">{captureError}</span>
          </div>
        {/if}

        {#if sessionOptions.length === 0}
          <div class="empty" style="padding:16px 0;">
            <div class="empty-title">No observed sessions in the current window</div>
            <span>Route a coding agent through <code class="mono">ghnt serve --proxy</code> to capture real harness timings.</span>
          </div>
        {:else}
          <div class="field">
            <label for="bench-sess-sel">Observed session</label>
            <select
              id="bench-sess-sel"
              class="bench-full"
              value={sessionChoice}
              onchange={(e) => { sessionChoice = e.currentTarget.value; captureError = ''; }}
            >
              {#each sessionOptions as opt (opt.session.id)}
                <option value={opt.session.id}>
                  {opt.session.shortId} — {harnessMeta(opt.session.client).name} / {opt.session.primaryModel} ({opt.timedTurns}/{opt.session.turnCount} timed)
                </option>
              {/each}
            </select>
          </div>

          {#if selectedSessionEntry && selectedSessionEntry.timedTurns === 0}
            <div class="banner warn" role="status">
              <span class="banner-body">
                This session has zero measured decode or TTFT timings. Route the harness through <code class="mono">ghnt serve --proxy</code> to capture timings.
              </span>
            </div>
          {/if}

          <div class="bench-adv-grid" style="padding-top:0;">
            <div class="field">
              <label for="cap-quant">Quantization</label>
              <input id="cap-quant" type="text" class="bench-input" placeholder="Optional" bind:value={quant} />
            </div>
            <div class="field">
              <label for="cap-kv">KV cache quant</label>
              <input id="cap-kv" type="text" class="bench-input" placeholder="Optional" bind:value={kvQuant} />
            </div>
          </div>

          <div class="field">
            <label for="cap-notes">Notes</label>
            <input
              id="cap-notes"
              type="text"
              class="bench-input"
              maxlength="240"
              placeholder="Optional note about the task or setup"
              bind:value={notes}
            />
          </div>
        {/if}
      {/if}
    </div>

    <div class="dlg-foot">
      <button type="button" class="btn" onclick={() => bench.closeRunModal()}>Cancel</button>
      {#if modalMode === 'synthetic'}
        <button type="submit" class="btn btn-primary" disabled={bench.starting || bench.status.running}>
          {bench.starting ? 'Starting…' : 'Start benchmark'}
        </button>
      {:else}
        <button
          type="submit"
          class="btn btn-primary"
          disabled={captureBusy || !selectedSessionEntry || selectedSessionEntry.timedTurns === 0}
        >
          {captureBusy ? 'Saving…' : 'Save as benchmark'}
        </button>
      {/if}
    </div>
  </form>
</dialog>
