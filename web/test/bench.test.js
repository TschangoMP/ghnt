import assert from 'node:assert/strict';
import test from 'node:test';
import { buildCardModel, fmtDepthShort } from '../src/lib/benchCard.js';
import { toPortableJson, toRedditMarkdown, toComparisonMarkdown } from '../src/lib/benchExport.js';
import { parseHashState, serializeHashState } from '../src/lib/urlState.js';

// Golden fixture shared verbatim with `crates/ghnt/src/bench/export.rs::tests::golden_fixture_detail`
const GOLDEN_DETAIL = {
  id: 'golden-run-001',
  schema_version: 'ghnt_bench_v1',
  ts: 1798286400, // 2026-12-26 12:00:00 UTC
  status: 'completed',
  source: 'synthetic_runner',
  timing_source: 'client_sse',
  suite_id: 'standard',
  suite_version: 1,
  import_hash: null,
  model: 'mistral-5-nano-mxfp4',
  quant: 'MXFP4',
  kv_quant: 'fp8',
  flash_attn: true,
  context_len: 262144,
  engine: 'basalt',
  engine_version: '0.10.0',
  speculative_mode: '',
  harness: 'none',
  session_key: '',
  hardware_fingerprint: 'a1b2c3d4e5f60708',
  hardware_label: 'RTX 5080 16GB',
  gpus: [{ name: 'NVIDIA GeForce RTX 5080', vram_bytes: 16 * 1024 * 1024 * 1024 }],
  cpu_model: 'AMD Ryzen 9 9950X',
  ram_total_bytes: 64 * 1024 * 1024 * 1024,
  os_arch: 'linux-x86_64',
  pp_tps: 2380.0,
  pp_stddev: 45.0,
  tg_tps: 89.6,
  tg_stddev: 1.2,
  ttft_ms: 412,
  ttfa_ms: 1840,
  cache_hit_pct: 96.4,
  warm_ttft_ms: 145,
  peak_vram_bytes: 15891378995,
  peak_ram_bytes: 48 * 1024 * 1024 * 1024,
  peak_temp_c: 62,
  avg_power_w: 218.0,
  tok_per_watt: 0.41,
  duration_ms: 68200,
  notes: 'stock clocks',
  tags: [],
  extras: { reasoning_mode: 'default' },
  points: [
    {
      seq: 0,
      label: 'pp512',
      target_depth: 512,
      prompt_depth: 518,
      gen_tokens: 256,
      cold_vs_warm: 'cold',
      reps: 3,
      pp_tps: 2640.0,
      pp_stddev: 38.0,
      tg_tps: 92.4,
      tg_stddev: 0.8,
      ttft_ms: 196,
      ttfa_ms: 1420,
      cache_hit_pct: 0.0,
      peak_vram_bytes: 15891378995,
      avg_power_w: 215.0,
      tok_per_watt: 0.43,
      duration_ms: 9200,
      finish: 'stop',
      extras: { ttfa_truncated: false },
    },
    {
      seq: 1,
      label: 'pp8192 (warm)',
      target_depth: 8192,
      prompt_depth: 8204,
      gen_tokens: 256,
      cold_vs_warm: 'warm',
      reps: 1,
      pp_tps: 3120.0,
      pp_stddev: null,
      tg_tps: 86.8,
      tg_stddev: null,
      ttft_ms: 145,
      ttfa_ms: null,
      cache_hit_pct: 96.4,
      peak_vram_bytes: 15891378995,
      avg_power_w: 220.0,
      tok_per_watt: 0.39,
      duration_ms: 3100,
      finish: 'length',
      extras: { ttfa_truncated: true },
    },
  ],
};

test('toRedditMarkdown matches Rust golden output byte-for-byte', () => {
  const expected = [
    '**mistral-5-nano-mxfp4** (MXFP4, fp8 KV, 256K ctx, FA on)',
    '**Engine:** Basalt 0.10.0 (Direct), **Hardware:** RTX 5080 16GB, 64GB RAM',
    '**Suite:** standard v1, **Date:** 2026-12-26 UTC',
    '',
    '| Depth | Prefill (t/s) | Decode (t/s) | TTFT | First ans | Cache | Peak VRAM |',
    '| --- | ---: | ---: | ---: | ---: | ---: | ---: |',
    '| pp512 | 2,640 ± 38 | 92.4 ± 0.8 | 196 ms | 1.42 s | 0.0% | 14.8 GB |',
    '| pp8192 (warm) | 3,120 | 86.8 | 145 ms | >budget | 96.4% | 14.8 GB |',
    '',
    '*Measured with GHNT (client SSE timing, temp=0.2, seed=42). Note: stock clocks*',
  ].join('\n');

  const md = toRedditMarkdown(GOLDEN_DETAIL);
  assert.equal(md, expected);
  assert.ok(!md.includes('·'), 'must not contain middots');
  const headerLine = md.split('\n').find((l) => l.startsWith('| Depth'));
  const colCount = headerLine.split('|').length - 2;
  assert.ok(colCount <= 7, `expected <= 7 columns, got ${colCount}`);
});

