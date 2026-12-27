import test from 'node:test';
import assert from 'node:assert/strict';

import {
  inferEngineFamily,
  inferHarnessFamily,
  inferModelFamily,
  normalizeSlug,
  resolveIcon,
} from '../src/lib/icons.js';

test('inferModelFamily classifies major model families accurately', () => {
  assert.equal(inferModelFamily('mistral-5-nano-mxfp4'), 'mistral');
  assert.equal(inferModelFamily('qwen3-coder-32b-q4'), 'qwen');
  assert.equal(inferModelFamily('llama-3.3-70b-fp8'), 'llama');
  assert.equal(inferModelFamily('deepseek/deepseek-r1-0528'), 'deepseek');
  assert.equal(inferModelFamily('gemma-4-27b-it'), 'gemma');
  assert.equal(inferModelFamily('claude-sonnet-4-6'), 'claude');
  assert.equal(inferModelFamily('gpt-5-codex'), 'openai');
  assert.equal(inferModelFamily('Nemotron-3.5-Bolt-74B'), 'nemotron');
  assert.equal(inferModelFamily('moonshotai/kimi-k2.5'), 'kimi');
  assert.equal(inferModelFamily('some-custom-model'), 'generic');
});

test('inferHarnessFamily and inferEngineFamily classify harnesses and engines', () => {
  assert.equal(inferHarnessFamily('opencode'), 'opencode');
  assert.equal(inferHarnessFamily('vibe'), 'vibe');
  assert.equal(inferHarnessFamily('hermes'), 'hermes');
  assert.equal(inferHarnessFamily('pi'), 'pi');
  assert.equal(inferHarnessFamily('claude'), 'claude');
  assert.equal(inferEngineFamily('basalt'), 'basalt');
  assert.equal(inferEngineFamily('ollama'), 'ollama');
  assert.equal(inferEngineFamily('vllm'), 'vllm');
  assert.equal(inferEngineFamily('mlx_lm'), 'mlx');
});

test('resolveIcon honors user-local custom icon precedence (exact > family > flat > builtin)', () => {
  const custom = {
    'models/mistral-5-nano-mxfp4': 'data:image/svg+xml;base64,EXACT',
    'models/mistral': 'data:image/svg+xml;base64,FAMILY',
    opencode: 'data:image/svg+xml;base64,FLAT',
  };

  const exact = resolveIcon('model', 'mistral-5-nano-mxfp4', custom);
  assert.equal(exact.type, 'custom');
  assert.equal(exact.src, 'data:image/svg+xml;base64,EXACT');

  const fam = resolveIcon('model', 'devstral-small-2505', custom);
  assert.equal(fam.type, 'custom');
  assert.equal(fam.src, 'data:image/svg+xml;base64,FAMILY');

  const flat = resolveIcon('harness', 'opencode', custom);
  assert.equal(flat.type, 'custom');
  assert.equal(flat.src, 'data:image/svg+xml;base64,FLAT');

  const builtin = resolveIcon('model', 'qwen3-coder-32b-q4', custom);
  assert.equal(builtin.type, 'builtin');
  assert.equal(builtin.family, 'qwen');

  assert.equal(normalizeSlug('Mistral 5 Nano (MXFP4)'), 'mistral-5-nano-mxfp4');
});
