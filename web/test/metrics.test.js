import test from 'node:test';
import assert from 'node:assert/strict';

import {
  buildBuckets,
  buildCacheDiagnostics,
  buildCsv,
  buildExploreSeries,
  buildModelComparison,
  buildReliabilityReport,
  buildTrends,
  decodeRecord,
  evaluateAlerts,
  filterBase,
  fmtFinishLabel,
  groupSessions,
  isEmbeddingModel,
  isNoiseRecord,
  isSyntheticTraffic,
  listCandidatePairs,
  RANGE_SECONDS,
  summarize,
} from '../src/lib/metrics.js';
import { parseHashState, serializeHashState } from '../src/lib/urlState.js';

const DICT = {
  models: ['mistral-5-nano-mxfp4', 'qwen3-coder-32b-q4'],
  clients: ['vibe', 'opencode', 'eval'],
  engines: ['basalt', 'ollama'],
  vias: ['proxy', 'native-scan'],
  finishes: ['stop', 'length', 'client_disconnect', 'error'],
};

const COST = {
  currency: 'USD',
  currency_symbol: '$',
  fx_per_usd: 1.0,
  mappings: {
    'mistral-5-nano-mxfp4': { openrouter: 'mistral', in: 0.4, cached: 0.1, out: 2.0 },
    'qwen3-coder-32b-q4': { openrouter: 'qwen', in: 0.2, cached: 0.05, out: 0.8 },
  },
};

const INTERACTIVE = new Set(['vibe', 'opencode']);

const SAMPLE_TUPLES = [
  // [ts, m, c, e, v, status, inp, out, cached, reasoning, dur_ms, ttft_ms, dec_x10, fin, trace, session, ttfa_ms]
  [1700000100, 0, 0, 0, 0, 200, 12000, 400, 11000, 250, 5200, 300, 920, 0, 'tr-1', 'sess-a', 3100],
  [1700000160, 0, 0, 0, 0, 200, 24000, 600, 22000, 350, 7400, 420, 880, 0, 'tr-2', 'sess-a', 4400],
  [1700000220, 0, 0, 0, 0, 200, 40000, 800, 4000, 400, 12500, 3800, 810, 1, 'tr-3', 'sess-a', null], // truncated + cache miss + modeled ttfa
  [1700000300, 1, 1, 1, 1, 200, 18000, 0, 16000, 0, 1100, 250, null, 0, 'tr-4', '', null], // zero output
  [1700000360, 1, 1, 1, 1, 502, 4000, 0, 0, 0, 900, null, null, 3, 'tr-5', '', null], // http error
  [1700000420, 1, 2, 1, 0, 200, 9000, 300, 8100, 0, 3500, 180, 960, 2, 'tr-6', 'sess-b', 180], // client disconnect
];

const RECORDS = SAMPLE_TUPLES.map((t) => decodeRecord(t, DICT, INTERACTIVE));

test('decodeRecord captures measured vs modeled TTFA and silent failures', () => {
  assert.equal(RECORDS[0].ttfaMeasured, true);
  assert.equal(RECORDS[0].ttfaS, 3.1);
  assert.equal(RECORDS[0].issue, 'ok');

  assert.equal(RECORDS[2].ttfaMeasured, false);
  assert.ok(RECORDS[2].estTtfaS > RECORDS[2].ttftS, 'modeled TTFA includes reasoning time');
  assert.equal(RECORDS[2].issue, 'truncated');

  assert.equal(RECORDS[3].issue, 'zero_output');
  assert.equal(RECORDS[4].issue, 'http_error');
  assert.equal(RECORDS[5].issue, 'disconnect');
});

test('summarize computes honest provenance and silent issue breakdown', () => {
  const s = summarize(RECORDS, COST);
  assert.equal(s.reqs, 6);
  assert.equal(s.errs, 1);
  assert.equal(s.issues.truncated, 1);
  assert.equal(s.issues.zero_output, 1);
  assert.equal(s.issues.disconnect, 1);
  assert.equal(s.silentIssues, 3);
  assert.equal(s.ttfaProvenance, 'mix');
  assert.ok(s.cloudMoney > 0);
});

