// 100% original MIT-licensed geometric family emblems for models, coding harnesses, and engines,
// plus resolution for user-local custom SVG/PNG/WebP overrides from `~/.config/ghnt/icons/`.

export function normalizeSlug(raw) {
  return String(raw || '')
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9._-]+/g, '-')
    .replace(/^-+|-+$/g, '');
}

export function inferModelFamily(name) {
  const s = String(name || '').toLowerCase();
  if (/mistral|ministral|devstral|codestral|mixtral|pixtral|nemo(?!tron)/.test(s)) return 'mistral';
  if (/qwen|qwq/.test(s)) return 'qwen';
  if (/llama|codellama/.test(s)) return 'llama';
  if (/deepseek/.test(s)) return 'deepseek';
  if (/gemma|gemini/.test(s)) return 'gemma';
  if (/claude|sonnet|opus|haiku/.test(s)) return 'claude';
  if (/gpt|codex|^o[134](-|$)|openai/.test(s)) return 'openai';
  if (/nemotron|nvidia/.test(s)) return 'nemotron';
  if (/kimi|moonshot/.test(s)) return 'kimi';
  if (/phi[-_ ]?[234]|microsoft/.test(s)) return 'phi';
  if (/glm|chatglm|minimax|yi-|command-r|cohere/.test(s)) return 'prism';
  return 'generic';
}

export function inferHarnessFamily(name) {
  const s = String(name || '').toLowerCase();
  if (s.includes('vibe')) return 'vibe';
  if (s.includes('opencode')) return 'opencode';
  if (s.includes('hermes')) return 'hermes';
  if (s.includes('claude')) return 'claude';
  if (s.includes('codex')) return 'codex';
  if (s === 'pi' || s.startsWith('pi-') || s.startsWith('pi/')) return 'pi';
  if (s.includes('cursor')) return 'cursor';
  if (s.includes('cline') || s.includes('roo')) return 'cline';
  if (s.includes('aider')) return 'aider';
  if (s.includes('eval') || s.includes('bench') || s.includes('gate')) return 'eval';
  if (s.includes('batch') || s.includes('worker') || s.includes('load')) return 'batch';
  if (s.includes('proxy') || s.includes('gateway')) return 'proxy';
  return 'generic';
}

export function inferEngineFamily(name) {
  const s = String(name || '').toLowerCase();
  if (s.includes('basalt') || s.includes('strata')) return 'basalt';
  if (s.includes('ollama')) return 'ollama';
  if (s.includes('vllm')) return 'vllm';
  if (s.includes('sglang')) return 'sglang';
  // ik_llama must be checked before plain "llama" so the fork keeps its identity.
  if (s.includes('ik_llama') || s.includes('ik-llama')) return 'ik_llama';
  if (s.includes('llama')) return 'llamacpp';
  if (s.includes('lmstudio') || s.includes('lm-studio')) return 'lmstudio';
  if (s.includes('mlx')) return 'mlx';
  if (s.includes('kobold')) return 'koboldcpp';
  if (s.includes('tabby') || s.includes('exllama')) return 'tabbyapi';
  if (s.includes('ktransformer')) return 'ktransformers';
  if (s.includes('openrouter') || s.includes('cloud')) return 'cloud';
  return 'generic';
}

// Distinct OKLCH/hex family accent tones (harmonized with C3 Sapphire Die dark & light surfaces)
export const FAMILY_ACCENTS = {
  // Models
  mistral: '#f59e0b',
  qwen: '#a78bfa',
  llama: '#38a0ff',
  deepseek: '#38bdf8',
  gemma: '#22d3ee',
  claude: '#fb923c',
  openai: '#34d399',
  nemotron: '#a3e635',
  kimi: '#818cf8',
  phi: '#60a5fa',
  prism: '#e879f9',
  // Harnesses
  vibe: '#f59e0b',
  opencode: '#45a8ff',
  hermes: '#34d399',
  codex: '#2dd4bf',
  pi: '#c084fc',
  cursor: '#38bdf8',
  cline: '#818cf8',
  aider: '#4ade80',
  eval: '#fbbf24',
  batch: '#94a3b8',
  proxy: '#22d3ee',
  // Engines
  basalt: '#38a0ff',
  ollama: 'light-dark(#334155, #e2e8f0)',
  vllm: '#a78bfa',
  sglang: '#2dd4bf',
  llamacpp: '#60a5fa',
  lmstudio: '#818cf8',
  mlx: '#34d399',
  ik_llama: '#7dd3fc',
  koboldcpp: '#fb923c',
  tabbyapi: '#f0abfc',
  ktransformers: '#a3e635',
  cloud: '#f472b6',
  generic: '#64748b',
};

export function resolveIcon(kind, name, customIcons = null) {
  const ns = kind === 'model' ? 'models' : kind === 'harness' ? 'harnesses' : 'engines';
  const family =
    kind === 'model'
      ? inferModelFamily(name)
      : kind === 'harness'
        ? inferHarnessFamily(name)
        : inferEngineFamily(name);

  const accent = FAMILY_ACCENTS[family] || FAMILY_ACCENTS.generic;

  if (customIcons && typeof customIcons === 'object') {
    const rawStr = String(name || '');
    const fullSlug = normalizeSlug(rawStr);
    const shortSlug = rawStr.includes('/') ? normalizeSlug(rawStr.split('/').pop()) : '';
    const candidates = [
      fullSlug ? `${ns}/${fullSlug}` : '',
      shortSlug ? `${ns}/${shortSlug}` : '',
      `${ns}/${family}`,
      fullSlug,
      shortSlug,
      family,
    ].filter(Boolean);

    for (const key of candidates) {
      const uri = customIcons[key];
      if (typeof uri === 'string' && uri.startsWith('data:image/')) {
        return { type: 'custom', src: uri, kind, family, accent };
      }
    }
  }

  return { type: 'builtin', kind, family, accent };
}
