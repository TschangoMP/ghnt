<script>
  let { store } = $props();
</script>

{#if store.healthDegraded || store.activeAlerts.length > 0}
  <div class="banner-stack" role="region" aria-label="Alerts">
    {#if store.healthDegraded}
      <div class="banner warn" role="status">
        <div class="banner-body">
          <span class="pill warn">Probe error</span>
          <span class="banner-title">{store.healthDegraded.msgs[0]}</span>
          {#if store.healthDegraded.msgs.length > 1}
            <span class="muted">+{store.healthDegraded.msgs.length - 1} more</span>
          {/if}
        </div>
        <button
          type="button"
          class="banner-dismiss"
          aria-label="Dismiss notice"
          onclick={() => store.dismissHealthBanner()}
        >×</button>
      </div>
    {/if}

    {#each store.activeAlerts as alert (alert.id)}
      <div class="banner {alert.severity}" role="status">
        <div class="banner-body">
          <span class="pill {alert.severity}">Alert</span>
          <span class="banner-title">{alert.title}</span>
          <span class="muted">{alert.detail}</span>
        </div>
        <button
          type="button"
          class="banner-dismiss"
          aria-label="Dismiss alert"
          onclick={() => store.dismissAlert(alert.id)}
        >×</button>
      </div>
    {/each}
  </div>
{/if}
