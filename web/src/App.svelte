<script>
  import { onMount } from 'svelte';
  import { fmtExact } from './lib/format.js';
  import Sidebar from './components/Sidebar.svelte';
  import Header from './components/Header.svelte';
  import HealthBanner from './components/HealthBanner.svelte';
  import LiveStrip from './components/LiveStrip.svelte';
  import OverviewView from './components/OverviewView.svelte';
  import TrendsView from './components/TrendsView.svelte';
  import ExploreView from './components/ExploreView.svelte';
  import LogsView from './components/LogsView.svelte';
  import CacheView from './components/CacheView.svelte';
  import CompareView from './components/CompareView.svelte';
  import BenchView from './components/bench/BenchView.svelte';
  import ReliabilityView from './components/ReliabilityView.svelte';
  import RequestDrawer from './components/RequestDrawer.svelte';
  import ShortcutsDialog from './components/ShortcutsDialog.svelte';
  import PricingDialog from './components/PricingDialog.svelte';
  import OnboardingCard from './components/OnboardingCard.svelte';

  let { store } = $props();

  let logsRef = $state(null);

  const RANGE_KEYS = { '1': '1h', '2': '24h', '3': '7d', '4': '30d', '5': '90d', '6': '1y', '7': 'all' };

  onMount(() => {
    const stopBg = store.startBackgroundServices();

    const onKeyDown = (e) => {
      if (e.ctrlKey || e.metaKey || e.altKey) return;
      if (document.querySelector('dialog[open]')) return;
      const tag = document.activeElement?.tagName || '';
      if (tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT') return;

      if (e.key === '?') {
        e.preventDefault();
        store.shortcutsOpen = !store.shortcutsOpen;
      } else if (e.key === '/') {
        e.preventDefault();
        if (store.view !== 'logs') store.openLogs('generations');
        requestAnimationFrame(() => logsRef?.focusSearch?.());
      } else if (e.key === 'f') {
        e.preventDefault();
        store.filtersOpen = !store.filtersOpen;
      } else if ((e.key === ' ' || e.key === 'p') && store.meta.live) {
        e.preventDefault();
        store.togglePause();
      } else if (e.key === 'r') {
        e.preventDefault();
        store.resetFilters();
      } else if (RANGE_KEYS[e.key]) {
        e.preventDefault();
        store.setRange(RANGE_KEYS[e.key]);
      }
    };

    window.addEventListener('keydown', onKeyDown);
    return () => {
      window.removeEventListener('keydown', onKeyDown);
      stopBg();
    };
  });

  const showLiveStrip = $derived(
    store.meta.live &&
      (store.view === 'overview' || (store.allRecords.length === 0 && (store.runtime?.active_models?.length || 0) > 0))
  );
</script>

<div class={['app-shell', { 'sb-collapsed': store.sidebarCollapsed }]}>
  <Sidebar {store} />

  <div class="content-wrap">
    <Header {store} />
    <HealthBanner {store} />
    {#if showLiveStrip}
      <LiveStrip {store} />
    {/if}

    <main id="main" class="main">
      {#if store.view === 'bench'}
        <BenchView {store} />
      {:else if store.allRecords.length === 0}
        <OnboardingCard {store} />
      {:else if store.view === 'overview'}
        <OverviewView {store} />
      {:else if store.view === 'trends'}
        <TrendsView {store} />
      {:else if store.view === 'explore'}
        <ExploreView {store} />
      {:else if store.view === 'logs' || store.view === 'sessions'}
        <LogsView bind:this={logsRef} {store} />
      {:else if store.view === 'cache'}
        <CacheView {store} />
      {:else if store.view === 'compare'}
        <CompareView {store} />
      {:else if store.view === 'reliability'}
        <ReliabilityView {store} />
      {/if}
    </main>

    <footer class="foot">
      <div class="foot-group">
        <span>{store.meta.tz}</span>
        {#if store.view !== 'bench'}
          <span>Reference prices: {store.meta.cost.snapshot_date || 'bundled'}</span>
          {#if store.meta.live}
            <button
              type="button"
              class="foot-action"
              disabled={store.pricingState.syncing || store.meta.demo}
              title={store.meta.demo ? 'Catalog sync is disabled in demo mode' : 'Download latest cloud reference prices'}
              onclick={() => store.syncPrices()}
            >
              {store.pricingState.syncing ? 'Updating…' : 'Update prices'}
            </button>
            <button
              type="button"
              class="foot-action"
              onclick={() => store.openPricing()}
            >
              {store.unmappedModels.length > 0
                ? `Map prices (${store.unmappedModels.length})`
                : 'Map prices'}
            </button>
          {/if}
        {/if}
      </div>
      {#if store.meta.skipped_lines > 0 || store.pricingState.statusMsg || (!store.pricingOpen && store.pricingState.error)}
        <div class="foot-group num">
          {#if !store.pricingOpen && store.pricingState.error}
            <span class="txt-err" role="alert">{store.pricingState.error}</span>
          {:else if store.pricingState.statusMsg}
            <span class="txt-ok" role="status">{store.pricingState.statusMsg}</span>
          {/if}
          {#if store.meta.skipped_lines > 0}
            <span class="txt-warn">{fmtExact(store.meta.skipped_lines)} skipped lines</span>
          {/if}
        </div>
      {/if}
    </footer>
  </div>

  <RequestDrawer {store} />
  <PricingDialog {store} />
  <ShortcutsDialog {store} />
  <div id="sr-status" class="sr-only" role="status" aria-live="polite">{store.srAnnouncement}</div>
</div>