test('groupSessions separates explicit session_key and inferred clusters', () => {
  const sessions = groupSessions(RECORDS, COST, 600);
  const sessA = sessions.find((s) => s.id === 'sess-a');
  assert.ok(sessA);
  assert.equal(sessA.inferred, false);
  assert.equal(sessA.turnCount, 3);
  assert.equal(sessA.peakCtx, 40000);
  assert.equal(sessA.truncated, 1);

  const inferred = sessions.find((s) => s.inferred);
  assert.ok(inferred);
  assert.equal(inferred.turnCount, 2);
});

test('buildCacheDiagnostics flags high-fresh low-cache offenders', () => {
  const diag = buildCacheDiagnostics(RECORDS, COST);
  assert.ok(diag.offenders.length >= 1);
  assert.equal(diag.offenders[0].rec.trace, 'tr-3');
  assert.equal(diag.offenders[0].fresh, 36000);
});

test('buildModelComparison builds side-by-side metrics and context curves', () => {
  const cmp = buildModelComparison(RECORDS, [], COST);
  assert.equal(cmp.items.length, 2);
  const mistral = cmp.items.find((i) => i.model === 'mistral-5-nano-mxfp4');
  assert.ok(mistral);
  assert.ok(mistral.truncRate > 0);
  assert.equal(mistral.ctxCurve.length, 5);
  assert.ok(mistral.ctxCurve.some((b) => b.preP50 != null && b.preN > 0));
});

test('buildReliabilityReport classifies every non-ok request', () => {
  const rep = buildReliabilityReport(RECORDS);
  assert.equal(rep.total, 6);
  assert.equal(rep.counts.ok, 2);
  assert.equal(rep.totalIssues, 4);
  assert.equal(rep.samples.length, 4);
});

test('evaluateAlerts fires GPU thermal, cache floor, budget, and truncation alerts', () => {
  const s = summarize(RECORDS, COST);
  const runtime = { hardware: { gpus: [{ index: 0, name: 'RTX 5080', temp: 86 }] } };
  const alerts = evaluateAlerts(s, runtime, {
    maxGpuTemp: 82,
    minCachePct: 99,
    maxBudget: 0.001,
    maxTruncPct: 5,
  });
  const ids = alerts.map((a) => a.id);
  assert.ok(ids.includes('thermal-0'));
  assert.ok(ids.includes('budget'));
});

test('buildBuckets and buildCsv emit valid buckets and CSV output', () => {
  const b = buildBuckets(RECORDS, { start: 1700000000, end: 1700000900, secs: 900 }, '5m', '1h', 'UTC');
  assert.ok(b.list.length >= 3);
  const csv = buildCsv(RECORDS, COST, 'UTC');
  assert.ok(csv.includes('ttfa_measured'));
  assert.ok(csv.includes('est_cloud_cost'));
  assert.ok(!csv.includes('gpu_est'));
  assert.ok(csv.includes('tr-1'));
});

test('URL hash serialization round-trips filters and brushed range cleanly', () => {
  const st = {
    view: 'sessions',
    range: '7d',
    cls: 'interactive',
    model: 'mistral-5-nano-mxfp4',
    client: 'vibe',
    engine: 'basalt',
    status: 'issues',
    session: 'sess-a',
    since: 1700000000,
    until: 1700003600,
  };
  const hash = serializeHashState(st);
  const parsed = parseHashState(hash);
  assert.deepEqual(parsed, st);
  assert.equal(serializeHashState({ view: 'overview', range: '24h', cls: 'all', status: 'all' }), '');
  assert.equal(RANGE_SECONDS['90d'], 90 * 86400);
  assert.equal(RANGE_SECONDS['1y'], 365 * 86400);
  assert.equal(parseHashState('#view=explore&range=1y').view, 'explore');
  assert.equal(parseHashState('#view=explore&range=1y').range, '1y');

  const expHash = serializeHashState({
    view: 'explore',
    range: '24h',
    metric: 'cloud',
    group: 'client',
    sub: 'model',
    rollup: 'hour',
    top: 5,
    rank: 'max',
  });
  const expParsed = parseHashState(expHash);
  assert.equal(expParsed.metric, 'cloud');
  assert.equal(expParsed.group, 'client');
  assert.equal(expParsed.sub, 'model');
  assert.equal(expParsed.rollup, 'hour');
  assert.equal(expParsed.top, 5);
  assert.equal(expParsed.rank, 'max');

  const logHash = serializeHashState({ view: 'logs', tab: 'failures', range: '24h' });
  assert.equal(parseHashState(logHash).tab, 'failures');
});

