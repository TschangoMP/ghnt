// Pure live-runtime aggregation & filtering helpers for multi-model, multi-engine, and multi-GPU Overview.

const GPU_USED_VRAM_BYTES = 128 * 1024 * 1024; // 128 MiB distinguishes loaded/active GPUs from empty display/iGPUs
const GPU_USED_UTIL_PCT = 3;

export function modelKey(m) {
  return `${m?.model || 'unknown'}::${m?.router || m?.engine || ''}`;
}

export function normalizeEngineKind(kind) {
  const k = String(kind || '').trim().toLowerCase();
  if (k === 'llamacpp' || k === 'llama' || k === 'llama.cpp') return 'llama.cpp';
  if (k === 'strata' || k === 'basalt') return 'basalt';
  if (k === 'lm-studio' || k === 'lmstudio') return 'lmstudio';
  if (k === 'mlx' || k === 'mlx-lm' || k === 'mlx_lm') return 'mlx_lm';
  return k || 'unknown';
}

export function displayEngineName(kind) {
  const k = normalizeEngineKind(kind);
  switch (k) {
    case 'basalt': return 'Basalt';
    case 'ollama': return 'Ollama';
    case 'llama.cpp': return 'llama.cpp';
    case 'vllm': return 'vLLM';
    case 'sglang': return 'SGLang';
    case 'lmstudio': return 'LM Studio';
    case 'mlx_lm': return 'MLX';
    default: return kind || 'Engine';
  }
}

export function formatModelEngine(m) {
  const kind = normalizeEngineKind(m?.engine);
  const label = displayEngineName(kind);
  if (kind === 'basalt' && m?.version) {
    const v = /^\d/.test(m.version) ? `v${m.version}` : m.version;
    return `${label} ${v}`.trim();
  }
  return label;
}

export function getModelLiveState(m) {
  if (!m) {
    return {
      phaseKey: 'idle',
      isBusy: false,
      label: 'Idle',
      liveTps: 0,
      kv: null,
    };
  }
  const liveObj = m.live || null;
  const rawState = liveObj?.state ? String(liveObj.state).toLowerCase() : 'idle';
  const rawPhase = liveObj?.phase ? String(liveObj.phase).toLowerCase() : '';
  const isReading = rawState === 'reading' || rawState === 'prefill' || rawPhase.includes('read') || rawPhase.includes('prefill');
  const isThinking = !isReading && (rawPhase.includes('think') || rawPhase.includes('reason'));
  const isLoading = String(m.state || '').toLowerCase() === 'loading';
  const isBusy =
    (m.active_slots || 0) > 0 ||
    (m.live_tok_s || 0) > 0 ||
    (m.delta_written || 0) > 0 ||
    (Boolean(rawState) && rawState !== 'idle');

  let phaseKey = 'idle';
  let label = 'Idle';
  if (isLoading && !isBusy) {
    phaseKey = 'loading';
    label = 'Loading';
  } else if (isBusy) {
    if (isReading) {
      phaseKey = 'read';
      label = 'Reading';
    } else if (isThinking) {
      phaseKey = 'think';
      label = 'Thinking';
    } else {
      phaseKey = 'gen';
      label = 'Generating';
    }
  }

  const liveTps = (m.live_tok_s || 0) > 0 ? m.live_tok_s : (m.live_write_tps || 0);
  const kvCap = liveObj?.kv_capacity ?? m.context ?? null;
  const kvUsed = liveObj?.kv_used ?? 0;
  const kv = kvCap && kvCap > 0
    ? { used: kvUsed, cap: kvCap, pct: Math.min(100, (kvUsed / kvCap) * 100) }
    : null;

  return { phaseKey, isBusy, label, liveTps, kv };
}

export function summarizeActiveModels(models) {
  const list = Array.isArray(models) ? models : [];
  let busyCount = 0;
  let totalLiveTps = 0;
  let totalActiveSlots = 0;
  let totalSlots = 0;

  const items = list.map((m, index) => {
    const live = getModelLiveState(m);
    if (live.isBusy) {
      busyCount += 1;
      if (live.liveTps > 0) totalLiveTps += live.liveTps;
    }
    totalActiveSlots += Math.max(0, m.active_slots || 0);
    totalSlots += Math.max(0, m.total_slots || 0);
    const lastDecodeTps = m.last_req?.decode_tok_s ?? m.totals?.mean_decode_tps ?? null;
    return {
      raw: m,
      index,
      key: modelKey(m),
      model: m.model,
      router: m.router || m.engine || '',
      engineKind: normalizeEngineKind(m.engine),
      engineLabel: formatModelEngine(m),
      quant: m.quant || '',
      context: m.context || null,
      activeSlots: m.active_slots || 0,
      totalSlots: m.total_slots || 0,
      queueDepth: m.queue_depth || 0,
      live,
      lastDecodeTps,
    };
  });

  return {
    items,
    count: items.length,
    busyCount,
    totalLiveTps,
    totalActiveSlots,
    totalSlots,
    showMultiModel: items.length > 1,
  };
}

