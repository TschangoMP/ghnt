// Pure observability analytics engine — framework-free and unit-tested via `node --test`.

import { costFx, fmtIsoLocal, tzParts } from './format.js';

export const DEFAULT_INTERACTIVE = [
  'opencode',
  'hermes',
  'vibe',
  'claude',
  'codex',
  'cursor',
  'cline',
  'aider',
  'tau',
];

export const RANGE_SECONDS = {
  '1h': 3600,
  '24h': 86400,
  '7d': 7 * 86400,
  '14d': 14 * 86400,
  '30d': 30 * 86400,
  '90d': 90 * 86400,
  '1y': 365 * 86400,
};

export const CONTEXT_BINS = [
  { id: '0-8k', label: '0–8K', min: 0, max: 8192 },
  { id: '8-32k', label: '8–32K', min: 8192, max: 32768 },
  { id: '32-64k', label: '32–64K', min: 32768, max: 65536 },
  { id: '64-128k', label: '64–128K', min: 65536, max: 131072 },
  { id: '128k+', label: '128K+', min: 131072, max: Infinity },
];

export function quantile(arr, p) {
  if (!arr.length) return null;
  const s = arr.slice().sort((a, b) => a - b);
  const pos = (s.length - 1) * p;
  const lo = Math.floor(pos);
  const hi = Math.ceil(pos);
  return lo === hi ? s[lo] : s[lo] + (s[hi] - s[lo]) * (pos - lo);
}

const EMBEDDING_MODEL_RE =
  /(?:^|[/_:-])(?:embed(?:ding)?s?|rerank(?:er)?)(?:[/_:-]|$)|bge-|e5-|nomic-embed|text-embedding|mxbai-embed|snowflake-arctic-embed/i;

export function isEmbeddingModel(model) {
  return EMBEDDING_MODEL_RE.test(String(model || ''));
}

const SYNTHETIC_CLIENTS = new Set(['none', 'eval', 'evals', 'bench', 'benchmark', 'curl', 'unknown']);

export function isSyntheticTraffic(rec) {
  if (!rec) return false;
  if (rec.interactive) return false;
  const c = String(rec.client || '').trim().toLowerCase();
  return SYNTHETIC_CLIENTS.has(c) || c.startsWith('sim:') || c.startsWith('ghnt-bench');
}

const NOISE_CLIENTS = new Set(['none', 'unknown', 'python', 'openai-python']);
const NOISE_MODELS = new Set(['none', 'unknown', '-']);

export function isNoiseRecord(rec) {
  if (!rec) return false;
  const c = String(rec.client || '').trim().toLowerCase();
  const m = String(rec.model || '').trim().toLowerCase();
  return NOISE_CLIENTS.has(c) || NOISE_MODELS.has(m);
}

export function fmtFinishLabel(finish) {
  const raw = String(finish || '').trim();
  if (!raw || raw.toLowerCase() === 'unlogged') return 'Not reported';
  return raw;
}

export function classifyIssue(rec) {
  if (rec.status !== 200) return 'http_error';
  const fin = (rec.finish || '').toLowerCase();
  if (fin === 'length' || fin === 'max_tokens') return 'truncated';
  if (fin.includes('disconnect') || fin.includes('abort') || fin.includes('cancel')) {
    return 'disconnect';
  }
  if (fin.includes('error') || fin.includes('fail') || fin.includes('timeout')) {
    return 'upstream_error';
  }
  if (rec.out === 0 && !isEmbeddingModel(rec.model)) return 'zero_output';
  return 'ok';
}

export function decodeRecord(r, dict, interactiveSet) {
  const client = dict.clients?.[r[2]] || 'unknown';
  const rawTtfaMs = r.length > 16 ? r[16] : null;
  const inp = Number(r[6]) || 0;
  const out = Number(r[7]) || 0;
  const cached = Number(r[8]) || 0;
  const reasoning = Number(r[9]) || 0;
  const durS = r[10] != null ? r[10] / 1000 : null;
  const ttftS = r[11] != null ? r[11] / 1000 : null;
  const decode = r[12] != null ? r[12] / 10 : null;
  const ttfaS = rawTtfaMs != null ? rawTtfaMs / 1000 : null;
  const ttfaMeasured = rawTtfaMs != null;
  const fresh = Math.max(0, inp - cached);
  const finish = dict.finishes?.[r[13]] || 'unlogged';
  const trace = r[14] || '';
  const session = r[15] || '';
  const status = Number(r[5]) || 0;

  let estTtfaS = ttfaS;
  if (estTtfaS == null && ttftS != null && ttftS >= 0) {
    if (reasoning > 0 && decode != null && decode > 0) {
      estTtfaS = ttftS + reasoning / decode;
    } else if (reasoning === 0) {
      estTtfaS = ttftS;
    }
  }

  const prefillTps = fresh >= 128 && ttftS != null && ttftS > 0.05 ? fresh / ttftS : null;
  const cacheRate = inp > 0 ? cached / inp : null;
  const rec = {
    ts: Number(r[0]) || 0,
    model: dict.models?.[r[1]] || 'unknown',
    client,
    engine: dict.engines?.[r[3]] || 'unknown',
    via: dict.vias?.[r[4]] || 'unknown',
    status,
    inp,
    out,
    cached,
    fresh,
    reasoning,
    answer: Math.max(0, out - reasoning),
    total: inp + out,
    durS,
    ttftS,
    ttfaS,
    estTtfaS,
    ttfaMeasured,
    decode,
    prefillTps,
    cacheRate,
    finish,
    trace,
    session,
    interactive: interactiveSet ? interactiveSet.has(client) : DEFAULT_INTERACTIVE.includes(client),
    issue: 'ok',
    key: '',
  };
  rec.issue = classifyIssue(rec);
  rec.key = trace
    ? `${rec.ts}:${trace}`
    : `${rec.ts}:${rec.model}:${rec.client}:${rec.inp}:${rec.out}:${rec.status}`;
  return rec;
}

export function estCloudMoney(rec, cost) {
  const m = cost?.mappings?.[rec.model];
  if (!m) return null;
  const usd = (rec.fresh * m.in + rec.cached * m.cached + rec.out * m.out) / 1e6;
  return usd * costFx(cost);
}

