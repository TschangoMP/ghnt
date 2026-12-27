<script>
  import { onMount } from 'svelte';
  import BenchComparePanel from './BenchComparePanel.svelte';
  import BenchHistory from './BenchHistory.svelte';
  import BenchLeaderboard from './BenchLeaderboard.svelte';
  import BenchProgressStrip from './BenchProgressStrip.svelte';
  import BenchRunDrawer from './BenchRunDrawer.svelte';
  import ImportBenchDialog from './ImportBenchDialog.svelte';
  import RunBenchDialog from './RunBenchDialog.svelte';

  let { store } = $props();

  onMount(() => {
    store.bench.ensureLoaded();
  });
</script>

<div class="bench-view">
  <BenchProgressStrip {store} />
  <BenchComparePanel {store} />

  {#if store.bench.error}
    <div class="banner err" role="alert">
      <div class="banner-body">
        <span class="banner-title">Benchmark error</span>
        <span>{store.bench.error}</span>
      </div>
      <button
        type="button"
        class="banner-dismiss"
        aria-label="Dismiss error"
        onclick={() => { store.bench.error = ''; }}
      >
        ×
      </button>
    </div>
  {/if}

  {#if store.bench.tab === 'history'}
    <BenchHistory {store} />
  {:else}
    <BenchLeaderboard {store} />
  {/if}
</div>

<RunBenchDialog {store} />
<ImportBenchDialog {store} />
<BenchRunDrawer {store} />