test('toPortableJson strips sensitive extra fields', () => {
  const dirty = {
    ...GOLDEN_DETAIL,
    session_key: 'private-sess-999',
    notes: 'tested on http://192.168.1.50:8081/v1 from /home/alice/models and C:\\Users\\bob\\m.gguf',
    tags: ['stock', 'http://10.0.0.5:8080', '/home/alice/tag'],
    extras: {
      reasoning_mode: 'no_think',
      total_input_tokens: 4096,
      target_url: 'http://127.0.0.1:8081',
      db_path: '/home/secret/ghnt.db',
      client_ip: '192.168.1.50',
      auth_token: 'tok-abc',
      error:
        'pp512 rep 1 failed: error sending request for url (http://192.168.1.50:8081/v1/chat/completions): tcp connect error (192.168.1.50:8081)',
      skipped_points: [
        { label: 'pp32768', reason: 'context overflow on http://10.0.0.9:8081 /var/log/x' },
      ],
      nested: {
        api_key: 'sk-secret',
        info: 'ok from 192.168.1.9',
      },
    },
    points: GOLDEN_DETAIL.points.map((p, i) =>
      i === 0
        ? {
            ...p,
            extras: {
              ttfa_truncated: false,
              target_host: 'internal.lan',
              detail: 'from https://user:pass@lan.box:8081/v1',
            },
          }
        : p
    ),
  };
  const out = toPortableJson(dirty);
  const str = JSON.stringify(out);
  for (const forbidden of [
    '127.0.0.1',
    '192.168.1.50',
    '192.168.1.9',
    '10.0.0.5',
    '10.0.0.9',
    '/home/secret',
    '/home/alice',
    'C:\\\\Users',
    'internal.lan',
    'user:pass@lan.box',
    'sk-secret',
    'tok-abc',
    'private-sess-999',
  ]) {
    assert.ok(!str.includes(forbidden), `portable JSON leaked ${forbidden}`);
  }
  assert.equal(out.schema_version, 'ghnt_bench_v1');
  assert.equal(out.extras.reasoning_mode, 'no_think');
  assert.equal(out.extras.total_input_tokens, 4096);
  assert.equal(out.extras.skipped_points[0].label, 'pp32768');
  assert.deepEqual(out.tags, ['stock']);

  const md = toRedditMarkdown(dirty);
  assert.ok(!md.includes('192.168.1.50'));
  assert.ok(!md.includes('/home/alice'));
  assert.ok(!md.includes('C:\\Users'));
});

test('urlState serializes and parses bench-scoped hash params cleanly', () => {
  const hash = serializeHashState({
    view: 'bench',
    btab: 'history',
    bsuite: 'quick',
    bmetric: 'pp_tps',
    bhw: 'all',
    bengine: 'basalt',
    bdepth: 2048,
    brun: 'demo-bench-02',
    bcmp: ['demo-bench-sweep-01', 'demo-bench-sweep-02'],
    bimp: true,
  });
  assert.ok(hash.includes('view=bench'));
  assert.ok(hash.includes('tab=history'));
  assert.ok(hash.includes('bsuite=quick'));
  assert.ok(hash.includes('bmetric=pp_tps'));
  assert.ok(hash.includes('bdepth=2048'));
  assert.ok(hash.includes('brun=demo-bench-02'));
  assert.ok(hash.includes('bcmp=demo-bench-sweep-01%2Cdemo-bench-sweep-02'));
  assert.ok(hash.includes('bimp=1'));
  assert.ok(!hash.includes('range='));

  const parsed = parseHashState(hash);
  assert.equal(parsed.view, 'bench');
  assert.equal(parsed.btab, 'history');
  assert.equal(parsed.bsuite, 'quick');
  assert.equal(parsed.bmetric, 'pp_tps');
  assert.equal(parsed.bhw, 'all');
  assert.equal(parsed.bengine, 'basalt');
  assert.equal(parsed.bdepth, 2048);
  assert.equal(parsed.brun, 'demo-bench-02');
  assert.deepEqual(parsed.bcmp, ['demo-bench-sweep-01', 'demo-bench-sweep-02']);
  assert.equal(parsed.bimp, true);
});

