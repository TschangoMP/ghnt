<script>
  import { fmtGb } from '../../lib/benchExport.js';
  import EntityIcon from '../EntityIcon.svelte';

  let { store } = $props();

  const st = $derived(store.bench.status);

  const pct = $derived.by(() => {
    if (!st.step_total) return 8;
    const base = Math.max(0, st.step_index - 1) / st.step_total;
    const repFrac = st.reps_total > 0 ? Math.min(1, st.rep / st.reps_total) / st.step_total : 0;
    return Math.min(100, Math.max(6, Math.round((base + repFrac * 0.7) * 100)));
  });

  const phaseMeta = $derived.by(() => {
    switch (st.phase) {
      case 'prefill':
        return { label: 'Prefill', cls: 'phase-read' };
      case 'thinking':
        return { label: 'Thinking', cls: 'phase-think' };
      case 'generating':
        return { label: 'Generating', cls: 'phase-gen' };
      case 'warmup':
        return { label: 'Warmup', cls: '' };
      case 'calibrating':
        return { label: 'Calibrating', cls: '' };
      case 'saving':
        return { label: 'Saving', cls: '' };
      case 'cancelling':
        return { label: 'Cancelling', cls: 'warn' };
      default:
        return { label: st.phase || 'Running', cls: '' };
    }
  });
</script>

{#if st.running}
  <section class="bench-prog" aria-label="Active benchmark progress" aria-live="polite">
    <div class="bench-prog-id">
      <EntityIcon kind="model" name={st.model || ''} customIcons={store.meta.custom_icons} size={22} />
      <span class="bench-prog-model">{st.model || 'Benchmark'}</span>
      {#if phaseMeta.cls}
        <span class="pill {phaseMeta.cls}">{phaseMeta.label}</span>
      {:else}
        <span class="muted" style="font-size:12px;">{phaseMeta.label}</span>
      {/if}
    </div>

    <div class="bench-prog-bar-wrap">
      <div class="bench-prog-track" role="progressbar" aria-valuenow={pct} aria-valuemin={0} aria-valuemax={100}>
        <span class="bench-prog-fill" style:width="{pct}%"></span>
      </div>
      <span class="bench-prog-step num">
        {#if st.step_total > 0 && st.step_index > 0}
          {st.step_index}/{st.step_total} {st.point_label}
          {#if st.reps_total > 1}
            <span class="muted">rep {st.rep}/{st.reps_total}</span>
          {/if}
        {:else}
          {st.point_label || 'Preparing'}
        {/if}
      </span>
    </div>

    <div class="bench-prog-metrics num">
      {#if st.live_tps != null}
        <span class="txt-gen" style="font-weight:600;">{st.live_tps.toFixed(1)} t/s</span>
      {/if}
      {#if st.peak_vram_bytes != null}
        <span class="muted">{fmtGb(st.peak_vram_bytes)}</span>
      {/if}
      {#if st.gpu_temp_c != null}
        <span class="muted">{st.gpu_temp_c}°C</span>
      {/if}
      <button
        type="button"
        class="btn btn-sm"
        disabled={st.cancelling}
        onclick={() => store.bench.cancelRun()}
      >
        {st.cancelling ? 'Cancelling' : 'Cancel'}
      </button>
    </div>
  </section>
{/if}
