<script>
  import { resolveIcon } from '../lib/icons.js';

  let {
    kind = 'model',
    name = '',
    customIcons = null,
    size = 22,
  } = $props();

  const resolved = $derived(resolveIcon(kind, name, customIcons));
  const glyphSize = $derived(Math.max(11, Math.round(size * 0.62)));
</script>

<span
  class="entity-icon"
  style:width="{size}px"
  style:height="{size}px"
  style:--ei-accent={resolved.accent}
  aria-hidden="true"
>
  {#if resolved.type === 'custom'}
    <img class="entity-img" src={resolved.src} alt="" width={size - 4} height={size - 4} />
  {:else}
    <svg
      viewBox="0 0 24 24"
      width={glyphSize}
      height={glyphSize}
      fill="none"
      stroke="currentColor"
      stroke-width="2"
      stroke-linecap="round"
      stroke-linejoin="round"
    >
      {#if kind === 'model'}
        {#if resolved.family === 'mistral'}
          <!-- Layered staggered bars (warm geometric wind-stair emblem) -->
          <path d="M4 7h6M14 7h6M4 12h16M7 17h10" stroke-width="2.4" />
        {:else if resolved.family === 'qwen'}
          <!-- Faceted hex prism -->
          <polygon points="12,3 20,7.5 20,16.5 12,21 4,16.5 4,7.5" fill="currentColor" fill-opacity="0.16" />
          <path d="M12 3v9m0 0l8 4.5M12 12L4 16.5" stroke-width="1.6" />
        {:else if resolved.family === 'llama'}
          <!-- Twin-peak geometric arch -->
          <path d="M4 17V9a4 4 0 0 1 8 0v8m0-8a4 4 0 0 1 8 0v8" stroke-width="2.2" />
          <circle cx="8" cy="11" r="1.1" fill="currentColor" stroke="none" />
          <circle cx="16" cy="11" r="1.1" fill="currentColor" stroke="none" />
        {:else if resolved.family === 'deepseek'}
          <!-- Concentric sonar wave arcs -->
          <circle cx="7" cy="17" r="2.2" fill="currentColor" stroke="none" />
          <path d="M7 11a6 6 0 0 1 6 6M7 6a11 11 0 0 1 11 11" stroke-width="2.1" />
        {:else if resolved.family === 'gemma'}
          <!-- Four-point precision diamond star -->
          <path d="M12 2.5L14.8 9.2L21.5 12L14.8 14.8L12 21.5L9.2 14.8L2.5 12L9.2 9.2Z" fill="currentColor" fill-opacity="0.22" stroke-width="1.8" />
        {:else if resolved.family === 'claude'}
          <!-- 6-ray sunburst aperture -->
          <path d="M12 3v18M4.2 7.5l15.6 9M19.8 7.5l-15.6 9" stroke-width="2.1" />
          <circle cx="12" cy="12" r="2.2" fill="var(--surface)" stroke="currentColor" stroke-width="1.6" />
        {:else if resolved.family === 'openai'}
          <!-- Interlocking geometric hexagon ring -->
          <polygon points="12,3.5 19.4,7.7 19.4,16.3 12,20.5 4.6,16.3 4.6,7.7" stroke-width="1.8" />
          <polygon points="12,7.5 15.8,9.8 15.8,14.2 12,16.5 8.2,14.2 8.2,9.8" fill="currentColor" fill-opacity="0.25" stroke-width="1.4" />
        {:else if resolved.family === 'nemotron'}
          <!-- Split optical prism triangle -->
          <polygon points="12,3.5 21,19 3,19" fill="currentColor" fill-opacity="0.16" stroke-width="1.9" />
          <path d="M12 9.5L16.5 17H7.5Z" fill="currentColor" stroke="none" />
        {:else if resolved.family === 'kimi'}
          <!-- Crescent eclipse + orbital node -->
          <path d="M18 14.5A6.5 6.5 0 1 1 9.5 6a5 5 0 0 0 8.5 8.5Z" fill="currentColor" fill-opacity="0.24" stroke-width="1.9" />
          <circle cx="18" cy="6.5" r="1.8" fill="currentColor" stroke="none" />
        {:else if resolved.family === 'phi'}
          <!-- Precision Phi / vertical axis ring -->
          <circle cx="12" cy="12" r="6" stroke-width="2" />
          <path d="M12 3v18" stroke-width="2.1" />
        {:else if resolved.family === 'prism'}
          <!-- Double diamond crystal -->
          <polygon points="12,3 20,12 12,21 4,12" fill="currentColor" fill-opacity="0.18" />
          <path d="M4 12h16" stroke-width="1.6" />
        {:else}
          <!-- Generic faceted crystal octagon -->
          <polygon points="8.5,3.5 15.5,3.5 20.5,8.5 20.5,15.5 15.5,20.5 8.5,20.5 3.5,15.5 3.5,8.5" fill="currentColor" fill-opacity="0.14" stroke-width="1.8" />
          <polygon points="12,8 16,12 12,16 8,12" fill="currentColor" stroke="none" />
        {/if}

      {:else if kind === 'harness'}
        {#if resolved.family === 'vibe'}
          <!-- Waveform pulse -->
          <path d="M3 12h3.5l2.5-6.5 3.5 13 3-8.5 2 2H21" stroke-width="2.1" />
        {:else if resolved.family === 'opencode'}
          <!-- Terminal prompt >_ -->
          <path d="M5 7.5L10.5 12L5 16.5M12.5 16.5h6.5" stroke-width="2.2" />
        {:else if resolved.family === 'hermes'}
          <!-- Speed wing chevron -->
          <path d="M13 3L4.5 13.5h6.5L9.5 21L19.5 10.5h-6.5Z" fill="currentColor" fill-opacity="0.22" stroke-width="1.8" />
        {:else if resolved.family === 'claude'}
          <!-- Command sunburst spark -->
          <path d="M12 3.5v17M4.5 8l15 8M19.5 8l-15 8" stroke-width="2" />
        {:else if resolved.family === 'codex'}
          <!-- Code braces { } -->
          <path d="M9 4.5C6.5 4.5 6.5 7 6.5 9.5C6.5 11 5 12 4 12c1 0 2.5 1 2.5 2.5C6.5 17 6.5 19.5 9 19.5M15 4.5c2.5 0 2.5 2.5 2.5 5 0 1.5 1.5 2.5 2.5 2.5-1 0-2.5 1-2.5 2.5 0 2.5 0 5-2.5 5" stroke-width="2" />
        {:else if resolved.family === 'pi'}
          <!-- Geometric pi -->
          <path d="M4.5 7.5h15M8.5 7.5V18M15.5 7.5v8.5a2 2 0 0 0 2 2" stroke-width="2.2" />
        {:else if resolved.family === 'cursor'}
          <!-- Precision angled cursor -->
          <path d="M5.5 4L19 10.5l-6.2 2.2L10.5 19Z" fill="currentColor" fill-opacity="0.24" stroke-width="1.9" />
        {:else if resolved.family === 'cline'}
          <!-- Split IDE pane -->
          <rect x="3.5" y="4.5" width="17" height="15" rx="2" stroke-width="1.9" />
          <path d="M10 4.5v15" stroke-width="1.8" />
        {:else if resolved.family === 'aider'}
          <!-- Git branch merge -->
          <circle cx="7" cy="6.5" r="2.2" /><circle cx="7" cy="17.5" r="2.2" /><circle cx="17" cy="12" r="2.2" />
          <path d="M7 8.7v6.6M9.2 7.2C12 8 14.5 9.5 15.2 10.7" stroke-width="1.9" />
        {:else if resolved.family === 'eval'}
          <!-- Benchmark check gauge -->
          <path d="M4.5 13l4.5 4.5L19.5 7" stroke-width="2.3" />
        {:else if resolved.family === 'batch'}
          <!-- Stacked queue bars -->
          <path d="M4.5 7h15M4.5 12h15M4.5 17h10" stroke-width="2.1" />
        {:else if resolved.family === 'proxy'}
          <!-- Bidirectional bridge -->
          <path d="M4 9h14l-3.5-3.5M20 15H6l3.5 3.5" stroke-width="2" />
        {:else}
          <!-- Generic agent cube -->
          <rect x="4.5" y="5" width="15" height="14" rx="2.5" fill="currentColor" fill-opacity="0.14" stroke-width="1.9" />
          <path d="M8.5 10l2.5 2-2.5 2M13 14h3" stroke-width="1.8" />
        {/if}

      {:else}
        <!-- Engines -->
        {#if resolved.family === 'basalt'}
          <!-- Stacked crystalline slabs -->
          <polygon points="12,3.5 20.5,8.5 12,13.5 3.5,8.5" fill="currentColor" fill-opacity="0.24" stroke-width="1.8" />
          <path d="M3.5 13.5L12 18.5l8.5-5M3.5 17L12 22l8.5-5" stroke-width="1.7" />
        {:else if resolved.family === 'ollama'}
          <!-- Minimal capsule runner -->
          <rect x="6" y="4" width="12" height="16" rx="6" fill="currentColor" fill-opacity="0.16" stroke-width="2" />
          <circle cx="9.8" cy="10.5" r="1.2" fill="currentColor" stroke="none" />
          <circle cx="14.2" cy="10.5" r="1.2" fill="currentColor" stroke="none" />
        {:else if resolved.family === 'vllm'}
          <!-- High-velocity double chevron -->
          <path d="M4.5 6.5L11 12l-6.5 5.5M12.5 6.5L19 12l-6.5 5.5" stroke-width="2.3" />
        {:else if resolved.family === 'sglang'}
          <!-- Radix-tree nodes -->
          <circle cx="12" cy="5.5" r="2.2" /><circle cx="6.5" cy="17.5" r="2.2" /><circle cx="17.5" cy="17.5" r="2.2" />
          <path d="M11 7.6L7.5 15.4M13 7.6l3.5 7.8" stroke-width="1.8" />
        {:else if resolved.family === 'mlx'}
          <!-- Unified silicon die grid -->
          <rect x="6" y="6" width="12" height="12" rx="2" fill="currentColor" fill-opacity="0.2" stroke-width="1.9" />
          <path d="M9 3v3M15 3v3M9 18v3M15 18v3M3 9h3M3 15h3M18 9h3M18 15h3" stroke-width="1.7" />
        {:else}
          <!-- Generic tensor engine chip -->
          <rect x="5" y="5" width="14" height="14" rx="2.5" fill="currentColor" fill-opacity="0.16" stroke-width="1.9" />
          <circle cx="12" cy="12" r="2.5" fill="currentColor" stroke="none" />
        {/if}
      {/if}
    </svg>
  {/if}
</span>
