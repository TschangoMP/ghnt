import test from 'node:test';
import assert from 'node:assert/strict';

import {
  getModelLiveState,
  isGpuUsed,
  shortGpuName,
  summarizeActiveModels,
  summarizeEngines,
  summarizeHardware,
} from '../src/lib/runtime.js';

const GiB = 1024 * 1024 * 1024;

test('getModelLiveState isolates phase per model instead of leaking across models', () => {
  const mBusy = {
    model: 'mistral-5-nano',
    router: 'strata',
    engine: 'basalt',
    active_slots: 1,
    total_slots: 1,
    live_tok_s: 92.4,
    live: { state: 'generating', phase: 'thinking', kv_used: 20000, kv_capacity: 200000 },
  };
  const mIdle = {
    model: 'qwen3-coder-32b',
    router: 'ollama',
    engine: 'ollama',
    active_slots: 0,
    total_slots: 2,
    live_tok_s: 0,
    live: { state: 'idle', phase: null, kv_used: 4000, kv_capacity: 131072 },
  };

  assert.equal(getModelLiveState(mBusy).phaseKey, 'think');
  assert.equal(getModelLiveState(mBusy).isBusy, true);
  assert.equal(getModelLiveState(mIdle).phaseKey, 'idle');
  assert.equal(getModelLiveState(mIdle).isBusy, false);

  const fleet = summarizeActiveModels([mBusy, mIdle]);
  assert.equal(fleet.showMultiModel, true);
  assert.equal(fleet.busyCount, 1);
  assert.equal(fleet.totalLiveTps, 92.4);
  assert.equal(fleet.items[0].live.phaseKey, 'think');
  assert.equal(fleet.items[1].live.phaseKey, 'idle');
});

test('summarizeEngines surfaces multiple online engines and hides offline unused adapters from multi-engine strip', () => {
  // Single online engine + one offline backup -> do not clutter with multi-engine band
  const singleOnline = summarizeEngines({
    adapters: {
      strata: { kind: 'basalt', up: true, models: 1 },
      llama: { kind: 'llamacpp', up: false, models: 0 },
    },
    active_models: [{ model: 'mistral-5-nano', router: 'strata', engine: 'basalt', active_slots: 0, total_slots: 1 }],
  });
  assert.equal(singleOnline.activeEngines.length, 1);
  assert.equal(singleOnline.offlineEngines.length, 1);
  assert.equal(singleOnline.showMultiEngine, false);

  // Two online engines -> show multi-engine band with per-engine live rollups
  const dualOnline = summarizeEngines({
    adapters: {
      strata: { kind: 'basalt', up: true, models: 1 },
      ollama: { kind: 'ollama', up: true, models: 2 },
    },
    active_models: [
      { model: 'mistral-5-nano', router: 'strata', engine: 'basalt', active_slots: 1, total_slots: 1, live_tok_s: 88.0, live: { state: 'generating', phase: 'generating' } },
      { model: 'qwen3-coder', router: 'ollama', engine: 'ollama', active_slots: 1, total_slots: 2, live_tok_s: 64.5, live: { state: 'generating', phase: 'generating' } },
      { model: 'nomic-embed', router: 'ollama', engine: 'ollama', active_slots: 0, total_slots: 1, live_tok_s: 0, live: { state: 'idle' } },
    ],
  });
  assert.equal(dualOnline.showMultiEngine, true);
  assert.equal(dualOnline.activeEngines.length, 2);
  const ollama = dualOnline.activeEngines.find((e) => e.id === 'ollama');
  assert.equal(ollama.modelCount, 2);
  assert.equal(ollama.busyCount, 1);
  assert.equal(ollama.liveTokS, 64.5);
});

test('summarizeHardware shows multiple GPUs only when present and used, and aggregates correctly', () => {
  const gpu0 = {
    index: 0,
    name: 'NVIDIA GeForce RTX 5080',
    util: 78,
    temp: 62,
    power: 240,
    power_limit: 360,
    vram_used: 14 * GiB,
    vram_total: 16 * GiB,
    vram_parts: { experts: 7 * GiB, kv: 2 * GiB, other: 5 * GiB },
  };
  const gpu1Used = {
    index: 1,
    name: 'NVIDIA GeForce RTX 4090',
    util: 86,
    temp: 69,
    power: 310,
    power_limit: 450,
    vram_used: 18 * GiB,
    vram_total: 24 * GiB,
    vram_parts: null,
  };
  const gpu2Idle = {
    index: 2,
    name: 'AMD Radeon Integrated',
    util: 0,
    temp: 34,
    power: 8,
    power_limit: 45,
    vram_used: 32 * 1024 * 1024, // 32 MiB -> below 128 MiB threshold
    vram_total: 2 * GiB,
    vram_parts: null,
  };

  assert.equal(isGpuUsed(gpu0), true);
  assert.equal(isGpuUsed(gpu1Used), true);
  assert.equal(isGpuUsed(gpu2Idle), false);
  assert.equal(shortGpuName('NVIDIA GeForce RTX 5080'), 'RTX 5080');

  // 2 used GPUs + 1 idle GPU -> show the 2 used GPUs, hide 1 idle behind toggle
  const sum = summarizeHardware({ ram_used: 48 * GiB, ram_total: 64 * GiB, cpu: 14, gpus: [gpu0, gpu1Used, gpu2Idle] }, false);
  assert.equal(sum.showMultiGpu, true);
  assert.equal(sum.displayedGpus.length, 2);
  assert.equal(sum.hiddenIdleCount, 1);
  assert.equal(sum.vramUsed, 32 * GiB);
  assert.equal(sum.vramTotal, 40 * GiB);
  assert.equal(sum.gpuUtil, 86); // peak util
  assert.equal(sum.gpuTemp, 69); // max temp
  assert.equal(sum.gpuPower, 550); // combined watts
  assert.equal(sum.gpuPowerLimit, 810);
  assert.equal(sum.vramParts, null); // don't show partial single-GPU parts on mixed aggregate bar

  // Expanding idle GPUs reveals GPU 2
  const expanded = summarizeHardware({ ram_used: 48 * GiB, ram_total: 64 * GiB, cpu: 14, gpus: [gpu0, gpu1Used, gpu2Idle] }, true);
  assert.equal(expanded.displayedGpus.length, 3);
  assert.equal(expanded.hiddenIdleCount, 0);

  // 1 used GPU + 1 idle GPU -> keep compact single-GPU layout with hiddenIdleCount=1
  const singleUsed = summarizeHardware({ ram_used: 32 * GiB, ram_total: 64 * GiB, cpu: 5, gpus: [gpu0, gpu2Idle] }, false);
  assert.equal(singleUsed.showMultiGpu, false);
  assert.equal(singleUsed.displayedGpus.length, 1);
  assert.equal(singleUsed.hiddenIdleCount, 1);
  assert.ok(singleUsed.vramParts); // single GPU preserves experts/kv/other breakdown on top bar!
});