export function rangeBounds(range, refTs, customSince = null, customUntil = null) {
  if (customSince != null && customUntil != null && customUntil > customSince) {
    const span = customUntil - customSince;
    return {
      start: customSince,
      end: customUntil,
      prevStart: customSince - span,
      prevEnd: customSince,
      secs: span,
      custom: true,
    };
  }
  const secs = RANGE_SECONDS[range];
  if (!secs) {
    return {
      start: -Infinity,
      end: Infinity,
      prevStart: -Infinity,
      prevEnd: -Infinity,
      secs: null,
      custom: false,
    };
  }
  return {
    start: refTs - secs,
    end: refTs,
    prevStart: refTs - 2 * secs,
    prevEnd: refTs - secs,
    secs,
    custom: false,
  };
}

export function filterBase(rows, f) {
  return rows.filter((r) => {
    if (f.cls === 'interactive' && !r.interactive) return false;
    if (f.cls === 'non-interactive' && r.interactive) return false;
    if (f.model && r.model !== f.model) return false;
    if (f.client && r.client !== f.client) return false;
    if (f.engine && r.engine !== f.engine) return false;
    if (f.session && r.session !== f.session) return false;
    if (f.status === 'ok' && r.status !== 200) return false;
    if (f.status === 'err' && r.status === 200) return false;
    if (f.status === 'issues' && r.issue === 'ok') return false;
    if (f.status === 'truncated' && r.issue !== 'truncated') return false;
    // Noise hiding yields to an explicit harness/model selection.
    if (f.hideNoise && !f.client && !f.model && isNoiseRecord(r)) return false;
    return true;
  });
}

export function summarize(rows, cost) {
  let inp = 0;
  let out = 0;
  let cached = 0;
  let reasoning = 0;
  let errs = 0;
  let durSum = 0;
  let cloudMoney = 0;
  let cloudMappedTok = 0;
  let cacheSaveMoney = 0;
  let ttfaMeasuredN = 0;
  const issues = {
    ok: 0,
    http_error: 0,
    truncated: 0,
    disconnect: 0,
    upstream_error: 0,
    zero_output: 0,
  };
  const decs = [];
  const pres = [];
  const ttfts = [];
  const ttfas = [];
  const thinkS = [];
  const answerS = [];
  const totalTurns = [];

  for (const r of rows) {
    inp += r.inp;
    out += r.out;
    cached += r.cached;
    reasoning += r.reasoning;
    if (r.status !== 200) errs += 1;
    issues[r.issue] = (issues[r.issue] || 0) + 1;
    if (r.durS != null && r.durS > 0) durSum += r.durS;
    if (r.decode != null && r.decode > 0 && r.out > 1) decs.push(r.decode);
    if (r.ttftS != null && r.ttftS >= 0) ttfts.push(r.ttftS);
    if (r.estTtfaS != null) {
      ttfas.push(r.estTtfaS);
      if (r.ttfaMeasured) ttfaMeasuredN += 1;
    }
    if (r.prefillTps != null) pres.push(r.prefillTps);

    // Phase anatomy per turn
    if (r.ttftS != null && r.durS != null && r.durS >= r.ttftS) {
      const readPhase = r.ttftS;
      const genTotal = Math.max(0, r.durS - readPhase);
      let thinkPhase = 0;
      let ansPhase = genTotal;
      if (r.ttfaMeasured && r.ttfaS != null && r.ttfaS >= readPhase) {
        thinkPhase = Math.min(genTotal, Math.max(0, r.ttfaS - readPhase));
        ansPhase = Math.max(0, genTotal - thinkPhase);
      } else if (r.out > 0 && r.reasoning > 0) {
        const share = Math.min(1, r.reasoning / r.out);
        thinkPhase = genTotal * share;
        ansPhase = genTotal - thinkPhase;
      }
      thinkS.push(thinkPhase);
      answerS.push(ansPhase);
      totalTurns.push(r.durS);
    }

    const ce = estCloudMoney(r, cost);
    if (ce != null) {
      cloudMoney += ce;
      cloudMappedTok += r.total;
      const m = cost?.mappings?.[r.model];
      if (m && r.cached > 0 && m.in > m.cached) {
        cacheSaveMoney += ((r.cached * (m.in - m.cached)) / 1e6) * costFx(cost);
      }
    }
  }

  const total = inp + out;
  const silentCount = issues.truncated + issues.disconnect + issues.upstream_error + issues.zero_output;
  const ttfaN = ttfas.length;
  const ttfaProvenance =
    ttfaN === 0
      ? 'none'
      : ttfaMeasuredN === ttfaN
        ? 'measured'
        : ttfaMeasuredN > 0
          ? 'mix'
          : 'modeled';

  return {
    reqs: rows.length,
    errs,
    ok: rows.length - errs,
    silentIssues: silentCount,
    totalIssues: errs + silentCount,
    issues,
    inp,
    out,
    cached,
    fresh: Math.max(0, inp - cached),
    reasoning,
    answer: Math.max(0, out - reasoning),
    total,
    cacheRate: inp > 0 ? cached / inp : null,
    reasonRate: out > 0 ? reasoning / out : null,
    decP50: quantile(decs, 0.5),
    decP95: quantile(decs, 0.95),
    decN: decs.length,
    preP50: quantile(pres, 0.5),
    preP95: quantile(pres, 0.95),
    preN: pres.length,
    ttftP50: quantile(ttfts, 0.5),
    ttftP95: quantile(ttfts, 0.95),
    ttfaP50: quantile(ttfas, 0.5),
    ttfaP95: quantile(ttfas, 0.95),
    ttfaN,
    ttfaMeasuredN,
    ttfaProvenance,
    thinkP50: quantile(thinkS, 0.5),
    thinkP95: quantile(thinkS, 0.95),
    answerP50: quantile(answerS, 0.5),
    answerP95: quantile(answerS, 0.95),
    turnP50: quantile(totalTurns, 0.5),
    turnP95: quantile(totalTurns, 0.95),
    durS: durSum,
    cloudMoney: cloudMappedTok > 0 ? cloudMoney : null,
    cacheSaveMoney: cloudMappedTok > 0 ? cacheSaveMoney : null,
    cloudMappedShare: total > 0 ? cloudMappedTok / total : 0,
    blendedCloudPer1M: cloudMappedTok > 0 ? (cloudMoney / cloudMappedTok) * 1e6 : null,
  };
}

export function effectiveBucketMode(bucketPref, range, bounds) {
  if (bucketPref && bucketPref !== 'auto') return bucketPref;
  if (bounds?.secs != null) {
    if (bounds.secs <= 3 * 3600) return '5m';
    if (bounds.secs <= 3 * 86400) return 'hour';
    if (bounds.secs <= 45 * 86400) return 'day';
    if (bounds.secs <= 120 * 86400) return 'week';
    return 'month';
  }
  if (range === '1h') return '5m';
  if (range === '24h') return 'hour';
  if (range === '1y') return 'month';
  if (range === '90d') return 'week';
  return 'day';
}