export function summarizeEngines(runtime) {
  const adapters = runtime?.adapters || {};
  const activeModels = runtime?.active_models || [];
  const map = new Map();

  for (const [name, info] of Object.entries(adapters)) {
    const kind = normalizeEngineKind(info?.kind || name);
    map.set(name, {
      id: name,
      name,
      kind,
      displayName: displayEngineName(kind),
      up: Boolean(info?.up),
      modelCount: info?.models || 0,
      models: [],
      busyCount: 0,
      activeSlots: 0,
      totalSlots: 0,
      liveTokS: 0,
      phaseKey: 'idle',
      error: info?.error || null,
    });
  }

  for (const m of activeModels) {
    const key = m.router || m.engine || 'engine';
    const kind = normalizeEngineKind(m.engine);
    let entry = map.get(key);
    if (!entry) {
      entry = {
        id: key,
        name: key,
        kind,
        displayName: displayEngineName(kind),
        up: true,
        modelCount: 0,
        models: [],
        busyCount: 0,
        activeSlots: 0,
        totalSlots: 0,
        liveTokS: 0,
        phaseKey: 'idle',
        error: null,
      };
      map.set(key, entry);
    }
    entry.up = true;
    entry.kind = kind;
    entry.displayName = displayEngineName(kind);
    entry.models.push(m.model);
    entry.modelCount = Math.max(entry.modelCount, entry.models.length);
    entry.activeSlots += Math.max(0, m.active_slots || 0);
    entry.totalSlots += Math.max(0, m.total_slots || 0);

    const ls = getModelLiveState(m);
    if (ls.isBusy) {
      entry.busyCount += 1;
      if (ls.liveTps > 0) entry.liveTokS += ls.liveTps;
      if (entry.phaseKey === 'idle' || ls.phaseKey === 'gen') {
        entry.phaseKey = ls.phaseKey;
      }
    } else if (ls.phaseKey === 'loading' && entry.phaseKey === 'idle') {
      entry.phaseKey = 'loading';
    }
  }

  const all = Array.from(map.values()).sort((a, b) => {
    if (a.up !== b.up) return a.up ? -1 : 1;
    return a.name.localeCompare(b.name);
  });

  const activeEngines = all.filter((e) => e.up || e.modelCount > 0);
  const offlineEngines = all.filter((e) => !e.up && e.modelCount === 0);

  return {
    all,
    activeEngines,
    offlineEngines,
    anyUp: activeEngines.some((e) => e.up) || Boolean(runtime?.strata_up || runtime?.llama_up),
    showMultiEngine: activeEngines.length > 1,
  };
}

export function shortGpuName(rawName, index = 0) {
  const s = String(rawName || '').trim();
  if (!s) return `GPU ${index}`;
  const cleaned = s
    .replace(/\s*\(Simulated\)\s*$/i, '')
    .replace(/^Demo\s+/i, '')
    .replace(/^NVIDIA\s+GeForce\s+/i, '')
    .replace(/^NVIDIA\s+/i, '')
    .replace(/^AMD\s+Radeon\s+/i, '')
    .replace(/^AMD\s+/i, '')
    .replace(/^Intel\(R\)\s+/i, '')
    .trim();
  return cleaned || s;
}

export function isGpuUsed(g) {
  if (!g) return false;
  if ((g.vram_used || 0) >= GPU_USED_VRAM_BYTES) return true;
  if ((g.util ?? 0) >= GPU_USED_UTIL_PCT) return true;
  if (g.vram_parts && ((g.vram_parts.experts || 0) > 0 || (g.vram_parts.kv || 0) > 0)) return true;
  return false;
}

