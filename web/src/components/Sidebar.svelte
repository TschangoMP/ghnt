<script>
  let { store } = $props();

  const isLogs = $derived(store.view === 'logs' || store.view === 'sessions');

  const NAV_GROUPS = [
    [
      { id: 'overview', label: 'Overview', icon: 'overview', active: () => store.view === 'overview', go: () => store.setView('overview') },
      { id: 'trends', label: 'Trends', icon: 'trends', active: () => store.view === 'trends', go: () => store.setView('trends') },
      { id: 'explore', label: 'Explore', icon: 'explore', active: () => store.view === 'explore', go: () => store.setView('explore') },
    ],
    [
      { id: 'logs', label: 'Logs', icon: 'logs', active: () => isLogs, go: () => store.openLogs('generations') },
      { id: 'cache', label: 'Cache', icon: 'cache', active: () => store.view === 'cache', go: () => store.setView('cache') },
      { id: 'compare', label: 'Compare', icon: 'compare', active: () => store.view === 'compare', go: () => store.setView('compare') },
      { id: 'bench', label: 'Benchmarks', icon: 'bench', active: () => store.view === 'bench', go: () => store.setView('bench') },
      { id: 'reliability', label: 'Reliability', icon: 'reliability', active: () => store.view === 'reliability', go: () => store.setView('reliability') },
    ],
  ];
</script>