test('harness-session markdown uses honest session footer without synthetic sampling params', () => {
  const sess = {
    ...GOLDEN_DETAIL,
    source: 'harness_session_capture',
    timing_source: 'proxy_log',
    suite_id: 'harness-session',
    harness: 'opencode',
    notes: '',
  };
  const md = toRedditMarkdown(sess);
  assert.ok(md.includes('**Engine:** Basalt 0.10.0 (opencode)'));
  assert.ok(md.includes('*Captured from real opencode session with GHNT (proxy timing).*'));
  assert.ok(!md.includes('temp=0.2'));

  const cliRun = {
    ...GOLDEN_DETAIL,
    source: 'harness_cli',
    timing_source: 'proxy_sse',
    suite_id: 'harness-cli',
    harness: 'vibe',
    notes: '',
  };
  assert.ok(
    toRedditMarkdown(cliRun).includes('*Measured with GHNT CLI harness runner (vibe, proxy SSE timing).*')
  );

  const impRun = {
    ...GOLDEN_DETAIL,
    source: 'imported_json',
    timing_source: 'engine_native',
    suite_id: 'llama-bench',
    notes: '',
  };
  assert.ok(
    toRedditMarkdown(impRun).includes('*Imported into GHNT (engine native timing).*')
  );
});

test('buildCardModel produces clean depth-curve and agent-cache card specs without middots', () => {
  const sweep = {
    ...GOLDEN_DETAIL,
    suite_id: 'context-sweep',
    points: [
      { ...GOLDEN_DETAIL.points[0], seq: 0, label: 'pp512', target_depth: 512, cold_vs_warm: 'cold', tg_tps: 94.0 },
      { ...GOLDEN_DETAIL.points[0], seq: 1, label: 'pp8192', target_depth: 8192, cold_vs_warm: 'cold', tg_tps: 84.5 },
      { ...GOLDEN_DETAIL.points[0], seq: 2, label: 'pp32768', target_depth: 32768, cold_vs_warm: 'cold', tg_tps: 68.2 },
    ],
  };
  const m = buildCardModel(sweep);
  assert.equal(m.hasCurve, true);
  assert.equal(m.isAgentCache, false);
  assert.equal(m.chartPoints.length, 3);
  assert.equal(fmtDepthShort(32768), '32K');
  assert.equal(fmtDepthShort(5000), '5K');
  assert.ok(!JSON.stringify(m).includes('·'));

  const agent = {
    ...GOLDEN_DETAIL,
    suite_id: 'agent-cache',
    harness: 'sim:agent-cache',
    points: [
      { ...GOLDEN_DETAIL.points[0], seq: 0, label: 'cold (turn 1)', cold_vs_warm: 'cold', ttft_ms: 4800 },
      { ...GOLDEN_DETAIL.points[0], seq: 1, label: 'warm (turn 2)', cold_vs_warm: 'warm', ttft_ms: 140, cache_hit_pct: 97.4 },
      { ...GOLDEN_DETAIL.points[0], seq: 2, label: 'parked (turn 3)', cold_vs_warm: 'parked', ttft_ms: 210, cache_hit_pct: 94.8 },
    ],
  };
  const ma = buildCardModel(agent);
  assert.equal(ma.isAgentCache, true);
  assert.equal(ma.chartPoints.length, 3);
});

