<script>
  import { engineDisplayName, fmtTps } from '../../lib/benchExport.js';

  let { store } = $props();

  const MAX_BYTES = 2 * 1024 * 1024;
  const bench = $derived(store.bench);

  let dialogEl = $state(null);
  let fileInputEl = $state(null);
  let jsonText = $state('');
  let fileName = $state('');
  let dragging = $state(false);
  let busy = $state(false);
  let errMsg = $state('');
  let result = $state(null);

  $effect(() => {
    const dlg = dialogEl;
    if (!dlg) return;
    if (bench.importModalOpen && !dlg.open) {
      jsonText = '';
      fileName = '';
      errMsg = '';
      result = null;
      busy = false;
      dlg.showModal();
    } else if (!bench.importModalOpen && dlg.open) {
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
    if (bench.importModalOpen) bench.closeImportModal();
  }

  async function readFile(file) {
    if (!file) return;
    errMsg = '';
    result = null;
    if (file.size > MAX_BYTES) {
      errMsg = 'File exceeds 2 MiB import limit.';
      return;
    }
    try {
      jsonText = await file.text();
      fileName = file.name || 'upload.json';
    } catch {
      errMsg = 'Could not read selected file.';
    }
  }

  function onFileChange(e) {
    const f = e.currentTarget?.files?.[0];
    if (f) readFile(f);
  }

  function onDrop(e) {
    e.preventDefault();
    dragging = false;
    const f = e.dataTransfer?.files?.[0];
    if (f) readFile(f);
  }

  async function onSubmit(e) {
    e.preventDefault();
    const raw = jsonText.trim();
    if (!raw) {
      errMsg = 'Paste or drop a ghnt_bench_v1 or llama-bench -o json file.';
      return;
    }
    if (new Blob([raw]).size > MAX_BYTES) {
      errMsg = 'Import payload exceeds 2 MiB limit.';
      return;
    }
    busy = true;
    errMsg = '';
    const res = await bench.importRuns(raw);
    busy = false;
    if (!res.ok) {
      errMsg = res.error || 'Import failed.';
      return;
    }
    result = res;
  }

  async function onCompareWithBest() {
    const first = result?.imported?.[0];
    if (!first) return;
    bench.closeImportModal();
    await bench.compareWithBestLocal(first);
  }

  function onInspectFirst() {
    const first = result?.imported?.[0];
    if (!first) return;
    bench.closeImportModal();
    bench.setIncludeImported(true);
    bench.setHardware('all');
    bench.openRunDrawer(first.id);
  }
</script>

<dialog
  bind:this={dialogEl}
  class="modal-box"
  closedby="any"
  aria-labelledby="import-bench-title"
  onclose={handleClose}
>
  <div class="dlg-hdr">
    <h1 class="dlg-title" id="import-bench-title">Import benchmark JSON</h1>
    <form method="dialog">
      <button type="submit" class="btn btn-sm">Close</button>
    </form>
  </div>

  {#if result}
    <div class="dlg-body">
      <div class="kv-grid">
        <div class="kv-item">
          <span class="kv-k">Imported</span>
          <span class="kv-v num txt-gen">{result.imported.length}</span>
        </div>
        <div class="kv-item">
          <span class="kv-k">Duplicates skipped</span>
          <span class="kv-v num">{result.skipped_duplicates}</span>
        </div>
      </div>

      {#if result.imported.length > 0}
        <div class="bench-imp-list">
          {#each result.imported.slice(0, 6) as run (run.id)}
            <div class="kv-item">
              <span class="kv-k">
                <span>{run.model}</span>
                <span>{engineDisplayName(run.engine)}</span>
              </span>
              <span class="kv-v num">
                {run.tg_tps != null ? `${fmtTps(run.tg_tps)} t/s decode` : '—'}
                {#if run.hardware_label}
                  <span class="muted" style="font-weight:450;"> — {run.hardware_label}</span>
                {/if}
              </span>
            </div>
          {/each}
        </div>
      {:else}
        <div class="muted" style="font-size:12.5px;">
          Every run in this JSON file is already in your local database.
        </div>
      {/if}
    </div>

    <div class="dlg-foot">
      <button type="button" class="btn" onclick={() => bench.closeImportModal()}>Done</button>
      {#if result.imported.length > 0}
        <button type="button" class="btn" onclick={onInspectFirst}>View run</button>
        <button type="button" class="btn btn-primary" onclick={onCompareWithBest}>
          Compare with my best ›
        </button>
      {/if}
    </div>
  {:else}
    <form class="bench-form" onsubmit={onSubmit}>
      <div class="dlg-body">
        {#if errMsg}
          <div class="banner err" role="alert">
            <span class="banner-body">{errMsg}</span>
          </div>
        {/if}

        <!-- svelte-ignore a11y_no_static_element_interactions -->
        <div
          class={['bench-dropzone', { 'is-drag': dragging }]}
          ondragover={(e) => { e.preventDefault(); dragging = true; }}
          ondragleave={() => { dragging = false; }}
          ondrop={onDrop}
        >
          <input
            bind:this={fileInputEl}
            type="file"
            accept=".json,application/json"
            class="sr-only"
            onchange={onFileChange}
          />
          <button type="button" class="btn btn-sm" onclick={() => fileInputEl?.click()}>
            Choose JSON file
          </button>
          <span class="muted" style="font-size:12px;">
            {fileName ? fileName : 'or drop a ghnt_bench_v1 / llama-bench -o json file (max 2 MiB)'}
          </span>
        </div>

        <div class="field">
          <label for="bench-import-json">JSON payload</label>
          <textarea
            id="bench-import-json"
            class="bench-textarea mono"
            rows="7"
            placeholder={'{"schema_version":"ghnt_bench_v1", ...} or llama-bench -o json array'}
            bind:value={jsonText}
          ></textarea>
        </div>

        <div class="muted" style="font-size:12px;">
          Hostnames, IPs, paths, and prompt keys are stripped on import. Duplicate runs are skipped automatically.
        </div>
      </div>

      <div class="dlg-foot">
        <button type="button" class="btn" onclick={() => bench.closeImportModal()}>Cancel</button>
        <button type="submit" class="btn btn-primary" disabled={busy || !jsonText.trim()}>
          {busy ? 'Importing…' : 'Import JSON'}
        </button>
      </div>
    </form>
  {/if}
</dialog>