test('summarize computes estimated blended cloud $/1M', () => {
  const s = summarize(RECORDS, COST);
  assert.ok(s.blendedCloudPer1M != null && s.blendedCloudPer1M > 0);
  assert.equal(s.gpuMoney, undefined);
});

test('buildExploreSeries supports groupBy, subgroupBy, Top N tailing, and Min/Max/Avg/Sum/%', () => {
  const bounds = { start: 1700000000, end: 1700000900, secs: 900 };
  const res = buildExploreSeries(
    RECORDS,
    bounds,
    { metric: 'tokens', groupBy: 'model', subgroupBy: 'client', rollup: '5m', topN: 2, rankBy: 'sum' },
    COST,
    'UTC'
  );
  assert.ok(res.timestamps.length >= 3);
  assert.equal(res.tableRows.length, 3); // top 2 + Other
  assert.equal(res.tableRows[2].key, 'Other');
  const shareSum = res.tableRows.reduce((s, r) => s + r.sharePct, 0);
  assert.ok(Math.abs(shareSum - 100) < 0.01);

  const rateRes = buildExploreSeries(
    RECORDS,
    bounds,
    { metric: 'decode', groupBy: 'model', rollup: '5m', topN: 5, rankBy: 'avg' },
    COST,
    'UTC'
  );
  assert.equal(rateRes.isRate, true);
  assert.ok(rateRes.tableRows.every((r) => r.avg > 0));
});

test('buildTrends computes % growth, New badges, and per-bucket sparklines', () => {
  const buckets = buildBuckets(RECORDS, { start: 1700000000, end: 1700000900, secs: 900 }, '5m', '1h', 'UTC', COST);
  const prev = [RECORDS[0]]; // only mistral existed previously
  const movers = buildTrends(RECORDS, prev, 'models', 'tokens', buckets, COST);
  assert.equal(movers.length, 2);
  const mistral = movers.find((m) => m.key === 'mistral-5-nano-mxfp4');
  const qwen = movers.find((m) => m.key === 'qwen3-coder-32b-q4');
  assert.equal(mistral.isNew, false);
  assert.ok(mistral.pctChange > 100);
  assert.equal(qwen.isNew, true);
  assert.equal(qwen.spark.length, buckets.list.length);
});

