<script>
  import { fmtDateTime } from '../lib/format.js';
  import EntityIcon from './EntityIcon.svelte';

  let { store } = $props();

  const SOURCES = [
    { id: 'models.dev', label: 'models.dev (MIT)' },
    { id: 'litellm', label: 'LiteLLM (MIT)' },
    { id: 'openrouter', label: 'OpenRouter' },
  ];

  let dialogEl = $state(null);
  let selectedSource = $state('models.dev');
  let filterQuery = $state('');

  // Inline editor state (never uses nested modals)
  let editingModel = $state('');
  let consumedFocus = $state('');
  let addingNew = $state(false);
  let customModelName = $state('');
  let catalogQuery = $state('');
  let catalogResults = $state([]);
  let catalogTotal = $state(0);
  let catalogSource = $state('bundled');
  let catalogLoading = $state(false);
  let aliasKey = $state('');
  let refLabel = $state('');
  let inputRate = $state('');
  let cachedRate = $state('');
  let outputRate = $state('');
  let formError = $state('');
  let fieldErrors = $state({ model: '', in: '', cached: '', out: '' });

  let catSearchTimer = null;

  const pState = $derived(store.pricingState);
  const pData = $derived(pState.data);
  const canEdit = $derived(pData ? Boolean(pData.can_edit) : true);
  const canSync = $derived(pData ? Boolean(pData.can_sync) : !store.meta.demo);

  const modelsList = $derived.by(() => {
    const raw = pData?.models || [];
    const q = filterQuery.trim().toLowerCase();
    if (!q) return raw;
    return raw.filter(
      (row) =>
        row.model.toLowerCase().includes(q) ||
        (row.price?.reference || '').toLowerCase().includes(q) ||
        row.match_source.toLowerCase().includes(q)
    );
  });

  const unmappedCount = $derived(
    (pData?.models || []).filter((r) => r.match_source === 'unmapped').length
  );

  $effect(() => {
    const dlg = dialogEl;
    if (!dlg) return;
    if (store.pricingOpen && !dlg.open) {
      formError = '';
      fieldErrors = { model: '', in: '', cached: '', out: '' };
      addingNew = false;
      editingModel = '';
      filterQuery = '';
      if (pData?.synced?.source) {
        selectedSource = pData.synced.source;
      }
      dlg.showModal();
    } else if (!store.pricingOpen && dlg.open) {
      dlg.close();
    }
  });

  // Sync default source & focus model once data arrives
  $effect(() => {
    if (!store.pricingOpen) return;
    if (pData?.synced?.source && !pState.syncing) {
      selectedSource = pData.synced.source;
    }
    const focus = store.pricingFocusModel;
    if (focus && pData && focus !== consumedFocus) {
      consumedFocus = focus;
      const hit = (pData.models || []).find((m) => m.model === focus);
      if (hit) {
        startEditRow(hit);
      } else {
        startAddModel(focus);
      }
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
    clearTimeout(catSearchTimer);
    if (dialogEl) dialogEl.returnValue = '';
    editingModel = '';
    consumedFocus = '';
    addingNew = false;
    if (store.pricingOpen) store.closePricing();
  }

  function fmtUsdRate(v) {
    if (v == null || !Number.isFinite(v)) return '—';
    const s = v < 0.01 ? v.toFixed(5) : v < 0.1 ? v.toFixed(4) : v.toFixed(3);
    return `$${s.replace(/0+$/, '').replace(/\.$/, '')}`;
  }

  function fmtSyncedDate(iso) {
    if (!iso) return '';
    const ms = Date.parse(iso);
    if (!Number.isFinite(ms)) return iso.slice(0, 10);
    return fmtDateTime(Math.floor(ms / 1000), store.meta.tz);
  }

  function seedSearchFromModel(modelId) {
    const bare = String(modelId || '').split('/').pop() || '';
    const cleaned = bare
      .replace(/\.gguf$/i, '')
      .replace(/[-_:](?:ud|mxfp4|nvfp4|fp8|fp4|bf16|fp16|q\d(?:_[a-z0-9]+)*|iq\d(?:_[a-z0-9]+)*|latest)$/gi, '')
      .replace(/[:_]+/g, ' ')
      .trim();
    return cleaned.split(/\s+/).slice(0, 2).join(' ');
  }

  async function runCatalogSearch(q) {
    catalogLoading = true;
    const res = await store.searchPriceCatalog(q, 12);
    catalogResults = res.items || [];
    catalogTotal = res.total || 0;
    catalogSource = res.source || 'bundled';
    catalogLoading = false;
  }

  function scheduleCatalogSearch(q) {
    clearTimeout(catSearchTimer);
    catSearchTimer = setTimeout(() => {
      runCatalogSearch(q);
    }, 120);
  }

  function startEditRow(row) {
    if (!canEdit) return;
    if (editingModel === row.model && !addingNew) {
      editingModel = '';
      return;
    }
    addingNew = false;
    editingModel = row.model;
    customModelName = row.model;
    aliasKey = row.alias_key || '';
    refLabel = row.price?.reference || '';
    inputRate = row.price ? String(row.price.in) : '';
    cachedRate = row.price && !row.price.cached_fallback ? String(row.price.cached) : '';
    outputRate = row.price ? String(row.price.out) : '';
    formError = '';
    fieldErrors = { model: '', in: '', cached: '', out: '' };
    catalogQuery = row.alias_key || seedSearchFromModel(row.model);
    runCatalogSearch(catalogQuery);
  }

  function startAddModel(prefill = '') {
    if (!canEdit) return;
    editingModel = '';
    addingNew = true;
    customModelName = prefill;
    aliasKey = '';
    refLabel = '';
    inputRate = '';
    cachedRate = '';
    outputRate = '';
    formError = '';
    fieldErrors = { model: '', in: '', cached: '', out: '' };
    catalogQuery = prefill ? seedSearchFromModel(prefill) : '';
    runCatalogSearch(catalogQuery);
  }

  function cancelEdit() {
    editingModel = '';
    addingNew = false;
    formError = '';
    fieldErrors = { model: '', in: '', cached: '', out: '' };
  }

  function applyCatalogMatch(entry) {
    aliasKey = entry.id;
    refLabel = entry.reference;
    inputRate = String(entry.in);
    cachedRate = entry.cached_fallback ? '' : String(entry.cached);
    outputRate = String(entry.out);
    formError = '';
    fieldErrors = { ...fieldErrors, in: '', cached: '', out: '' };
  }

  function onRateInput(field) {
    aliasKey = '';
    if (fieldErrors[field]) {
      fieldErrors = { ...fieldErrors, [field]: '' };
    }
    formError = '';
  }

  function parseRateField(raw, required) {
    const s = String(raw ?? '').trim();
    if (!s) {
      return required ? { ok: false, error: 'Enter a USD rate per 1M tokens' } : { ok: true, value: null };
    }
    const n = Number(s);
    if (!Number.isFinite(n) || n < 0 || n > 100000) {
      return { ok: false, error: 'Use a number between 0 and 100,000' };
    }
    return { ok: true, value: n };
  }

  function validateFieldOnBlur(field) {
    if (field === 'model') {
      const m = customModelName.trim();
      fieldErrors = { ...fieldErrors, model: m ? '' : 'Enter the model ID as logged by GHNT' };
      return;
    }
    const raw = field === 'in' ? inputRate : field === 'cached' ? cachedRate : outputRate;
    const res = parseRateField(raw, field !== 'cached');
    fieldErrors = { ...fieldErrors, [field]: res.ok ? '' : res.error };
  }

  async function onSaveMapping(e) {
    e.preventDefault();
    const targetModel = (addingNew ? customModelName : editingModel).trim();
    const nextErrs = { model: '', in: '', cached: '', out: '' };
    if (!targetModel) {
      nextErrs.model = 'Enter the model ID as logged by GHNT';
    }
    const inRes = parseRateField(inputRate, !aliasKey);
    const cachedRes = parseRateField(cachedRate, false);
    const outRes = parseRateField(outputRate, !aliasKey);
    if (!inRes.ok) nextErrs.in = inRes.error;
    if (!cachedRes.ok) nextErrs.cached = cachedRes.error;
    if (!outRes.ok) nextErrs.out = outRes.error;

    fieldErrors = nextErrs;
    const firstBad = ['model', 'in', 'cached', 'out'].find((k) => nextErrs[k]);
    if (firstBad) {
      formError = 'Fix the highlighted fields before saving.';
      const focusId =
        firstBad === 'model'
          ? 'price-edit-model'
          : firstBad === 'in'
            ? 'price-edit-in'
            : firstBad === 'cached'
              ? 'price-edit-cached'
              : 'price-edit-out';
      dialogEl?.querySelector(`#${focusId}`)?.focus();
      return;
    }

    const payload = {
      model: targetModel,
      alias_key: aliasKey || undefined,
      reference: refLabel.trim() || undefined,
      in: inRes.value ?? undefined,
      cached: cachedRes.value ?? undefined,
      out: outRes.value ?? undefined,
    };

    const res = await store.savePriceMapping(payload);
    if (!res.ok) {
      formError = res.error || 'Could not save mapping';
      return;
    }
    editingModel = '';
    addingNew = false;
    formError = '';
  }

  async function onResetMapping(modelName) {
    formError = '';
    const res = await store.deletePriceMapping(modelName);
    if (!res.ok) {
      formError = res.error || 'Could not reset mapping';
      return;
    }
    if (editingModel === modelName) {
      editingModel = '';
    }
  }

  async function onSyncClick() {
    formError = '';
    const res = await store.syncPrices(selectedSource);
    if (res.ok && (editingModel || addingNew)) {
      runCatalogSearch(catalogQuery);
    }
  }
</script>

<dialog
  bind:this={dialogEl}
  class="modal-box pricing-modal"
  closedby="any"
  aria-labelledby="pricing-dlg-title"
  onclose={handleClose}
>
  <div class="dlg-hdr">
    <h1 class="dlg-title" id="pricing-dlg-title">Reference prices</h1>
    <form method="dialog">
      <button type="submit" class="btn btn-sm">Close</button>
    </form>
  </div>

  <div class="dlg-body">
    <!-- Catalog Update Bar -->
    <section class="price-sync-box" aria-labelledby="price-sync-heading">
      <div class="price-sync-top">
        <div style="min-width:0;">
          <h2 class="price-sec-title" id="price-sync-heading">Price catalog</h2>
          <div class="meta-row num">
            {#if pData?.synced}
              <span>{pData.synced.source} ({pData.synced.license})</span>
              <span>{pData.synced.entries.toLocaleString()} entries</span>
              <span>Synced {fmtSyncedDate(pData.synced.synced_at)}</span>
            {:else}
              <span>Offline fallback ({store.meta.cost.snapshot_date || 'bundled'})</span>
            {/if}
          </div>
        </div>

        <div class="price-sync-ctrls">
          <label for="price-source-sel" class="sr-only">Catalog source</label>
          <!-- svelte-ignore a11y_autofocus -->
          <select
            id="price-source-sel"
            autofocus
            disabled={!canSync || pState.syncing}
            value={selectedSource}
            onchange={(e) => { selectedSource = e.currentTarget.value; }}
          >
            {#each SOURCES as s (s.id)}
              <option value={s.id}>{s.label}</option>
            {/each}
          </select>
          <button
            type="button"
            class={['btn', { 'btn-primary': !editingModel && !addingNew }]}
            disabled={!canSync || pState.syncing}
            title={!canSync && pData?.reason ? pData.reason : 'Download latest cloud reference prices'}
            onclick={onSyncClick}
          >
            {pState.syncing ? 'Updating…' : 'Update prices'}
          </button>
        </div>
      </div>

      {#if pData?.reason && (!canSync || !canEdit)}
        <p class="price-note muted">{pData.reason}</p>
      {/if}
      {#if pState.error}
        <div class="banner err" role="alert">
          <span class="banner-body">{pState.error}</span>
        </div>
      {:else if pState.statusMsg}
        <div class="price-status txt-ok" role="status">{pState.statusMsg}</div>
      {/if}
    </section>

    <!-- Observed Models & Custom Price Mappings -->
    <section class="price-models-sec" aria-labelledby="price-models-heading">
      <div class="price-models-hdr">
        <div class="price-models-title-wrap">
          <h2 class="price-sec-title" id="price-models-heading">Model mappings</h2>
          {#if unmappedCount > 0}
            <span class="pill warn">{unmappedCount} unmapped</span>
          {/if}
        </div>
        <div class="price-models-ctrls">
          {#if (pData?.models?.length || 0) > 6}
            <search>
              <label for="price-model-filter" class="sr-only">Filter models</label>
              <input
                id="price-model-filter"
                type="search"
                class="price-filter-input"
                placeholder="Filter models…"
                autocorrect="off"
                autocapitalize="none"
                spellcheck="false"
                bind:value={filterQuery}
              />
            </search>
          {/if}
          {#if canEdit}
            <button
              type="button"
              class="btn btn-sm"
              onclick={() => (addingNew ? cancelEdit() : startAddModel())}
            >
              {addingNew ? 'Cancel new' : 'Add model'}
            </button>
          {/if}
        </div>
      </div>

      {#if addingNew}
        {@render mappingEditor(null)}
      {/if}

      {#if pState.loading && !pData}
        <div class="empty" style="padding:20px 0;">Loading model prices…</div>
      {:else if modelsList.length === 0}
        <div class="empty" style="padding:20px 0;">
          <div class="empty-title">
            {filterQuery ? 'No models match that filter' : 'No models observed yet'}
          </div>
          {#if !filterQuery && canEdit}
            <button type="button" class="btn btn-sm" onclick={() => startAddModel()}>
              Add model mapping
            </button>
          {/if}
        </div>
      {:else}
        <ul class="price-list" role="list">
          {#each modelsList as row (row.model)}
            <li class={['price-item', { 'is-open': !addingNew && editingModel === row.model }]}>
              <div class="price-row-bar">
                <button
                  type="button"
                  class="price-row-btn"
                  aria-expanded={!addingNew && editingModel === row.model}
                  disabled={!canEdit}
                  onclick={() => startEditRow(row)}
                >
                  <EntityIcon kind="model" name={row.model} customIcons={store.meta.custom_icons} size={20} />
                  <span class="price-row-main">
                    <span class="price-row-name" title={row.model}>{row.model}</span>
                    <span class="price-row-ref">
                      {#if row.match_source === 'unmapped'}
                        <span class="pill warn">Unmapped</span>
                      {:else if row.has_override}
                        <span class="pill">Mapped</span>
                        <span class="muted">{row.alias_key || row.price?.reference || 'Custom rate'}</span>
                      {:else if row.match_source === 'config'}
                        <span class="muted">ghnt.toml ({row.price?.reference || 'custom'})</span>
                      {:else}
                        <span class="muted">{row.price?.reference || 'Auto'}</span>
                      {/if}
                    </span>
                  </span>
                  <span class="price-row-rates num">
                    {#if row.price}
                      <span title="Input / Cached / Output USD per 1M tokens">
                        {fmtUsdRate(row.price.in)} / {fmtUsdRate(row.price.cached)} / {fmtUsdRate(row.price.out)}
                      </span>
                    {:else}
                      <span class="muted">—</span>
                    {/if}
                  </span>
                  {#if canEdit}
                    <span class="price-row-cta">{!addingNew && editingModel === row.model ? 'Close' : row.match_source === 'unmapped' ? 'Map' : 'Edit'}</span>
                  {/if}
                </button>
              </div>

              {#if !addingNew && editingModel === row.model}
                {@render mappingEditor(row)}
              {/if}
            </li>
          {/each}
        </ul>
      {/if}
    </section>
  </div>
</dialog>

{#snippet mappingEditor(row)}
  <form class="price-editor" onsubmit={onSaveMapping} novalidate>
    {#if formError}
      <div class="banner err" role="alert">
        <span class="banner-body">{formError}</span>
      </div>
    {/if}

    {#if addingNew}
      <div class="field">
        <label for="price-edit-model">Model ID</label>
        <input
          id="price-edit-model"
          name="model"
          type="text"
          class="bench-input mono"
          placeholder="Exact model ID as logged (e.g. qwen3.5-35b-q4_k_xl)"
          autocorrect="off"
          autocapitalize="none"
          spellcheck="false"
          required
          aria-invalid={fieldErrors.model ? 'true' : undefined}
          aria-describedby={fieldErrors.model ? 'price-err-model' : undefined}
          bind:value={customModelName}
          oninput={() => { if (fieldErrors.model) fieldErrors = { ...fieldErrors, model: '' }; }}
          onblur={() => validateFieldOnBlur('model')}
        />
        {#if fieldErrors.model}
          <span id="price-err-model" class="field-err">{fieldErrors.model}</span>
        {/if}
      </div>
    {/if}

    <div class="field">
      <label for="price-cat-search">Match a reference cloud model</label>
      <input
        id="price-cat-search"
        type="search"
        class="bench-input"
        placeholder="Search {catalogSource} catalog (e.g. qwen3, deepseek, llama-3.3)…"
        autocorrect="off"
        autocapitalize="none"
        spellcheck="false"
        bind:value={catalogQuery}
        oninput={(e) => scheduleCatalogSearch(e.currentTarget.value)}
      />
      {#if aliasKey}
        <div class="price-alias-note">
          <span>Linked to <code class="mono">{aliasKey}</code> (auto-refreshes when prices update)</span>
          <button type="button" class="foot-action" onclick={() => { aliasKey = ''; }}>Unlink</button>
        </div>
      {/if}
      {#if catalogLoading}
        <div class="muted" style="font-size:11.5px;">Searching catalog…</div>
      {:else if catalogResults.length > 0}
        <ul class="price-cat-list" role="list" aria-label="Matching catalog models">
          {#each catalogResults as item (item.id + ':' + item.source)}
            <li>
              <button
                type="button"
                aria-pressed={aliasKey === item.id}
                class={['price-cat-item', { 'is-picked': aliasKey === item.id }]}
                onclick={() => applyCatalogMatch(item)}
              >
                <span class="price-cat-id mono">{item.id}</span>
                <span class="price-cat-rates num">
                  {fmtUsdRate(item.in)} / {fmtUsdRate(item.cached)} / {fmtUsdRate(item.out)}
                </span>
              </button>
            </li>
          {/each}
        </ul>
        {#if catalogTotal > catalogResults.length}
          <span class="muted" style="font-size:11px;">
            Showing {catalogResults.length} of {catalogTotal.toLocaleString()} matches — type more to narrow
          </span>
        {/if}
      {:else if catalogQuery.trim()}
        <span class="muted" style="font-size:11.5px;">No catalog matches — enter custom USD/1M rates below.</span>
      {/if}
    </div>

    <div class="price-rate-grid">
      <div class="field">
        <label for="price-edit-in">Input (USD / 1M)</label>
        <input
          id="price-edit-in"
          name="in"
          type="text"
          inputmode="decimal"
          class="bench-input num"
          placeholder="0.20"
          required={!aliasKey}
          aria-invalid={fieldErrors.in ? 'true' : undefined}
          aria-describedby={fieldErrors.in ? 'price-err-in' : undefined}
          bind:value={inputRate}
          oninput={() => onRateInput('in')}
          onblur={() => validateFieldOnBlur('in')}
        />
        {#if fieldErrors.in}
          <span id="price-err-in" class="field-err">{fieldErrors.in}</span>
        {/if}
      </div>

      <div class="field">
        <label for="price-edit-cached">Cached (USD / 1M)</label>
        <input
          id="price-edit-cached"
          name="cached"
          type="text"
          inputmode="decimal"
          class="bench-input num"
          placeholder="Same as input"
          aria-invalid={fieldErrors.cached ? 'true' : undefined}
          aria-describedby={fieldErrors.cached ? 'price-err-cached' : undefined}
          bind:value={cachedRate}
          oninput={() => onRateInput('cached')}
          onblur={() => validateFieldOnBlur('cached')}
        />
        {#if fieldErrors.cached}
          <span id="price-err-cached" class="field-err">{fieldErrors.cached}</span>
        {/if}
      </div>

      <div class="field">
        <label for="price-edit-out">Output (USD / 1M)</label>
        <input
          id="price-edit-out"
          name="out"
          type="text"
          inputmode="decimal"
          class="bench-input num"
          placeholder="0.80"
          required={!aliasKey}
          aria-invalid={fieldErrors.out ? 'true' : undefined}
          aria-describedby={fieldErrors.out ? 'price-err-out' : undefined}
          bind:value={outputRate}
          oninput={() => onRateInput('out')}
          onblur={() => validateFieldOnBlur('out')}
        />
        {#if fieldErrors.out}
          <span id="price-err-out" class="field-err">{fieldErrors.out}</span>
        {/if}
      </div>
    </div>

    <div class="price-editor-foot">
      {#if row?.has_override}
        <button
          type="button"
          class="btn btn-sm"
          disabled={pState.saving}
          onclick={() => onResetMapping(row.model)}
        >
          Reset to auto
        </button>
      {/if}
      <span class="spacer"></span>
      <button type="button" class="btn btn-sm" onclick={cancelEdit}>Cancel</button>
      <button type="submit" class="btn btn-sm btn-primary" disabled={pState.saving}>
        {pState.saving ? 'Saving…' : 'Save mapping'}
      </button>
    </div>
  </form>
{/snippet}