test('buildCardModel includes 6 high-signal tiles, full hardware parts, table rows, and zero middots', () => {
  const rich = {
    ...GOLDEN_DETAIL,
    cache_hit_pct: 99.5,
    warm_ttft_ms: 168,
    extras: {
      reasoning_mode: 'default',
      pp_tps_method: 'token_weighted_cold',
      itl_p50_ms: 6.8,
      itl_p95_ms: 8.1,
      tpot_ms: 7.7,
      validity_warnings: ['concurrent_traffic'],
    },
    points: [
      { ...GOLDEN_DETAIL.points[0], seq: 0, label: 'pp512', target_depth: 512, cold_vs_warm: 'cold', pp_tps: 1620, tg_tps: 114.1, ttft_ms: 410 },
      { ...GOLDEN_DETAIL.points[0], seq: 1, label: 'pp2048', target_depth: 2048, cold_vs_warm: 'cold', pp_tps: 3820, tg_tps: 135.9, ttft_ms: 890 },
      { ...GOLDEN_DETAIL.points[0], seq: 2, label: 'pp8192', target_depth: 8192, cold_vs_warm: 'cold', pp_tps: 5945, tg_tps: 138.2, ttft_ms: 2220 },
      { ...GOLDEN_DETAIL.points[1], seq: 3, label: 'pp8192 (warm)', target_depth: 8192, cold_vs_warm: 'warm', pp_tps: 6100, tg_tps: 138.0, ttft_ms: 168, cache_hit_pct: 99.5 },
    ],
  };

  const m = buildCardModel(rich);
  assert.equal(m.tiles.length, 6);
  assert.equal(m.xScale, 'log2');
  assert.equal(m.tgTag, 'tg256');
  assert.equal(m.tiles[0].label, 'Decode (tg256)');
  assert.match(m.tiles[0].sub, /512: 114\.1 → 8K: 138\.2/);
  assert.equal(m.tiles[1].label, 'Prefill (weighted)');
  assert.match(m.tiles[1].sub, /Peak 5,945 at 8K/);
  assert.match(m.tiles[1].sub2, /512: 1,620 → 8K: 5,945/);
  assert.equal(m.tiles[3].label, 'Warm Cache');
  assert.equal(m.tiles[3].value, '99.5%');
  assert.match(m.tiles[3].sub, /168 ms/);
  assert.match(m.tiles[3].sub2, /13\.2x/);
  assert.equal(m.tiles[4].label, 'Token Latency');
  assert.equal(m.tiles[4].value, '6.8 ms');
  assert.match(m.tiles[4].sub, /p95 8\.1 ms/);
  assert.equal(m.tiles[5].label, 'VRAM & Power');
  assert.match(m.tiles[5].sub, /RAM 48\.0 GB/);
  assert.match(m.tiles[5].sub, /62°C/);
  assert.match(m.tiles[5].sub2, /218 W/);
  assert.match(m.tiles[5].sub2, /0\.41 tok\/W/);
  assert.equal(m.chartPoints[0].log2Depth, 9);
  assert.equal(m.chartPoints[1].log2Depth, 11);
  assert.equal(m.chartPoints[2].log2Depth, 13);
  assert.ok(m.hwParts.some((p) => p.includes('AMD Ryzen 9 9950X')));
  assert.ok(m.hwParts.includes('linux-x86_64'));
  assert.equal(m.tableRows.length, 4);
  assert.equal(m.extraCol, 'cache');
  assert.deepEqual(m.warnings, ['Concurrent load']);
  assert.ok(!JSON.stringify(m).includes('·'));

  // Cold-only context sweep switches tile 2 to peak cold depth, tile 4 to Context Retention, and table col to tgDelta
  const coldSweep = {
    ...GOLDEN_DETAIL,
    suite_id: 'context-sweep',
    cache_hit_pct: null,
    warm_ttft_ms: null,
    points: [
      { ...GOLDEN_DETAIL.points[0], seq: 0, label: 'pp512', target_depth: 512, gen_tokens: 128, cold_vs_warm: 'cold', pp_tps: 1850, tg_tps: 100.0, cache_hit_pct: 0 },
      { ...GOLDEN_DETAIL.points[0], seq: 1, label: 'pp32768', target_depth: 32768, gen_tokens: 128, cold_vs_warm: 'cold', pp_tps: 11377, tg_tps: 80.0, cache_hit_pct: 0 },
    ],
  };
  const ms = buildCardModel(coldSweep);
  assert.equal(ms.tiles[0].label, 'Decode (tg128)');
  assert.equal(ms.tiles[1].label, 'Prefill (pp32K)');
  assert.equal(ms.tiles[1].value, '11,377 t/s');
  assert.equal(ms.tiles[3].label, 'Context Retention');
  assert.equal(ms.tiles[3].value, '80%');
  assert.equal(ms.extraCol, 'tgDelta');
  assert.equal(ms.chartPoints[1].log2Depth, 15);
});

