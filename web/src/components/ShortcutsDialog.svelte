<script>
  let { store } = $props();

  let dialogEl = $state(null);

  $effect(() => {
    const dlg = dialogEl;
    if (!dlg) return;
    if (store.shortcutsOpen && !dlg.open) dlg.showModal();
    else if (!store.shortcutsOpen && dlg.open) dlg.close();
  });

  function handleClose() {
    if (dialogEl) dialogEl.returnValue = '';
    if (store.shortcutsOpen) store.shortcutsOpen = false;
  }
</script>

<dialog
  bind:this={dialogEl}
  class="modal-box"
  closedby="any"
  aria-labelledby="kbd-dlg-title"
  onclose={handleClose}
>
  <div class="dlg-hdr">
    <h1 class="dlg-title" id="kbd-dlg-title">Keyboard shortcuts</h1>
    <form method="dialog">
      <!-- svelte-ignore a11y_autofocus -->
      <button type="submit" class="btn btn-sm" autofocus>Close</button>
    </form>
  </div>
  <div class="dlg-body">
    <div class="kbd-grid">
      <kbd>Space</kbd><span>Pause or resume live updates (or <kbd>p</kbd>)</span>
      <kbd>1</kbd><span>Past hour</span>
      <kbd>2</kbd><span>Past 24 hours</span>
      <kbd>3</kbd><span>Past 7 days</span>
      <kbd>4</kbd><span>Past 30 days</span>
      <kbd>5</kbd><span>Past 90 days</span>
      <kbd>6</kbd><span>Past year</span>
      <kbd>7</kbd><span>All time</span>
      <kbd>f</kbd><span>Toggle filters</span>
      <kbd>/</kbd><span>Search logs</span>
      <kbd>r</kbd><span>Reset filters</span>
      <kbd>?</kbd><span>Keyboard shortcuts</span>
      <kbd>Esc</kbd><span>Close drawer or dialog</span>
    </div>
  </div>
</dialog>