export function buildBuckets(rows, bounds, bucketPref, range, tz, cost = null) {
  const mode = effectiveBucketMode(bucketPref, range, bounds);
  const stepS =
    mode === '5m'
      ? 300
      : mode === 'hour'
        ? 3600
        : mode === 'week'
          ? 7 * 86400
          : mode === 'month'
            ? 30 * 86400
            : 86400;

  let startTs;
  let endTs;
  if (Number.isFinite(bounds.start) && Number.isFinite(bounds.end)) {
    startTs = Math.floor(bounds.start / stepS) * stepS;
    endTs = Math.floor(bounds.end / stepS) * stepS;
  } else if (rows.length) {
    startTs = Math.floor(rows[0].ts / stepS) * stepS;
    endTs = Math.floor(rows[rows.length - 1].ts / stepS) * stepS;
  } else {
    return { mode, stepS, list: [] };
  }

  // Cap bucket count so very wide spans with 5m/hour mode stay fast & legible
  const maxBuckets = 360;
  let effStep = stepS;
  if ((endTs - startTs) / effStep > maxBuckets) {
    effStep = Math.ceil((endTs - startTs) / maxBuckets / stepS) * stepS;
  }

  const map = new Map();
  const makeBucket = (ts) => {
    const p = tzParts(ts, tz);
    const label =
      effStep < 86400
        ? `${p.month}-${p.day} ${p.hour}:${p.minute}`
        : `${p.year}-${p.month}-${p.day}`;
    return {
      ts,
      label,
      inp: 0,
      out: 0,
      cached: 0,
      fresh: 0,
      reasoning: 0,
      answer: 0,
      total: 0,
      reqs: 0,
      errs: 0,
      issues: 0,
      silentIssues: 0,
      silentTrunc: 0,
      silentDisc: 0,
      silentOther: 0,
      cloudMoney: 0,
      cloudMappedTok: 0,
      durS: 0,
      interactiveTok: 0,
      nonInteractiveTok: 0,
      interactiveReqs: 0,
      nonInteractiveReqs: 0,
      byModel: {},
      byClient: {},
      byEngine: {},
      decs: [],
      pres: [],
      ttfts: [],
      ttfas: [],
    };
  };

  for (let t = startTs; t <= endTs; t += effStep) {
    map.set(t, makeBucket(t));
  }

  for (const r of rows) {
    const t = Math.floor(r.ts / effStep) * effStep;
    let b = map.get(t);
    if (!b) {
      b = makeBucket(t);
      map.set(t, b);
    }
    b.inp += r.inp;
    b.out += r.out;
    b.cached += r.cached;
    b.fresh += r.fresh;
    b.reasoning += r.reasoning;
    b.answer += r.answer;
    b.total += r.total;
    b.reqs += 1;
    if (r.status !== 200) b.errs += 1;
    if (r.issue !== 'ok') b.issues += 1;
    if (r.issue !== 'ok' && r.issue !== 'http_error') {
      b.silentIssues += 1;
      if (r.issue === 'truncated') b.silentTrunc += 1;
      else if (r.issue === 'disconnect') b.silentDisc += 1;
      else b.silentOther += 1;
    }
    if (r.durS != null && r.durS > 0) b.durS += r.durS;
    if (r.interactive) {
      b.interactiveTok += r.total;
      b.interactiveReqs += 1;
    } else {
      b.nonInteractiveTok += r.total;
      b.nonInteractiveReqs += 1;
    }
    if (cost) {
      const ce = estCloudMoney(r, cost);
      if (ce != null) {
        b.cloudMoney += ce;
        b.cloudMappedTok += r.total;
      }
    }
    b.byModel[r.model] = (b.byModel[r.model] || 0) + r.total;
    b.byClient[r.client] = (b.byClient[r.client] || 0) + r.total;
    b.byEngine[r.engine] = (b.byEngine[r.engine] || 0) + r.total;
    if (r.decode != null && r.decode > 0 && r.out > 1) b.decs.push(r.decode);
    if (r.prefillTps != null) b.pres.push(r.prefillTps);
    if (r.ttftS != null && r.ttftS >= 0) b.ttfts.push(r.ttftS);
    if (r.estTtfaS != null) b.ttfas.push(r.estTtfaS);
  }

  const list = Array.from(map.values()).sort((a, b) => a.ts - b.ts);
  for (const b of list) {
    b.decP50 = quantile(b.decs, 0.5);
    b.decP95 = quantile(b.decs, 0.95);
    b.preP50 = quantile(b.pres, 0.5);
    b.preP95 = quantile(b.pres, 0.95);
    b.ttftP50 = quantile(b.ttfts, 0.5);
    b.ttftP95 = quantile(b.ttfts, 0.95);
    b.ttfaP50 = quantile(b.ttfas, 0.5);
    b.ttfaP95 = quantile(b.ttfas, 0.95);
    b.cachePct = b.inp > 0 ? (b.cached / b.inp) * 100 : null;
    b.blendedPer1M = b.cloudMappedTok > 0 ? (b.cloudMoney / b.cloudMappedTok) * 1e6 : null;
  }

  return { mode, stepS: effStep, list };
}

export function buildSparklines(buckets) {
  return {
    tokens: buckets.map((b) => b.total),
    reqs: buckets.map((b) => b.reqs),
    cache: buckets.map((b) => b.cachePct ?? 0),
    cost: buckets.map((b) => (b.cloudMappedTok > 0 ? b.cloudMoney : 0)),
    blended: buckets.map((b) => b.blendedPer1M ?? 0),
    decode: buckets.map((b) => b.decP50 ?? 0),
    prefill: buckets.map((b) => b.preP50 ?? 0),
    ttfa: buckets.map((b) => b.ttfaP50 ?? 0),
    reason: buckets.map((b) => (b.out > 0 ? (b.reasoning / b.out) * 100 : 0)),
  };
}