export function summarizeHardware(hw, showIdleGpus = false) {
  if (!hw) {
    return {
      hasAny: false,
      allGpus: [],
      usedGpus: [],
      idleGpus: [],
      displayedGpus: [],
      hiddenIdleCount: 0,
      showMultiGpu: false,
      vramUsed: 0,
      vramTotal: 0,
      vramPct: 0,
      vramParts: null,
      ramUsed: 0,
      ramTotal: 0,
      ramPct: 0,
      gpuUtil: null,
      avgGpuUtil: null,
      gpuTemp: null,
      gpuPower: null,
      gpuPowerLimit: null,
      cpu: null,
      primaryName: '',
    };
  }

  let rawGpus = Array.isArray(hw.gpus) && hw.gpus.length > 0 ? hw.gpus : [];
  if (
    rawGpus.length === 0 &&
    (hw.vram_total > 0 || hw.gpu_util != null || hw.gpu_temp != null || hw.gpu_power != null || hw.gpu_name)
  ) {
    rawGpus = [
      {
        index: 0,
        name: hw.gpu_name || 'GPU 0',
        util: hw.gpu_util ?? null,
        temp: hw.gpu_temp ?? null,
        power: hw.gpu_power ?? null,
        power_limit: hw.gpu_power_limit ?? null,
        sm_clock: hw.sm_clock ?? null,
        vram_used: hw.vram_used ?? null,
        vram_total: hw.vram_total ?? null,
        vram_parts: hw.vram_parts ?? null,
        pcie_rx_mb: hw.pcie_rx_mb ?? null,
        pcie_tx_mb: hw.pcie_tx_mb ?? null,
      },
    ];
  }

  const allGpus = rawGpus.map((g, pos) => {
    const idx = g.index ?? pos;
    const vramUsed = g.vram_used ?? 0;
    const vramTotal = g.vram_total ?? 0;
    const vramPct = vramTotal > 0 ? Math.min(100, (vramUsed / vramTotal) * 100) : 0;
    const used = isGpuUsed(g);
    return {
      ...g,
      index: idx,
      fullName: g.name || `GPU ${idx}`,
      shortName: shortGpuName(g.name, idx),
      vramUsed,
      vramTotal,
      vramPct,
      used,
    };
  });

  const usedGpus = allGpus.filter((g) => g.used);
  const idleGpus = allGpus.filter((g) => !g.used);

  let displayedGpus;
  if (allGpus.length <= 1) {
    displayedGpus = allGpus;
  } else if (showIdleGpus) {
    displayedGpus = allGpus;
  } else if (usedGpus.length > 0) {
    displayedGpus = usedGpus;
  } else {
    displayedGpus = [allGpus[0]];
  }

  const hiddenIdleCount = showIdleGpus ? 0 : Math.max(0, allGpus.length - displayedGpus.length);
  const aggGpus = displayedGpus.length > 0 ? displayedGpus : allGpus;

  const vramTotal = aggGpus.reduce((s, g) => s + (g.vramTotal || 0), 0);
  const vramUsed = aggGpus.reduce((s, g) => s + (g.vramUsed || 0), 0);
  const vramPct = vramTotal > 0 ? Math.min(100, (vramUsed / vramTotal) * 100) : 0;

  let vramParts = null;
  if (aggGpus.length > 0 && aggGpus.every((g) => g.vram_parts != null)) {
    vramParts = aggGpus.reduce(
      (acc, g) => ({
        experts: acc.experts + (g.vram_parts.experts || 0),
        kv: acc.kv + (g.vram_parts.kv || 0),
        other: acc.other + (g.vram_parts.other || 0),
      }),
      { experts: 0, kv: 0, other: 0 }
    );
  } else if (aggGpus.length === 1 && hw.vram_parts) {
    vramParts = hw.vram_parts;
  }

  const utils = aggGpus.map((g) => g.util).filter((v) => v != null && Number.isFinite(v));
  const temps = aggGpus.map((g) => g.temp).filter((v) => v != null && Number.isFinite(v));
  const powers = aggGpus.map((g) => g.power).filter((v) => v != null && Number.isFinite(v));
  const powerLimits = aggGpus
    .map((g) => g.power_limit)
    .filter((v) => v != null && Number.isFinite(v) && v > 0);

  const gpuUtil = utils.length ? Math.max(...utils) : (hw.gpu_util ?? null);
  const avgGpuUtil = utils.length ? Math.round(utils.reduce((a, b) => a + b, 0) / utils.length) : gpuUtil;
  const gpuTemp = temps.length ? Math.max(...temps) : (hw.gpu_temp ?? null);
  const gpuPower = powers.length ? powers.reduce((a, b) => a + b, 0) : (hw.gpu_power ?? null);
  const gpuPowerLimit = powerLimits.length
    ? powerLimits.reduce((a, b) => a + b, 0)
    : (hw.gpu_power_limit ?? (aggGpus.length ? aggGpus.length * 360 : 360));

  const ramTotal = hw.ram_total || 0;
  const ramUsed = hw.ram_used || 0;
  const ramPct = ramTotal > 0 ? Math.min(100, (ramUsed / ramTotal) * 100) : 0;

  return {
    hasAny: true,
    allGpus,
    usedGpus,
    idleGpus,
    displayedGpus,
    hiddenIdleCount,
    showMultiGpu: displayedGpus.length > 1,
    vramUsed,
    vramTotal,
    vramPct,
    vramParts,
    ramUsed,
    ramTotal,
    ramPct,
    gpuUtil,
    avgGpuUtil,
    gpuTemp,
    gpuPower,
    gpuPowerLimit,
    cpu: hw.cpu ?? null,
    primaryName: displayedGpus[0]?.fullName || hw.gpu_name || '',
  };
}
