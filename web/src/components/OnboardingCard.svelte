<script>
  let { store } = $props();
</script>

<section class="onboarding" aria-labelledby="onboard-title">
  <div>
    <h2 class="panel-title" id="onboard-title" style="font-size:17px;">No telemetry recorded yet</h2>
    <p class="muted" style="margin:6px 0 0;font-size:13px;">
      Connect a source below. Only token counts, timings, and metadata are stored.
    </p>
  </div>

  <div class="onboard-grid">
    <article class="onboard-card">
      <strong>Scan local agent logs</strong>
      <span class="muted" style="font-size:12.5px;">Import Claude Code, OpenCode, Codex CLI, or Mistral Vibe sessions read-only.</span>
      <code class="onboard-cmd">ghnt scan &amp;&amp; ghnt serve</code>
    </article>

    <article class="onboard-card">
      <strong>Run local proxy</strong>
      <span class="muted" style="font-size:12.5px;">Route OpenAI-compatible traffic through <span class="mono">:8964/v1</span> for exact TTFT and first-answer timings.</span>
      <code class="onboard-cmd">ghnt serve --upstream http://127.0.0.1:11434</code>
    </article>

    <article class="onboard-card">
      <strong>Try demo data</strong>
      <span class="muted" style="font-size:12.5px;">Start with simulated multi-model traffic and GPU telemetry.</span>
      <code class="onboard-cmd">ghnt demo</code>
    </article>
  </div>
</section>