test('toComparisonMarkdown builds a comparison table for multiple runs', () => {
  // Parity fixture shared verbatim with
  // `crates/ghnt/src/bench/export.rs::tests::comparison_markdown_matches_js_parity_fixture`.
  const runA = {
    ...GOLDEN_DETAIL,
    id: 'a',
    model: 'model-a',
    quant: 'Q4_K_M',
    engine: 'llamacpp',
    engine_version: '',
    tg_tps: 45.2,
    pp_tps: 1200.0,
    ttft_ms: 450,
    ttfa_ms: null,
    peak_vram_bytes: 24 * 1024 * 1024 * 1024,
    tok_per_watt: 0.21,
    cache_hit_pct: null,
    peak_temp_c: null,
    hardware_fingerprint: 'fp-a',
    hardware_label: 'GPU A',
  };
  const runB = {
    ...GOLDEN_DETAIL,
    id: 'b',
    model: 'model-b',
    quant: 'Q8_0',
    engine: 'ollama',
    engine_version: '',
    tg_tps: 32.1,
    pp_tps: 850.0,
    ttft_ms: 620,
    ttfa_ms: null,
    peak_vram_bytes: 18 * 1024 * 1024 * 1024,
    tok_per_watt: 0.15,
    cache_hit_pct: null,
    peak_temp_c: null,
    hardware_fingerprint: 'fp-b',
    hardware_label: 'GPU B',
  };
  const md = toComparisonMarkdown([runA, runB]);
  const expected = `## Benchmark Comparison

| Metric | model-a (Q4_K_M) — GPU A | model-b (Q8_0) — GPU B |
| --- | --- | --- |
| Engine | llama.cpp | Ollama |
| Quant | Q4_K_M | Q8_0 |
| KV cache | fp8 | fp8 |
| Decode (t/s) | 45.2 | 32.1 |
| Prefill (t/s) | 1,200 | 850.0 |
| TTFT | 450 ms | 620 ms |
| Peak VRAM | 24.0 GB | 18.0 GB |
| tok/W | 0.21 | 0.15 |
| Hardware | GPU A | GPU B |
| Suite | standard | standard |

*Compared 2 runs with GHNT.*`;
  assert.equal(md, expected);
});

test('toComparisonMarkdown returns empty for fewer than 2 runs', () => {
  assert.equal(toComparisonMarkdown([]), '');
  assert.equal(toComparisonMarkdown([GOLDEN_DETAIL]), '');
});

test('toComparisonMarkdown sanitizes table cells', () => {
  const runA = { ...GOLDEN_DETAIL, model: 'ev|il\nmodel', quant: '', ttfa_ms: null, cache_hit_pct: null, peak_temp_c: null };
  const runB = { ...GOLDEN_DETAIL, model: 'other', ttfa_ms: null, cache_hit_pct: null, peak_temp_c: null };
  const md = toComparisonMarkdown([runA, runB]);
  assert.ok(!md.includes('ev|il'));
  assert.ok(md.includes('ev il model'));
  for (const line of md.split('\n').filter((l) => l.startsWith('|'))) {
    // Two run columns + label = 3 cells per row -> exactly 4 pipe characters.
    assert.equal(line.split('|').length - 1, 4, `row malformed: ${line}`);
  }
});

test('toRedditMarkdown renders the metadata summary line (parity with Rust)', () => {
  // Shared verbatim with
  // `crates/ghnt/src/bench/export.rs::tests::reddit_markdown_metadata_line_matches_js_parity`.
  const d = {
    ...GOLDEN_DETAIL,
    extras: {
      reasoning_mode: 'default',
      metadata: {
        backend: 'CUDA',
        driver_version: '550.54.14',
        kv_quant_v: 'q4_0',
        tensor_parallel: 2,
        pipeline_parallel: 1,
        n_batch: 512,
        params_total: 35000000000,
        params_active: 3000000000,
        model_size_bytes: 20000000000,
        power_limit_w: 360.0,
        sm_clock_mhz: 2640,
      },
    },
  };
  const md = toRedditMarkdown(d);
  const expected = '**Meta:** CUDA, driver 550.54.14, KV fp8/q4_0, TP2, PP1, n_batch 512, 35B (3B active), 18.6 GB, 4.57 bpw, cap 360 W, 2640 MHz';
  assert.ok(md.includes(expected), md);
  assert.ok(!toRedditMarkdown(GOLDEN_DETAIL).includes('**Meta:**'));
});