<aside class={['sidebar', { collapsed: store.sidebarCollapsed }]} aria-label="Primary navigation">
  <div class="sb-top">
    <button
      type="button"
      class="sb-brand"
      title="GHNT Overview"
      onclick={() => store.setView('overview')}
    >
      <svg class="brand-mark" viewBox="0 0 64 64" fill="none" role="img" aria-label="GHNT">
        <polygon points="20,3 44,3 42.5,6.5 21.5,6.5 6.5,21.5 6.5,42.5 3,44 3,20" fill="#9ed7ff" />
        <polygon points="44,3 61,20 57.5,21.5 42.5,6.5" fill="#63bfff" />
        <polygon points="61,20 61,44 44,61 20,61 21.5,57.5 42.5,57.5 57.5,42.5 57.5,21.5" fill="#0f3f92" />
        <polygon points="3,44 20,61 21.5,57.5 6.5,42.5" fill="#1c7ae4" />
        <polygon points="21.5,6.5 42.5,6.5 57.5,21.5 6.5,42.5 6.5,21.5" fill="#13233e" />
        <polygon points="57.5,21.5 57.5,42.5 42.5,57.5 21.5,57.5 6.5,42.5" fill="#0c172b" />
        <polygon points="32,14.84 32,23.42 23.42,32 14.84,32" fill="#dff3ff" />
        <polygon points="32,14.84 49.16,32 40.58,32 32,23.42" fill="#63bfff" />
        <polygon points="14.84,32 23.42,32 32,40.58 32,49.16" fill="#1c7ae4" />
        <polygon points="49.16,32 32,49.16 32,40.58 40.58,32" fill="#0f3f92" />
        <polygon points="32,23.42 40.58,32 23.42,32" fill="#9ed7ff" />
        <polygon points="23.42,32 40.58,32 32,40.58" fill="#389eff" />
      </svg>
      {#if !store.sidebarCollapsed}
        <span class="sb-brand-txt">
          <span class="brand-name">GHNT</span>
          {#if store.meta.demo}
            <span class="pill warn" title="Simulated demo traffic">Demo</span>
          {/if}
        </span>
      {/if}
    </button>

    <button
      type="button"
      class="sb-collapse-btn"
      title={store.sidebarCollapsed ? 'Expand sidebar' : 'Collapse sidebar'}
      aria-label={store.sidebarCollapsed ? 'Expand sidebar' : 'Collapse sidebar'}
      onclick={() => { store.sidebarCollapsed = !store.sidebarCollapsed; }}
    >
      <svg viewBox="0 0 16 16" width="14" height="14" fill="none" stroke="currentColor" stroke-width="1.6" aria-hidden="true">
        {#if store.sidebarCollapsed}
          <path d="M6 3l5 5-5 5" />
        {:else}
          <path d="M10 3L5 8l5 5" />
        {/if}
      </svg>
    </button>
  </div>

  <nav class="sb-nav">
    {#each NAV_GROUPS as group, gIdx (gIdx)}
      <div class="sb-group">
        {#each group as item (item.id)}
          <button
            type="button"
            class={['sb-item', { active: item.active() }]}
            aria-current={item.active() ? 'page' : undefined}
            title={item.label}
            onclick={item.go}
          >
            <svg class="sb-ico" viewBox="0 0 64 64" width="18" height="18" fill="none" aria-hidden="true">
              {#if item.icon === 'overview'}
                <polygon points="13,33 19,39 13,41 7,39" fill="#c4e8ff" />
                <polygon points="7,39 13,41 13,56 7,56" fill="#9ed7ff" />
                <polygon points="13,41 19,39 19,56 13,56" fill="#1c7ae4" />
                <polygon points="32,21 39,28 32,30 25,28" fill="#c4e8ff" />
                <polygon points="25,28 32,30 32,56 25,56" fill="#63bfff" />
                <polygon points="32,30 39,28 39,56 32,56" fill="#1358be" />
                <polygon points="51,8 57,15 51,18 45,15" fill="#c4e8ff" />
                <polygon points="45,15 51,18 51,56 45,56" fill="#9ed7ff" />
                <polygon points="51,18 57,15 57,56 51,56" fill="#0f3f92" />
              {:else if item.icon === 'trends'}
                <polygon points="6,47 25,24 34,33 45,20 49,24 34,41 25,32 10,52" fill="#c4e8ff" />
                <polygon points="10,52 25,32 34,41 49,24 53,28 34,49 25,40 14,56" fill="#1c7ae4" />
                <polygon points="34,10 58,10 48,20 39,20" fill="#9ed7ff" />
                <polygon points="58,10 58,34 48,29 48,20" fill="#1358be" />
                <polygon points="39,20 48,20 48,29" fill="#389eff" />
              {:else if item.icon === 'explore'}
                <polygon points="18,6 34,6 31,14 21,14 14,21 14,31 6,34 6,18" fill="#c4e8ff" />
                <polygon points="34,6 46,18 38,21 31,14" fill="#63bfff" />
                <polygon points="46,18 46,34 34,46 18,46 21,38 31,38 38,31 38,21" fill="#1358be" />
                <polygon points="6,34 18,46 21,38 14,31" fill="#1c7ae4" />
                <polygon points="20,19 28,19 20,27" fill="#9ed7ff" />
                <polygon points="28,19 33,24 24,33 20,27" fill="#389eff" />
                <polygon points="43,37 59,53 55,55 40,40" fill="#c4e8ff" />
                <polygon points="40,40 55,55 53,59 37,43" fill="#0f3f92" />
              {:else if item.icon === 'logs'}
                <polygon points="10,10 58,10 54,15.5 6,15.5" fill="#c4e8ff" />
                <polygon points="6,15.5 54,15.5 50,21 6,21" fill="#389eff" />
                <polygon points="10,27 46,27 42,32.5 6,32.5" fill="#9ed7ff" />
                <polygon points="6,32.5 42,32.5 38,38 6,38" fill="#1c7ae4" />
                <polygon points="10,44 32,44 28,49.5 6,49.5" fill="#63bfff" />
                <polygon points="6,49.5 28,49.5 24,55 6,55" fill="#1358be" />
                <polygon points="48,42 56,49.5 48,49.5" fill="#c4e8ff" />
                <polygon points="48,42 48,49.5 40,49.5" fill="#9ed7ff" />
                <polygon points="40,49.5 48,49.5 48,57" fill="#1c7ae4" />
                <polygon points="48,49.5 56,49.5 48,57" fill="#0f3f92" />
              {:else if item.icon === 'cache'}
                <polygon points="32,7 32,27 8,17" fill="#c4e8ff" />
                <polygon points="32,7 56,17 32,27" fill="#9ed7ff" />
                <polygon points="8,17 32,27 32,34 8,24" fill="#389eff" />
                <polygon points="32,27 56,17 56,24 32,34" fill="#1358be" />
                <polygon points="8,30 32,40 32,46 8,36" fill="#63bfff" />
                <polygon points="32,40 56,30 56,36 32,46" fill="#1c7ae4" />
                <polygon points="8,42 32,52 32,58 8,48" fill="#1c7ae4" />
                <polygon points="32,52 56,42 56,48 32,58" fill="#0f3f92" />
              {:else if item.icon === 'compare'}
                <polygon points="14,9 26,9 26,22 16,22 6,18" fill="#c4e8ff" />
                <polygon points="6,18 16,22 16,42 6,46" fill="#9ed7ff" />
                <polygon points="16,22 26,22 26,42 16,42" fill="#63bfff" />
                <polygon points="6,46 16,42 26,42 26,55 14,55" fill="#1c7ae4" />
                <polygon points="38,9 50,9 58,18 48,22 38,22" fill="#63bfff" />
                <polygon points="38,22 48,22 48,42 38,42" fill="#1c7ae4" />
                <polygon points="48,22 58,18 58,46 48,42" fill="#1358be" />
                <polygon points="38,42 48,42 58,46 50,55 38,55" fill="#0f3f92" />
                <polygon points="32,23 36,32 32,32" fill="#c4e8ff" />
                <polygon points="32,23 32,32 28,32" fill="#9ed7ff" />
                <polygon points="28,32 32,32 32,41" fill="#389eff" />
                <polygon points="32,32 36,32 32,41" fill="#1358be" />
              {:else if item.icon === 'bench'}
                <polygon points="25,5 39,5 39,10 25,10" fill="#c4e8ff" />
                <polygon points="32,5 39,5 39,10 32,10" fill="#63bfff" />
                <polygon points="29,10 35,10 35,14 29,14" fill="#1c7ae4" />
                <polygon points="23,14 41,14 37,22 27,22 18,31 18,41 10,45 10,27" fill="#c4e8ff" />
                <polygon points="41,14 54,27 46,31 37,22" fill="#63bfff" />
                <polygon points="54,27 54,45 41,58 23,58 27,50 37,50 46,41 46,31" fill="#1358be" />
                <polygon points="10,45 23,58 27,50 18,41" fill="#1c7ae4" />
                <polygon points="30,34 42,24 43,25 34,38" fill="#c4e8ff" />
                <polygon points="34,38 43,25 44,26 35,39" fill="#389eff" />
                <polygon points="32,31 37,36 27,36" fill="#9ed7ff" />
                <polygon points="27,36 37,36 32,41" fill="#0f3f92" />
              {:else}
                <polygon points="18,7 32,7 32,19 21,30 9,30 9,16" fill="#c4e8ff" />
                <polygon points="32,7 46,7 55,16 55,30 43,30 32,19" fill="#63bfff" />
                <polygon points="9,30 21,30 32,42 32,58 14,43" fill="#1c7ae4" />
                <polygon points="43,30 55,30 50,43 32,58 32,42" fill="#0f3f92" />
                <polygon points="32,19 43,30 21,30" fill="#9ed7ff" />
                <polygon points="21,30 43,30 32,42" fill="#389eff" />
              {/if}
            </svg>
            {#if !store.sidebarCollapsed}
              <span class="sb-lbl">{item.label}</span>
              {#if item.id === 'bench' && store.bench.status.running}
                <span class="view-count is-running" title="Benchmark running">
                  {store.bench.status.step_total > 0 && store.bench.status.step_index > 0
                    ? `${store.bench.status.step_index}/${store.bench.status.step_total}`
                    : 'Run'}
                </span>
              {:else if item.id === 'reliability' && store.reliabilityIssueCount > 0}
                <span class="view-count has-issue" title="{store.reliabilityIssueCount} issues in window">{store.reliabilityIssueCount}</span>
              {/if}
            {/if}
          </button>
        {/each}
      </div>
    {/each}
  </nav>

  {#if !store.sidebarCollapsed}
    <div class="sb-foot">
      {#if store.meta.proxy_url}
        <div class="sb-foot-proxy mono" title="Proxy endpoint">{store.meta.proxy_url}</div>
      {/if}
      {#if store.meta.live}
        <button
          type="button"
          class="sb-item"
          onclick={() => store.openPricing()}
        >
          <svg class="sb-ico" viewBox="0 0 18 18" width="16" height="16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <path d="M9.5 2.5H4.8a1.3 1.3 0 0 0-1.3 1.3v4.7c0 .35.14.68.38.92l5.2 5.2a1.3 1.3 0 0 0 1.84 0l3.7-3.7a1.3 1.3 0 0 0 0-1.84l-5.2-5.2a1.3 1.3 0 0 0-.92-.38Z" />
            <circle cx="6.5" cy="6.5" r="1" fill="currentColor" stroke="none" />
          </svg>
          <span class="sb-lbl">Prices</span>
          {#if store.unmappedModels.length > 0}
            <span class="view-count has-issue" title="{store.unmappedModels.length} unmapped {store.unmappedModels.length === 1 ? 'model' : 'models'}">
              {store.unmappedModels.length}
            </span>
          {/if}
        </button>
      {/if}
      <button
        type="button"
        class="sb-item"
        onclick={() => { store.shortcutsOpen = true; }}
      >
        <kbd style="font-size:10px;min-width:18px;">?</kbd>
        <span class="sb-lbl">Shortcuts</span>
      </button>
    </div>
  {/if}
</aside>
