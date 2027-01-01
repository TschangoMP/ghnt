<script>
  import { fmtCompactMoney, fmtExact, fmtMoney, fmtNum, fmtRatePct } from '../lib/format.js';

  let { store } = $props();

  const cur = $derived(store.summary);
  const prev = $derived(store.prevSummary);
  const sp = $derived(store.sparklines);
  const cost = $derived(store.meta.cost);

  function deltaInfo(c, p, invertGood = false) {
    if (p == null || p === 0 || c == null || !Number.isFinite(p)) return null;
    const pct = ((c - p) / Math.abs(p)) * 100;
    if (!Number.isFinite(pct)) return null;
    if (Math.abs(pct) < 0.1) return { cls: 'flat', text: '0%' };
    const good = invertGood ? pct < 0 : pct > 0;
    const sign = pct > 0 ? '+' : '';
    const arrow = pct > 0 ? '↑' : '↓';
    return { cls: good ? 'up' : 'down', text: `${arrow} ${sign}${pct.toFixed(1)}%` };
  }

  // Straight-line sparkline + explicit square marks on isolated non-zero points
  function buildSpark(vals) {
    const W = 76;
    const H = 26;
    if (!vals || !vals.length) return { d: '', isolated: [] };
    const max = Math.max(...vals);
    const min = Math.min(...vals, 0);
    const span = max - min > 1e-9 ? max - min : 1;
    const padX = 3;
    const padY = 4;
    const innerH = H - padY * 2;
    const step = vals.length > 1 ? (W - padX * 2) / (vals.length - 1) : 0;

    const pts = vals.map((v, i) => ({
      v,
      x: vals.length > 1 ? padX + i * step : W / 2,
      y: max === 0 && min === 0 ? H - padY : padY + innerH - ((v - min) / span) * innerH,
    }));

    const d = pts.length > 1
      ? pts.map((p, i) => `${i === 0 ? 'M' : 'L'}${p.x.toFixed(1)},${p.y.toFixed(1)}`).join(' ')
      : '';

    const isolated = [];
    for (let i = 0; i < pts.length; i++) {
      const v = pts[i].v;
      if (v == null || v === 0) continue;
      const leftZero = i === 0 || !pts[i - 1].v;
      const rightZero = i === pts.length - 1 || !pts[i + 1].v;
      if (pts.length === 1 || (leftZero && rightZero)) {
        isolated.push({ x: pts[i].x, y: pts[i].y });
      }
    }
    return { d, isolated };
  }

  const cards = $derived(
    [
      {
        id: 'tokens',
        label: 'Tokens',
        tip: 'Total prompt and output tokens in the selected window',
        val: fmtNum(cur.total),
        left: `${fmtNum(cur.inp)} in`,
        right: `${fmtNum(cur.out)} out`,
        delta: deltaInfo(cur.total, prev?.total),
        color: 'var(--c0)',
        vals: sp.tokens,
      },
      {
        id: 'reqs',
        label: 'Requests',
        tip: 'Completed and failed requests in the selected window',
        val: fmtExact(cur.reqs),
        left:
          cur.totalIssues > 0
            ? `${fmtExact(cur.totalIssues)} ${cur.totalIssues === 1 ? 'issue' : 'issues'}`
            : `${fmtExact(store.sessions.length)} ${store.sessions.length === 1 ? 'session' : 'sessions'}`,
        leftErr: cur.totalIssues > 0,
        right: '',
        delta: deltaInfo(cur.reqs, prev?.reqs),
        color: 'var(--c1)',
        vals: sp.reqs,
      },
      {
        id: 'cache',
        label: 'Cache hit',
        tip: 'Measured share of prompt tokens served from prefix cache',
        val: fmtRatePct(cur.cacheRate),
        left: `${fmtNum(cur.cached)} cached`,
        right: '',
        delta: deltaInfo(cur.cacheRate, prev?.cacheRate),
        color: 'var(--phase-cache)',
        vals: sp.cache,
      },
      {
        id: 'cost',
        label: 'Est. cloud cost',
        tip: `Estimated cloud API equivalent from reference rates (${(cur.cloudMappedShare * 100).toFixed(0)}% of tokens mapped). Local inference has no API charge.`,
        val: cur.cloudMoney != null ? fmtMoney(cur.cloudMoney, cost) : '—',
        left:
          cur.cloudMoney != null
            ? cur.cloudMappedShare >= 0.995
              ? 'Reference rates'
              : `${(cur.cloudMappedShare * 100).toFixed(0)}% mapped`
            : 'Unmapped',
        right: '',
        delta: deltaInfo(cur.cloudMoney, prev?.cloudMoney, true),
        color: 'var(--c4)',
        vals: sp.cost,
      },
      {
        id: 'blended',
        label: 'Est. cloud / 1M',
        tip: 'Estimated blended cloud API equivalent per 1M tokens (not actual spend for local models)',
        val: cur.blendedCloudPer1M != null ? fmtCompactMoney(cur.blendedCloudPer1M, cost) : '—',
        left: cur.blendedCloudPer1M != null ? 'Blended ref.' : '',
        right: '',
        delta: deltaInfo(cur.blendedCloudPer1M, prev?.blendedCloudPer1M, true),
        color: 'var(--c5)',
        vals: sp.blended,
      },
    ].map((c) => ({ ...c, spark: buildSpark(c.vals) }))
  );
</script>

<section class="kpi-row-5" aria-label="Summary metrics">
  {#each cards as c (c.id)}
    <article class="kpi-card" title={c.tip}>
      <div class="kpi-lbl">
        <span>{c.label}</span>
        {#if c.delta}
          <span class="delta {c.delta.cls} num">{c.delta.text}</span>
        {/if}
      </div>
      <div class="kpi-card-top">
        <div class="kpi-val num">{c.val}</div>
        <svg class="kpi-card-spark" viewBox="0 0 76 26" aria-hidden="true">
          {#if c.spark.d}
            <path d={c.spark.d} fill="none" stroke={c.color} stroke-width="1.5" stroke-linejoin="miter" stroke-linecap="butt" />
          {/if}
          {#each c.spark.isolated as pt, i (i)}
            <rect x={(pt.x - 2).toFixed(1)} y={(pt.y - 2).toFixed(1)} width="4" height="4" fill={c.color} />
          {/each}
        </svg>
      </div>
      <div class="kpi-card-foot num">
        <span class={c.leftErr ? 'txt-err' : ''}>{c.left}</span>
        {#if c.id === 'cost' && store.meta.live && store.unmappedInWindow.length > 0}
          <button
            type="button"
            class="kpi-action"
            onclick={() => store.openPricing(store.unmappedInWindow[0])}
          >
            Map prices
          </button>
        {:else if c.right}
          <span>{c.right}</span>
        {/if}
      </div>
    </article>
  {/each}
</section>