export function buildRanking(rows, dim, cost) {
  const map = new Map();
  let grandTotal = 0;
  for (const r of rows) {
    const k = dim === 'models' ? r.model : dim === 'clients' ? r.client : r.engine;
    let g = map.get(k);
    if (!g) {
      g = {
        key: k,
        reqs: 0,
        errs: 0,
        issues: 0,
        inp: 0,
        out: 0,
        cached: 0,
        reasoning: 0,
        total: 0,
        durS: 0,
        cloudMoney: 0,
        hasCloud: false,
        decs: [],
      };
      map.set(k, g);
    }
    g.reqs += 1;
    if (r.status !== 200) g.errs += 1;
    if (r.issue !== 'ok') g.issues += 1;
    g.inp += r.inp;
    g.out += r.out;
    g.cached += r.cached;
    g.reasoning += r.reasoning;
    g.total += r.total;
    grandTotal += r.total;
    if (r.durS != null && r.durS > 0) g.durS += r.durS;
    if (r.decode != null && r.decode > 0 && r.out > 1) g.decs.push(r.decode);
    const ce = estCloudMoney(r, cost);
    if (ce != null) {
      g.cloudMoney += ce;
      g.hasCloud = true;
    }
  }
  return Array.from(map.values())
    .map((g) => ({
      ...g,
      share: grandTotal > 0 ? g.total / grandTotal : 0,
      cacheRate: g.inp > 0 ? g.cached / g.inp : null,
      decP50: quantile(g.decs, 0.5),
    }))
    .sort((a, b) => b.total - a.total);
}

export function buildMatrix(rows, cost) {
  const map = new Map();
  for (const r of rows) {
    const key = `${r.model}\0${r.client}\0${r.engine}`;
    let g = map.get(key);
    if (!g) {
      g = {
        key,
        model: r.model,
        client: r.client,
        engine: r.engine,
        reqs: 0,
        errs: 0,
        issues: 0,
        inp: 0,
        out: 0,
        cached: 0,
        reasoning: 0,
        total: 0,
        durS: 0,
        cloudMoney: 0,
        hasCloud: false,
        decs: [],
        ttfts: [],
      };
      map.set(key, g);
    }
    g.reqs += 1;
    if (r.status !== 200) g.errs += 1;
    if (r.issue !== 'ok') g.issues += 1;
    g.inp += r.inp;
    g.out += r.out;
    g.cached += r.cached;
    g.reasoning += r.reasoning;
    g.total += r.total;
    if (r.durS != null && r.durS > 0) g.durS += r.durS;
    if (r.decode != null && r.decode > 0 && r.out > 1) g.decs.push(r.decode);
    if (r.ttftS != null && r.ttftS >= 0) g.ttfts.push(r.ttftS);
    const ce = estCloudMoney(r, cost);
    if (ce != null) {
      g.cloudMoney += ce;
      g.hasCloud = true;
    }
  }
  return Array.from(map.values()).map((g) => ({
    ...g,
    cacheRate: g.inp > 0 ? g.cached / g.inp : null,
    decP50: quantile(g.decs, 0.5),
    ttftP50: quantile(g.ttfts, 0.5),
  }));
}

export function buildHeatmap(rows, tz) {
  const dayNames = ['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'];
  const dayIdxMap = { Mon: 0, Tue: 1, Wed: 2, Thu: 3, Fri: 4, Sat: 5, Sun: 6 };
  const cells = Array.from({ length: 7 }, (_, d) =>
    Array.from({ length: 24 }, (_, h) => ({
      d,
      h,
      day: dayNames[d],
      tokens: 0,
      reqs: 0,
      inp: 0,
      cached: 0,
    }))
  );
  for (const r of rows) {
    const p = tzParts(r.ts, tz);
    // Use calendar day-of-week via UTC date of local y/m/d so locale weekday names don't fail
    const utcDow = new Date(Date.UTC(p.y, p.mo - 1, p.d)).getUTCDay();
    const d = (utcDow + 6) % 7; // Mon=0..Sun=6
    const h = p.h;
    const c = cells[d]?.[h];
    if (!c) continue;
    c.tokens += r.total;
    c.reqs += 1;
    c.inp += r.inp;
    c.cached += r.cached;
  }
  return { days: dayNames, dayIdxMap, cells };
}

// Flagship View #1: Agent Session Explorer
export function groupSessions(rows, cost, idleGapS = 600) {
  const sorted = rows.slice().sort((a, b) => a.ts - b.ts);
  const explicit = new Map();
  const inferredBuckets = new Map();
  const inferredSessions = [];

  for (const r of sorted) {
    if (r.session) {
      let arr = explicit.get(r.session);
      if (!arr) {
        arr = [];
        explicit.set(r.session, arr);
      }
      arr.push(r);
    } else {
      const k = `${r.client}\0${r.model}`;
      let cur = inferredBuckets.get(k);
      if (!cur || r.ts - cur[cur.length - 1].ts > idleGapS) {
        cur = [];
        inferredBuckets.set(k, cur);
        inferredSessions.push({ id: `inferred:${r.client}:${r.ts}`, inferred: true, turns: cur });
      }
      cur.push(r);
    }
  }

  const allGroups = [];
  for (const [id, turns] of explicit.entries()) {
    allGroups.push({ id, inferred: false, turns });
  }
  for (const g of inferredSessions) {
    allGroups.push(g);
  }

  return allGroups
    .map((g) => {
      const turns = g.turns;
      let inp = 0;
      let out = 0;
      let cached = 0;
      let reasoning = 0;
      let durSum = 0;
      let errs = 0;
      let truncated = 0;
      let peakCtx = 0;
      let cloudMoney = 0;
      let hasCloud = false;
      const models = new Set();
      const engines = new Set();
      const decs = [];

      const turnRows = turns.map((r, idx) => {
        inp += r.inp;
        out += r.out;
        cached += r.cached;
        reasoning += r.reasoning;
        if (r.durS != null && r.durS > 0) durSum += r.durS;
        if (r.status !== 200) errs += 1;
        if (r.issue === 'truncated') truncated += 1;
        if (r.inp > peakCtx) peakCtx = r.inp;
        models.add(r.model);
        engines.add(r.engine);
        if (r.decode != null && r.decode > 0 && r.out > 1) decs.push(r.decode);
        const ce = estCloudMoney(r, cost);
        if (ce != null) {
          cloudMoney += ce;
          hasCloud = true;
        }
        return {
          turn: idx + 1,
          ts: r.ts,
          inp: r.inp,
          cached: r.cached,
          fresh: r.fresh,
          out: r.out,
          reasoning: r.reasoning,
          cachePct: r.inp > 0 ? (r.cached / r.inp) * 100 : null,
          ttftS: r.ttftS,
          ttfaS: r.estTtfaS,
          decode: r.decode,
          durS: r.durS,
          status: r.status,
          finish: r.finish,
          issue: r.issue,
          rec: r,
        };
      });

      const first = turns[0];
      const last = turns[turns.length - 1];
      return {
        id: g.id,
        shortId: g.id.length > 22 ? `${g.id.slice(0, 10)}…${g.id.slice(-8)}` : g.id,
        inferred: g.inferred,
        client: first.client,
        model: models.size === 1 ? first.model : `${first.model} (+${models.size - 1})`,
        primaryModel: first.model,
        engine: engines.size === 1 ? first.engine : `${first.engine} (+${engines.size - 1})`,
        startTs: first.ts,
        endTs: last.ts,
        wallS: Math.max(0, last.ts - first.ts),
        activeS: durSum,
        turnCount: turns.length,
        inp,
        out,
        cached,
        fresh: Math.max(0, inp - cached),
        reasoning,
        total: inp + out,
        peakCtx,
        cacheRate: inp > 0 ? cached / inp : null,
        decP50: quantile(decs, 0.5),
        cloudMoney: hasCloud ? cloudMoney : null,
        errs,
        truncated,
        turns: turnRows,
      };
    })
    .sort((a, b) => b.endTs - a.endTs);
}