test('embedding 200 zero-output is ok while 500 remains http_error, and synthetic traffic scopes cleanly', () => {
  const dict = {
    models: ['mistral-5-nano-mxfp4', 'qwen/qwen3-embedding-0.6b', 'unknown'],
    clients: ['vibe', 'opencode', 'none', 'evals', 'curl'],
    engines: ['basalt', 'llama.cpp', 'gateway', 'vibe'],
    vias: ['gateway', 'strata'],
    finishes: ['stop', 'length', 'unlogged', 'error'],
  };
  const rows = [
    // Normal interactive chat turn
    [1700001000, 0, 0, 0, 0, 200, 8000, 300, 7500, 120, 3200, 400, 1280, 0, 'ok-1', 's1', 1500],
    // Successful embedding call (out=0, status=200) -> must NOT be zero_output
    [1700001010, 1, 1, 1, 0, 200, 12, 0, 0, 0, 50, null, null, 2, 'emb-ok', '', null],
    // Failed embedding call (status=500) -> still http_error
    [1700001020, 1, 1, 1, 0, 500, 0, 0, 0, 0, 1200, null, null, 3, 'emb-err', '', null],
    // Synthetic bench finish=length + curl 401 probe + gateway fallback dup
    [1700001030, 0, 2, 0, 1, 200, 8192, 256, 0, 0, 4100, 1800, 1320, 1, 'bench-1', '', null],
    [1700001040, 0, 3, 2, 0, 200, 4096, 256, 0, 0, 3100, 900, 1250, 1, 'eval-1', '', null],
    [1700001050, 2, 4, 3, 1, 401, 0, 0, 0, 0, 5, null, null, 2, 'probe-1', '', null],
  ].map((t) => decodeRecord(t, dict, INTERACTIVE));

  assert.equal(isEmbeddingModel('qwen/qwen3-embedding-0.6b'), true);
  assert.equal(isEmbeddingModel('mistral-5-nano-mxfp4'), false);
  assert.equal(rows[1].issue, 'ok');
  assert.equal(rows[2].issue, 'http_error');
  assert.equal(isSyntheticTraffic(rows[3]), true);
  assert.equal(isSyntheticTraffic(rows[4]), true);
  assert.equal(isSyntheticTraffic(rows[5]), true);
  assert.equal(isSyntheticTraffic(rows[0]), false);
  assert.equal(fmtFinishLabel('unlogged'), 'Not reported');
  assert.equal(fmtFinishLabel('stop'), 'stop');

  const scoped = buildReliabilityReport(rows, { excludeSynthetic: true });
  assert.equal(scoped.syntheticCount, 3);
  assert.equal(scoped.interactiveCount, 3);
  assert.equal(scoped.total, 3);
  assert.equal(scoped.counts.truncated, 0);
  assert.equal(scoped.counts.zero_output, 0);
  assert.equal(scoped.counts.http_error, 1);

  const cleanCandidates = listCandidatePairs(rows);
  assert.deepEqual(
    cleanCandidates.map((c) => c.id),
    ['mistral-5-nano-mxfp4::basalt']
  );

  const cmp = buildModelComparison(rows, [], COST);
  assert.equal(cmp.candidates.length, 1);
  assert.equal(cmp.hiddenCandidates.length, 3);
  assert.equal(cmp.items[0].id, 'mistral-5-nano-mxfp4::basalt');

  const cmpAll = buildModelComparison(rows, [], COST, { includeNoise: true });
  assert.equal(cmpAll.candidates.length, 4);
});

test('hideNoise hides none/unknown/python noise unless a harness or model is explicitly selected', () => {
  const rows = [
    { client: 'vibe', model: 'mistral-5-nano-mxfp4', status: 200, issue: 'ok', interactive: true },
    { client: 'none', model: 'mistral-5-nano-mxfp4', status: 200, issue: 'ok', interactive: false },
    { client: 'unknown', model: 'qwen3-coder-32b-q4', status: 200, issue: 'ok', interactive: false },
    { client: 'python', model: 'qwen3-coder-32b-q4', status: 200, issue: 'ok', interactive: false },
    { client: 'Python', model: 'qwen3-coder-32b-q4', status: 200, issue: 'ok', interactive: false },
    { client: 'openai-python', model: 'qwen3-coder-32b-q4', status: 200, issue: 'ok', interactive: false },
    { client: 'curl', model: '-', status: 200, issue: 'ok', interactive: false },
    { client: 'vibe', model: 'unknown', status: 200, issue: 'ok', interactive: true },
    { client: 'vibe', model: 'none', status: 200, issue: 'ok', interactive: true },
  ];

  assert.equal(isNoiseRecord(rows[0]), false);
  for (const i of [1, 2, 3, 4, 5, 6, 7, 8]) assert.equal(isNoiseRecord(rows[i]), true, `row ${i}`);
  assert.equal(isNoiseRecord(null), false);

  const base = { cls: 'all', model: '', client: '', engine: '', status: 'all', session: '' };
  assert.equal(filterBase(rows, { ...base, hideNoise: false }).length, rows.length);
  assert.deepEqual(
    filterBase(rows, { ...base, hideNoise: true }).map((r) => r.client),
    ['vibe']
  );

  // Explicit selections override noise hiding for the selected dimension.
  assert.equal(filterBase(rows, { ...base, client: 'python', hideNoise: true }).length, 1);
  assert.equal(filterBase(rows, { ...base, client: 'none', hideNoise: true }).length, 1);
  assert.equal(filterBase(rows, { ...base, model: '-', hideNoise: true }).length, 1);
  assert.equal(filterBase(rows, { ...base, model: 'unknown', hideNoise: true }).length, 1);
});
