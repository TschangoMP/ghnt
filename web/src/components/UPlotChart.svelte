<script>
  import uPlot from 'uplot';
  import { fmtAxisTime } from '../lib/format.js';

  let {
    data = [[]],
    series = [],
    height = 260,
    isTime = true,
    discreteX = false,
    log2X = false,
    tightY = false,
    showPointLabels = false,
    pointLabelFormat = null,
    showLegend = true,
    tz = 'UTC',
    xLabel = '',
    yFormat = (v) => (v == null ? '—' : String(v)),
    xFormat = null,
    themeKey = 'dark',
    enableBrush = false,
    onBrush = null,
    stacked = false,
    scatter = false,
    scatterColors = null,
    onPointClick = null,
    ariaLabel = 'Chart',
    title = '',
  } = $props();

  let hostEl = $state(null);

  function resolveCssColor(varOrColor) {
    if (!varOrColor) return '#45a8ff';
    if (!varOrColor.startsWith('var(')) return varOrColor;
    const probe = document.createElement('span');
    probe.style.color = varOrColor;
    probe.style.display = 'none';
    document.body.appendChild(probe);
    const resolved = getComputedStyle(probe).color || '#45a8ff';
    probe.remove();
    return resolved;
  }

  function withAlpha(rgbColor, alpha) {
    if (!rgbColor) return `rgba(69,168,255,${alpha})`;
    if (rgbColor.startsWith('rgb(')) {
      return rgbColor.replace('rgb(', 'rgba(').replace(')', `, ${alpha})`);
    }
    if (rgbColor.startsWith('color(') || rgbColor.startsWith('oklch(')) {
      return rgbColor.includes('/') ? rgbColor : rgbColor.replace(')', ` / ${alpha})`);
    }
    return rgbColor;
  }

  // Draw crisp square marks; ALWAYS show isolated points (both neighbors null/absent),
  // and show all points on compact series so sparse charts stay readable.
  function makeSquarePointsDrawer(color) {
    return (u, sIdx) => {
      const ctx = u.ctx;
      const xs = u.data[0];
      const ys = u.data[sIdx];
      if (!xs || !ys) return;

      let nonNullCount = 0;
      for (let i = 0; i < ys.length; i++) {
        if (ys[i] != null && Number.isFinite(ys[i])) nonNullCount++;
      }
      const showAll = nonNullCount <= 28;
      const dpr = window.devicePixelRatio || 1;
      const baseSz = Math.round(4.5 * dpr);
      const isoSz = Math.round(6 * dpr);

      ctx.save();
      ctx.fillStyle = color;
      for (let i = 0; i < xs.length; i++) {
        const xv = xs[i];
        const yv = ys[i];
        if (xv == null || yv == null || !Number.isFinite(yv)) continue;
        const prevMissing = i === 0 || ys[i - 1] == null || !Number.isFinite(ys[i - 1]);
        const nextMissing = i === ys.length - 1 || ys[i + 1] == null || !Number.isFinite(ys[i + 1]);
        const isolated = prevMissing && nextMissing;
        if (!isolated && !showAll) continue;
        const cx = u.valToPos(xv, 'x', true);
        const cy = u.valToPos(yv, 'y', true);
        if (!Number.isFinite(cx) || !Number.isFinite(cy)) continue;
        const sz = isolated ? isoSz : baseSz;
        ctx.fillRect(Math.round(cx - sz / 2), Math.round(cy - sz / 2), sz, sz);
      }
      ctx.restore();
    };
  }

  $effect(() => {
    const _themeDep = themeKey;
    const _tzDep = tz;
    const _dataDep = data;
    const _seriesDep = series;
    const _stackedDep = stacked;
    const _scatterDep = scatter;
    const _tightYDep = tightY;
    const _log2XDep = log2X;
    const _showPtsDep = showPointLabels;
    void _tightYDep;
    void _log2XDep;
    void _showPtsDep;

    if (!hostEl) return;
    if (!Array.isArray(_dataDep) || !_dataDep.length || !_dataDep[0] || !_dataDep[0].length) {
      hostEl.innerHTML = '';
      return;
    }

    const muted = resolveCssColor('var(--muted)');
    const fg = resolveCssColor('var(--fg)');
    const grid = resolveCssColor('var(--border-soft)');
    const axisBorder = resolveCssColor('var(--border)');
    const width = Math.max(280, Math.floor(hostEl.clientWidth || 720));
    const axisFont = '500 11px "GHNT Display", -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif';

    function niceStep(span) {
      if (!Number.isFinite(span) || span <= 0) return 1;
      const raw = span / 4;
      const mag = 10 ** Math.floor(Math.log10(raw));
      const norm = raw / mag;
      if (norm <= 1) return 1 * mag;
      if (norm <= 2) return 2 * mag;
      if (norm <= 2.5) return 2.5 * mag;
      if (norm <= 5) return 5 * mag;
      return 10 * mag;
    }

    function computeYRange(_u, min, max) {
      if (!Number.isFinite(max) || max <= 0) return [0, 1];
      if (_stackedDep) {
        const step = niceStep(max);
        return [0, Math.ceil((max * 1.06) / step) * step];
      }
      if (tightY && Number.isFinite(min) && min > 0 && max > min) {
        const spread = Math.max(max - min, max * 0.25);
        const step = niceStep(spread);
        const lo = Math.max(0, Math.floor((min - spread * 0.35) / step) * step);
        const hi = Math.ceil((max + spread * 0.35) / step) * step;
        return hi > lo ? [lo, hi] : [0, Math.ceil((max * 1.15) / step) * step];
      }
      const lo = Math.min(0, Number.isFinite(min) ? min : 0);
      const step = niceStep(max - lo);
      const hi = Math.ceil((max * 1.08) / step) * step;
      return [lo, Math.max(hi, max * 1.08)];
    }

    let plotData = _dataDep;
    let builtSeries;

    if (_stackedDep && _dataDep.length > 1) {
      const n = _dataDep[0].length;
      const cumulative = [_dataDep[0]];
      const prev = new Array(n).fill(0);
      for (let sIdx = 1; sIdx < _dataDep.length; sIdx++) {
        const cur = _dataDep[sIdx];
        const next = new Array(n);
        for (let i = 0; i < n; i++) {
          const val = Number(cur[i]) || 0;
          prev[i] += val;
          next[i] = prev[i];
        }
        cumulative.push(next);
      }
      const revData = [cumulative[0]];
      const revSeries = [];
      const barsPath = uPlot.paths.bars({ size: [0.74, 48], gap: 1, radius: 0 });
      for (let sIdx = _seriesDep.length - 1; sIdx >= 0; sIdx--) {
        const origIdx = sIdx + 1;
        revData.push(cumulative[origIdx]);
        const spec = _seriesDep[sIdx];
        const col = resolveCssColor(spec.color);
        revSeries.push({
          label: spec.label,
          stroke: col,
          fill: col,
          width: 0,
          paths: barsPath,
          points: { show: false },
          value: (_u, _rawVal, _sIdx, idx) => {
            if (idx == null) return '';
            const raw = _dataDep[origIdx]?.[idx];
            return yFormat(raw);
          },
        });
      }
      plotData = revData;
      builtSeries = [
        {
          label: xLabel || (isTime ? 'Time' : 'X'),
          value: (_u, v) => (v == null ? '' : xFormat ? xFormat(v) : String(v)),
        },
        ...revSeries,
      ];
    } else if (_scatterDep) {
      const pointDraw = (u, sIdx) => {
        const ctx = u.ctx;
        const xs = u.data[0];
        const ys = u.data[sIdx];
        const colors = scatterColors || [];
        const fallback = resolveCssColor(_seriesDep[0]?.color || 'var(--c0)');
        const dpr = window.devicePixelRatio || 1;
        const sz = Math.round(6 * dpr);
        ctx.save();
        for (let i = 0; i < xs.length; i++) {
          const xv = xs[i];
          const yv = ys[i];
          if (xv == null || yv == null) continue;
          const cx = u.valToPos(xv, 'x', true);
          const cy = u.valToPos(yv, 'y', true);
          if (!Number.isFinite(cx) || !Number.isFinite(cy)) continue;
          ctx.fillStyle = colors[i] ? resolveCssColor(colors[i]) : fallback;
          ctx.globalAlpha = 0.85;
          ctx.fillRect(Math.round(cx - sz / 2), Math.round(cy - sz / 2), sz, sz);
        }
        ctx.restore();
      };
      builtSeries = [
        {
          label: xLabel || 'X',
          value: (_u, v) => (v == null ? '' : xFormat ? xFormat(v) : String(v)),
        },
        ..._seriesDep.map((spec) => {
          const col = resolveCssColor(spec.color);
          return {
            label: spec.label,
            stroke: col,
            fill: withAlpha(col, 0.25),
            paths: () => null,
            points: { show: pointDraw },
            value: (_u, v) => (v == null ? '' : yFormat(v)),
          };
        }),
      ];
    } else {
      const linearPath = uPlot.paths.linear();
      const singleBarPath = uPlot.paths.bars({ size: [0.68, 44], gap: 2, radius: 0 });
      builtSeries = [
        {
          label: xLabel || (isTime ? 'Time' : 'X'),
          value: (_u, v) => (v == null ? '' : xFormat ? xFormat(v) : String(v)),
        },
        ..._seriesDep.map((spec) => {
          const col = resolveCssColor(spec.color);
          const isBar = spec.type === 'bar';
          return {
            label: spec.label,
            stroke: col,
            fill: spec.fill ? withAlpha(col, spec.fillAlpha ?? 0.12) : undefined,
            width: isBar ? 0 : (spec.width ?? 1.75),
            dash: spec.dash,
            spanGaps: spec.spanGaps ?? false,
            paths: isBar ? singleBarPath : linearPath,
            points: isBar ? { show: false } : { show: makeSquarePointsDrawer(col) },
            value: (_u, v) => (v == null ? '' : yFormat(v)),
          };
        }),
      ];
    }

    const xsRaw = _dataDep[0];
    const timeSpanS =
      isTime && xsRaw.length >= 2 ? Math.max(0, xsRaw[xsRaw.length - 1] - xsRaw[0]) : 86400;

    const opts = {
      width,
      height,
      legend: { show: showLegend },
      scales: {
        x: {
          time: isTime,
          range: discreteX
            ? (_u, min, max) => (Number.isFinite(min) && Number.isFinite(max) ? [min - 0.5, max + 0.5] : [0, 1])
            : log2X
              ? (_u, min, max) => {
                  if (!Number.isFinite(min) || !Number.isFinite(max)) return [0, 1];
                  const pad = Math.max((max - min) * 0.08, 0.35);
                  return [min - pad, max + pad];
                }
              : !isTime
                ? (_u, min, max) => {
                    if (!Number.isFinite(min) || !Number.isFinite(max)) return [0, 1];
                    const pad = Math.max((max - min) * 0.06, 1);
                    return [Math.max(0, min - pad), max + pad];
                  }
                : undefined,
        },
        y: {
          auto: true,
          range: computeYRange,
        },
      },
      cursor: {
        drag: enableBrush
          ? { x: true, y: false, setScale: false, dist: 8 }
          : { x: false, y: false },
      },
      axes: [
        {
          stroke: muted,
          space: discreteX || log2X ? 48 : isTime ? 116 : 84,
          incrs: log2X ? [1, 2, 3, 4] : discreteX ? [1, 2, 5, 10, 20, 50] : undefined,
          grid: { show: log2X, stroke: grid, width: 1, dash: [2, 3] },
          ticks: { show: true, stroke: axisBorder, width: 1, size: 4 },
          font: axisFont,
          values: isTime
            ? (_u, vals) => vals.map((v) => fmtAxisTime(v, tz, timeSpanS))
            : xFormat
              ? (_u, vals) => vals.map((v) => (v == null ? '' : xFormat(v)))
              : undefined,
        },
        {
          stroke: muted,
          size: height <= 120 ? 38 : 56,
          space: height <= 120 ? 22 : 34,
          grid: { show: true, stroke: grid, width: 1, dash: [2, 3] },
          ticks: { show: false },
          font: axisFont,
          values: (_u, vals) => vals.map((v) => yFormat(v)),
        },
      ],
      series: builtSeries,
      hooks: {
        drawSeries: showPointLabels && !_stackedDep && !_scatterDep
          ? [
              (u, sIdx) => {
                const xs = u.data[0];
                const ys = u.data[sIdx];
                if (!xs || !ys || xs.length > 12) return;
                const dpr = window.devicePixelRatio || 1;
                const ctx = u.ctx;
                ctx.save();
                ctx.font = `600 ${Math.round(11 * dpr)}px "GHNT Display", -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif`;
                ctx.fillStyle = fg;
                ctx.textBaseline = 'bottom';
                ctx.textAlign = 'center';
                const leftBound = u.bbox.left + 18 * dpr;
                const rightBound = u.bbox.left + u.bbox.width - 18 * dpr;
                const topBound = u.bbox.top + 14 * dpr;
                const yOffset = (sIdx % 2 === 1 ? -10 : 18) * dpr;
                for (let i = 0; i < xs.length; i++) {
                  const xv = xs[i];
                  const yv = ys[i];
                  if (xv == null || yv == null || !Number.isFinite(yv)) continue;
                  const cx = Math.max(leftBound, Math.min(rightBound, u.valToPos(xv, 'x', true)));
                  const cy = Math.max(topBound, u.valToPos(yv, 'y', true) + yOffset);
                  const txt = pointLabelFormat ? pointLabelFormat(yv) : yFormat(yv);
                  if (txt) ctx.fillText(txt, cx, cy);
                }
                ctx.restore();
              },
            ]
          : [],
        setSelect: enableBrush && onBrush
          ? [
              (u) => {
                if (u.select.width < 8) return;
                const min = u.posToVal(u.select.left, 'x');
                const max = u.posToVal(u.select.left + u.select.width, 'x');
                u.setSelect({ left: 0, top: 0, width: 0, height: 0 }, false);
                if (Number.isFinite(min) && Number.isFinite(max) && max > min) {
                  onBrush(min, max);
                }
              },
            ]
          : [],
      },
    };

    hostEl.innerHTML = '';
    const plot = new uPlot(opts, plotData, hostEl);
    let destroyed = false;
    if (typeof document !== 'undefined' && document.fonts?.ready) {
      document.fonts.ready.then(() => {
        if (!destroyed) plot.redraw();
      });
    }

    const onClick = () => {
      if (!onPointClick || !_scatterDep) return;
      const idx = plot.cursor?.idx;
      if (idx != null) onPointClick(idx);
    };
    if (onPointClick && _scatterDep) {
      plot.over.addEventListener('click', onClick);
    }

    const ro = new ResizeObserver((entries) => {
      const w = Math.floor(entries[0]?.contentRect?.width || 0);
      if (w >= 200 && Math.abs(w - plot.width) > 4) {
        plot.setSize({ width: w, height });
      }
    });
    ro.observe(hostEl);

    return () => {
      destroyed = true;
      ro.disconnect();
      if (onPointClick && _scatterDep) {
        plot.over.removeEventListener('click', onClick);
      }
      plot.destroy();
    };
  });
</script>

<div class="uplot-host" bind:this={hostEl} role="img" aria-label={ariaLabel} title={title || undefined}></div>