// Flagship View #3: Context-Fill & Prefix-Cache-Miss Root-Cause
export function buildCacheDiagnostics(rows, cost) {
  const scatter = [];
  const offenders = [];
  const binAcc = CONTEXT_BINS.map((b) => ({
    ...b,
    reqs: 0,
    inp: 0,
    cached: 0,
    fresh: 0,
    ttfts: [],
    decs: [],
  }));

  for (const r of rows) {
    if (r.inp > 0) {
      const bin = binAcc.find((b) => r.inp >= b.min && r.inp < b.max) || binAcc[binAcc.length - 1];
      bin.reqs += 1;
      bin.inp += r.inp;
      bin.cached += r.cached;
      bin.fresh += r.fresh;
      if (r.ttftS != null && r.ttftS >= 0) bin.ttfts.push(r.ttftS);
      if (r.decode != null && r.decode > 0 && r.out > 1) bin.decs.push(r.decode);
    }

    if (r.inp > 0 && (r.ttftS != null || r.decode != null)) {
      scatter.push({
        inp: r.inp,
        fresh: r.fresh,
        cached: r.cached,
        cachePct: r.inp > 0 ? (r.cached / r.inp) * 100 : 0,
        ttftS: r.ttftS,
        decode: r.decode,
        model: r.model,
        client: r.client,
        rec: r,
      });
    }

    const cachePct = r.inp > 0 ? r.cached / r.inp : 1;
    if (r.fresh >= 1024 && cachePct < 0.7) {
      const m = cost?.mappings?.[r.model];
      const wastedCloud = m ? ((r.fresh * Math.max(0, m.in - m.cached)) / 1e6) * costFx(cost) : null;
      offenders.push({
        rec: r,
        fresh: r.fresh,
        inp: r.inp,
        cachePct: cachePct * 100,
        ttftS: r.ttftS,
        wastedCloud,
      });
    }
  }

  offenders.sort((a, b) => b.fresh - a.fresh);

  const bins = binAcc.map((b) => ({
    id: b.id,
    label: b.label,
    reqs: b.reqs,
    cacheRate: b.inp > 0 ? b.cached / b.inp : null,
    avgFresh: b.reqs > 0 ? b.fresh / b.reqs : 0,
    ttftP50: quantile(b.ttfts, 0.5),
    decP50: quantile(b.decs, 0.5),
  }));

  const totalFresh = rows.reduce((s, r) => s + r.fresh, 0);
  const missFresh = offenders.reduce((s, o) => s + o.fresh, 0);

  return {
    scatter,
    bins,
    offenders: offenders.slice(0, 40),
    offenderCount: offenders.length,
    missFreshShare: totalFresh > 0 ? missFresh / totalFresh : 0,
  };
}

const PROXY_FALLBACK_ENGINES = new Set(['gateway', 'proxy', 'unknown', 'strata']);

// Flagship View #4: Side-by-Side Model / Quant A/B Comparison
export function listCandidatePairs(rows, { includeNoise = false } = {}) {
  const map = new Map();
  for (const r of rows) {
    const id = `${r.model}::${r.engine}`;
    let g = map.get(id);
    if (!g) {
      g = { id, model: r.model, engine: r.engine, reqs: 0, total: 0, genReqs: 0 };
      map.set(id, g);
    }
    g.reqs += 1;
    g.total += r.total;
    if (r.out > 0 || (r.decode != null && r.decode > 0)) {
      g.genReqs += 1;
    }
  }
  const all = Array.from(map.values()).sort((a, b) => b.reqs - a.reqs || b.total - a.total);

  // Track models that have at least one concrete inference engine with real generation turns
  const concreteModels = new Set();
  for (const g of all) {
    const mLow = String(g.model || '').trim().toLowerCase();
    const eLow = String(g.engine || '').trim().toLowerCase();
    if (mLow && mLow !== 'unknown' && !isEmbeddingModel(g.model) && g.genReqs > 0 && !PROXY_FALLBACK_ENGINES.has(eLow)) {
      concreteModels.add(g.model);
    }
  }

  const annotated = all.map((g) => {
    const mLow = String(g.model || '').trim().toLowerCase();
    const eLow = String(g.engine || '').trim().toLowerCase();
    const isUnknown = !mLow || mLow === 'unknown';
    const isEmbed = isEmbeddingModel(g.model);
    const noGen = g.genReqs === 0;
    const isProxyDup = PROXY_FALLBACK_ENGINES.has(eLow) && concreteModels.has(g.model);
    const noisy = isUnknown || isEmbed || noGen || isProxyDup;
    return { ...g, noisy };
  });

  if (includeNoise) return annotated;
  const clean = annotated.filter((g) => !g.noisy);
  return clean.length > 0 ? clean : annotated;
}

export function buildModelComparison(rows, selectedIds, cost, { includeNoise = false } = {}) {
  const allCandidates = listCandidatePairs(rows, { includeNoise: true });
  const cleanCandidates = allCandidates.filter((c) => !c.noisy);
  const candidates = includeNoise || cleanCandidates.length === 0 ? allCandidates : cleanCandidates;
  const hiddenCandidates = cleanCandidates.length > 0 ? allCandidates.filter((c) => c.noisy) : [];
  const ids =
    selectedIds && selectedIds.length
      ? selectedIds.filter((id) => candidates.some((c) => c.id === id))
      : candidates.slice(0, 3).map((c) => c.id);
  const resolvedIds = ids.length ? ids : candidates.slice(0, 3).map((c) => c.id);

  const items = resolvedIds.map((id) => {
    const [model, engine] = id.split('::');
    const sub = rows.filter((r) => r.model === model && r.engine === engine);
    const sum = summarize(sub, cost);
    const ctxCurve = CONTEXT_BINS.map((b) => {
      const inBin = sub.filter((r) => r.inp >= b.min && r.inp < b.max);
      const decs = inBin.filter((r) => r.decode != null && r.decode > 0 && r.out > 1).map((r) => r.decode);
      const pres = inBin.filter((r) => r.prefillTps != null && r.prefillTps > 0).map((r) => r.prefillTps);
      const ttfts = inBin.filter((r) => r.ttftS != null && r.ttftS >= 0).map((r) => r.ttftS);
      return {
        id: b.id,
        label: b.label,
        n: inBin.length,
        decP50: quantile(decs, 0.5),
        preP50: quantile(pres, 0.5),
        preN: pres.length,
        ttftP50: quantile(ttfts, 0.5),
      };
    });
    const cloudPer1M = sum.cloudMoney != null && sum.total > 0 ? (sum.cloudMoney / sum.total) * 1e6 : null;
    return {
      id,
      model,
      engine,
      summary: sum,
      truncRate: sum.reqs > 0 ? sum.issues.truncated / sum.reqs : 0,
      errRate: sum.reqs > 0 ? sum.errs / sum.reqs : 0,
      issueRate: sum.reqs > 0 ? sum.totalIssues / sum.reqs : 0,
      cloudPer1M,
      ctxCurve,
    };
  });

  return { candidates, hiddenCandidates, selectedIds: resolvedIds, items };
}

// Flagship View #5: Reliability & Silent Failure Breakdown
export function buildReliabilityReport(rows, { excludeSynthetic = false } = {}) {
  let syntheticCount = 0;
  let interactiveCount = 0;
  const scoped = [];
  for (const r of rows) {
    if (isSyntheticTraffic(r)) {
      syntheticCount += 1;
      if (!excludeSynthetic) scoped.push(r);
    } else {
      interactiveCount += 1;
      scoped.push(r);
    }
  }

  const counts = {
    ok: 0,
    http_error: 0,
    truncated: 0,
    disconnect: 0,
    upstream_error: 0,
    zero_output: 0,
  };
  const byFinish = new Map();
  const bySource = new Map();
  const samples = [];

  for (const r of scoped) {
    counts[r.issue] = (counts[r.issue] || 0) + 1;
    const fk = `${r.status}:${r.finish}`;
    byFinish.set(fk, (byFinish.get(fk) || 0) + 1);

    const sk = `${r.model}\0${r.client}\0${r.engine}`;
    let g = bySource.get(sk);
    if (!g) {
      g = {
        key: sk,
        model: r.model,
        client: r.client,
        engine: r.engine,
        reqs: 0,
        httpErr: 0,
        truncated: 0,
        disconnect: 0,
        upstreamErr: 0,
        zeroOut: 0,
      };
      bySource.set(sk, g);
    }
    g.reqs += 1;
    if (r.issue === 'http_error') g.httpErr += 1;
    else if (r.issue === 'truncated') g.truncated += 1;
    else if (r.issue === 'disconnect') g.disconnect += 1;
    else if (r.issue === 'upstream_error') g.upstreamErr += 1;
    else if (r.issue === 'zero_output') g.zeroOut += 1;

    if (r.issue !== 'ok') samples.push(r);
  }

  samples.sort((a, b) => b.ts - a.ts);

  const sources = Array.from(bySource.values())
    .map((g) => {
      const issues = g.httpErr + g.truncated + g.disconnect + g.upstreamErr + g.zeroOut;
      return { ...g, issues, issueRate: g.reqs > 0 ? issues / g.reqs : 0 };
    })
    .filter((g) => g.issues > 0)
    .sort((a, b) => b.issues - a.issues);

  const finishes = Array.from(byFinish.entries())
    .map(([k, count]) => {
      const idx = k.indexOf(':');
      return { status: Number(k.slice(0, idx)), finish: k.slice(idx + 1), count };
    })
    .sort((a, b) => b.count - a.count);

  const total = scoped.length;
  const totalIssues = total - counts.ok;
  return {
    total,
    allTotal: rows.length,
    interactiveCount,
    syntheticCount,
    counts,
    totalIssues,
    cleanRate: total > 0 ? counts.ok / total : 1,
    sources,
    finishes,
    samples: samples.slice(0, 60),
  };
}

export function evaluateAlerts(summary, runtime, thresholds) {
  const alerts = [];
  if (!thresholds) return alerts;

  const hw = runtime?.active_models?.[0]?.hardware || runtime?.hardware || null;
  const gpus = hw?.gpus?.length
    ? hw.gpus
    : hw?.gpu_temp != null
      ? [{ index: 0, name: hw.gpu_name || 'GPU 0', temp: hw.gpu_temp }]
      : [];

  if (thresholds.maxGpuTemp > 0) {
    for (const g of gpus) {
      if (g.temp != null && g.temp >= thresholds.maxGpuTemp) {
        alerts.push({
          id: `thermal-${g.index}`,
          severity: g.temp >= thresholds.maxGpuTemp + 5 ? 'err' : 'warn',
          title: `GPU ${g.index} thermal alert (${g.temp}°C)`,
          detail: `${g.name || `GPU ${g.index}`} reached ${g.temp}°C (threshold ≥ ${thresholds.maxGpuTemp}°C).`,
        });
      }
    }
  }

  if (thresholds.minCachePct > 0 && summary.reqs >= 10 && summary.cacheRate != null) {
    const pct = summary.cacheRate * 100;
    if (pct < thresholds.minCachePct) {
      alerts.push({
        id: 'cache-floor',
        severity: 'warn',
        title: `Prefix cache hit dropped to ${pct.toFixed(1)}%`,
        detail: `Below your ${thresholds.minCachePct}% floor across ${summary.reqs} requests in window.`,
      });
    }
  }

  if (thresholds.maxBudget > 0 && summary.cloudMoney != null && summary.cloudMoney >= thresholds.maxBudget) {
    alerts.push({
      id: 'budget',
      severity: 'warn',
      title: `Est. cloud cost reached ${summary.cloudMoney.toFixed(2)}`,
      detail: `Estimated window cloud equivalent exceeds your ${thresholds.maxBudget.toFixed(2)} alert threshold.`,
    });
  }

  if (thresholds.maxTruncPct > 0 && summary.reqs >= 10) {
    const truncPct = (summary.issues.truncated / summary.reqs) * 100;
    if (truncPct >= thresholds.maxTruncPct) {
      alerts.push({
        id: 'truncation',
        severity: 'err',
        title: `High truncation rate (${truncPct.toFixed(1)}%)`,
        detail: `${summary.issues.truncated} HTTP-200 responses hit finish=length (threshold ≥ ${thresholds.maxTruncPct}%).`,
      });
    }
  }

  return alerts;
}

export function buildCsv(rows, cost, tz) {
  const header = [
    'timestamp',
    'model',
    'harness',
    'engine',
    'via',
    'status',
    'issue',
    'finish',
    'input_tokens',
    'cached_tokens',
    'fresh_tokens',
    'output_tokens',
    'reasoning_tokens',
    'duration_s',
    'ttft_s',
    'ttfa_s',
    'ttfa_measured',
    'decode_tps',
    'est_cloud_cost',
    'session_key',
    'trace_id',
  ];
  const cell = (v) => {
    const s = v == null ? '' : String(v);
    return /[",\n\r]/.test(s) ? `"${s.replace(/"/g, '""')}"` : s;
  };
  const lines = [header.join(',')];
  for (const r of rows) {
    const ce = estCloudMoney(r, cost);
    lines.push(
      [
        fmtIsoLocal(r.ts, tz),
        r.model,
        r.client,
        r.engine,
        r.via,
        r.status,
        r.issue,
        r.finish,
        r.inp,
        r.cached,
        r.fresh,
        r.out,
        r.reasoning,
        r.durS != null ? r.durS.toFixed(3) : '',
        r.ttftS != null ? r.ttftS.toFixed(3) : '',
        r.estTtfaS != null ? r.estTtfaS.toFixed(3) : '',
        r.ttfaMeasured ? 'true' : 'false',
        r.decode != null ? r.decode.toFixed(1) : '',
        ce != null ? ce.toFixed(5) : '',
        r.session,
        r.trace,
      ]
        .map(cell)
        .join(',')
    );
  }
  return lines.join('\n') + '\n';
}

export const EXPLORE_PALETTE = [
  'var(--c0)',
  'var(--c1)',
  'var(--c2)',
  'var(--c3)',
  'var(--c4)',
  'var(--c5)',
  'var(--c6)',
  'var(--c7)',
];

function dimKey(r, dim) {
  switch (dim) {
    case 'model':
      return r.model || 'unknown';
    case 'client':
      return r.client || 'unknown';
    case 'engine':
      return r.engine || 'unknown';
    case 'finish':
      return r.finish || 'unlogged';
    case 'session':
      return r.session || '(no session)';
    case 'class':
      return r.interactive ? 'Interactive' : 'Batch';
    case 'issue':
      return r.issue || 'ok';
    default:
      return r.model || 'unknown';
  }
}

function recordAdditiveValue(r, metric, cost) {
  switch (metric) {
    case 'tokens':
      return r.total;
    case 'cloud':
      return estCloudMoney(r, cost) ?? 0;
    case 'reqs':
      return 1;
    case 'fresh':
      return r.fresh;
    case 'cached':
      return r.cached;
    case 'output':
      return r.out;
    case 'reasoning':
      return r.reasoning;
    case 'errors':
      return r.issue !== 'ok' ? 1 : 0;
    default:
      return r.total;
  }
}

// OpenRouter-style Explore Ad-Hoc Pivot Query Builder + Min/Max/Avg/Sum/Current/% table
export function buildExploreSeries(rows, bounds, opts, cost, tz) {
  const metric = opts.metric || 'tokens';
  const groupBy = opts.groupBy || 'model';
  const subgroupBy = opts.subgroupBy && opts.subgroupBy !== groupBy ? opts.subgroupBy : '';
  const rollup = opts.rollup || 'auto';
  const topN = opts.topN ?? 10;
  const rankBy = opts.rankBy || 'sum';
  const isRate = metric === 'decode' || metric === 'ttft' || metric === 'cache_pct';

  const effMode = effectiveBucketMode(rollup, opts.range || '24h', bounds);
  const stepS =
    effMode === '5m'
      ? 300
      : effMode === 'hour'
        ? 3600
        : effMode === 'week'
          ? 7 * 86400
          : effMode === 'month'
            ? 30 * 86400
            : 86400;

  let startTs;
  let endTs;
  if (Number.isFinite(bounds.start) && Number.isFinite(bounds.end)) {
    startTs = Math.floor(bounds.start / stepS) * stepS;
    endTs = Math.floor(bounds.end / stepS) * stepS;
  } else if (rows.length) {
    startTs = Math.floor(rows[0].ts / stepS) * stepS;
    endTs = Math.floor(rows[rows.length - 1].ts / stepS) * stepS;
  } else {
    return {
      isRate,
      stepS,
      timestamps: [],
      labels: [],
      series: [],
      data: [[]],
      tableRows: [],
      grandTotal: 0,
    };
  }

  const maxBuckets = 240;
  let effStep = stepS;
  if ((endTs - startTs) / effStep > maxBuckets) {
    effStep = Math.ceil((endTs - startTs) / maxBuckets / stepS) * stepS;
  }

  const timestamps = [];
  const idxByTs = new Map();
  for (let t = startTs; t <= endTs; t += effStep) {
    idxByTs.set(t, timestamps.length);
    timestamps.push(t);
  }
  const nBuckets = timestamps.length;
  const labels = timestamps.map((t) => {
    const p = tzParts(t, tz);
    return effStep < 86400 ? `${p.month}-${p.day} ${p.hour}:${p.minute}` : `${p.year}-${p.month}-${p.day}`;
  });

  // Accumulate per series key across buckets
  const rawSeries = new Map();
  const ensureKey = (key) => {
    let entry = rawSeries.get(key);
    if (!entry) {
      entry = {
        key,
        sums: new Array(nBuckets).fill(0),
        inp: new Array(nBuckets).fill(0),
        cached: new Array(nBuckets).fill(0),
        samples: Array.from({ length: nBuckets }, () => []),
      };
      rawSeries.set(key, entry);
    }
    return entry;
  };

  for (const r of rows) {
    const t = Math.floor(r.ts / effStep) * effStep;
    const bIdx = idxByTs.get(t);
    if (bIdx == null) continue;
    const k = subgroupBy ? `${dimKey(r, groupBy)} · ${dimKey(r, subgroupBy)}` : dimKey(r, groupBy);
    const entry = ensureKey(k);
    if (metric === 'decode') {
      if (r.decode != null && r.decode > 0 && r.out > 1) entry.samples[bIdx].push(r.decode);
    } else if (metric === 'ttft') {
      if (r.ttftS != null && r.ttftS >= 0) entry.samples[bIdx].push(r.ttftS);
    } else if (metric === 'cache_pct') {
      entry.inp[bIdx] += r.inp;
      entry.cached[bIdx] += r.cached;
    } else {
      entry.sums[bIdx] += recordAdditiveValue(r, metric, cost);
    }
  }

  const evaluated = Array.from(rawSeries.values()).map((entry) => {
    const vals = new Array(nBuckets);
    const nonEmpty = [];
    let sum = 0;
    for (let i = 0; i < nBuckets; i++) {
      let v = null;
      if (metric === 'decode' || metric === 'ttft') {
        v = quantile(entry.samples[i], 0.5);
      } else if (metric === 'cache_pct') {
        v = entry.inp[i] > 0 ? (entry.cached[i] / entry.inp[i]) * 100 : null;
      } else {
        v = entry.sums[i];
      }
      vals[i] = v;
      if (v != null && (isRate || v > 0)) {
        nonEmpty.push(v);
        sum += v;
      }
    }
    const min = nonEmpty.length ? Math.min(...nonEmpty) : 0;
    const max = nonEmpty.length ? Math.max(...nonEmpty) : 0;
    const avg = nonEmpty.length ? sum / nonEmpty.length : 0;
    // Current period = latest bucket with data (or last bucket)
    let current = vals[nBuckets - 1] ?? 0;
    for (let i = nBuckets - 1; i >= 0; i--) {
      if (vals[i] != null && (isRate || vals[i] > 0)) {
        current = vals[i];
        break;
      }
    }
    return { key: entry.key, vals, min, max, avg, sum, current };
  });

  // Drop empty series
  const active = evaluated.filter((e) => (isRate ? e.max > 0 : e.sum > 0));

  const scoreOf = (e) => {
    if (rankBy === 'avg') return e.avg;
    if (rankBy === 'max') return e.max;
    if (rankBy === 'current') return e.current;
    return isRate ? e.avg : e.sum;
  };
  active.sort((a, b) => scoreOf(b) - scoreOf(a));

  const limit = topN > 0 ? topN : active.length;
  const kept = active.slice(0, limit);
  const rest = active.slice(limit);

  if (!isRate && rest.length > 0) {
    const otherVals = new Array(nBuckets).fill(0);
    for (const r of rest) {
      for (let i = 0; i < nBuckets; i++) otherVals[i] += r.vals[i] || 0;
    }
    const nonZero = otherVals.filter((v) => v > 0);
    const sum = nonZero.reduce((a, b) => a + b, 0);
    kept.push({
      key: 'Other',
      vals: otherVals,
      min: nonZero.length ? Math.min(...nonZero) : 0,
      max: nonZero.length ? Math.max(...nonZero) : 0,
      avg: nonZero.length ? sum / nonZero.length : 0,
      sum,
      current: otherVals[nBuckets - 1] || 0,
      isOther: true,
    });
  }

  const grandTotal = isRate ? 0 : kept.reduce((s, e) => s + e.sum, 0);
  const tableRows = kept.map((e, i) => ({
    key: e.key,
    color: e.isOther ? 'var(--c-other)' : EXPLORE_PALETTE[i % EXPLORE_PALETTE.length],
    min: e.min,
    max: e.max,
    avg: e.avg,
    sum: e.sum,
    current: e.current,
    sharePct: !isRate && grandTotal > 0 ? (e.sum / grandTotal) * 100 : null,
    isRate,
    isOther: Boolean(e.isOther),
  }));

  const series = tableRows.map((tr) => ({ label: tr.key, color: tr.color }));
  const data = [timestamps, ...kept.map((e) => e.vals)];

  return {
    isRate,
    stepS: effStep,
    timestamps,
    labels,
    series,
    data,
    tableRows,
    grandTotal,
  };
}

// OpenRouter-style Trends Movers (Models & Harnesses with % delta, New badge, and sparkline)
export function buildTrends(curRows, prevRows, dim, metric, buckets, cost) {
  const prop = dim === 'clients' ? 'client' : 'model';
  const curMap = new Map();
  const prevMap = new Map();

  for (const r of curRows) {
    const k = r[prop] || 'unknown';
    curMap.set(k, (curMap.get(k) || 0) + recordAdditiveValue(r, metric, cost));
  }
  for (const r of prevRows || []) {
    const k = r[prop] || 'unknown';
    prevMap.set(k, (prevMap.get(k) || 0) + recordAdditiveValue(r, metric, cost));
  }

  // Per-bucket sparkline for each entity in current window
  const bList = buckets?.list || [];
  const stepS = buckets?.stepS || 3600;
  const idxByTs = new Map(bList.map((b, i) => [b.ts, i]));
  const sparks = new Map();
  for (const r of curRows) {
    const k = r[prop] || 'unknown';
    const bIdx = idxByTs.get(Math.floor(r.ts / stepS) * stepS);
    if (bIdx == null) continue;
    let arr = sparks.get(k);
    if (!arr) {
      arr = new Array(bList.length).fill(0);
      sparks.set(k, arr);
    }
    arr[bIdx] += recordAdditiveValue(r, metric, cost);
  }

  const keys = new Set([...curMap.keys()]);
  return Array.from(keys)
    .map((key) => {
      const cur = curMap.get(key) || 0;
      const prev = prevMap.get(key) || 0;
      const isNew = prev <= 0 && cur > 0;
      const pctChange = prev > 0 ? ((cur - prev) / prev) * 100 : null;
      return {
        key,
        cur,
        prev,
        delta: cur - prev,
        isNew,
        pctChange,
        spark: sparks.get(key) || [],
      };
    })
    .filter((item) => item.cur > 0)
    .sort((a, b) => b.delta - a.delta || b.cur - a.cur);
}

export function computeRollingRecent(allRows, nowTs) {
  const cut5m = nowTs - 300;
  const cut60s = nowTs - 60;
  let reqs5m = 0;
  let prompt5m = 0;
  let output5m = 0;
  let reqs60s = 0;
  let tokens60s = 0;
  for (let i = allRows.length - 1; i >= 0; i--) {
    const r = allRows[i];
    if (r.ts < cut5m) break;
    reqs5m += 1;
    prompt5m += r.inp;
    output5m += r.out;
    if (r.ts >= cut60s) {
      reqs60s += 1;
      tokens60s += r.total;
    }
  }
  const tokens5m = prompt5m + output5m;
  return {
    window_s: 300,
    reqs_60s: reqs60s,
    tokens_60s: tokens60s,
    reqs_5m: reqs5m,
    prompt_5m: prompt5m,
    output_5m: output5m,
    tokens_5m: tokens5m,
    tok_per_min_5m: Math.round((tokens5m / 5) * 10) / 10,
  };
}
