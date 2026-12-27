import 'uplot/dist/uPlot.min.css';
import './styles/ghnt.css';
import { mount } from 'svelte';
import App from './App.svelte';
import { createGhntStore } from './lib/store.svelte.js';
import { applyTheme, readStoredTheme } from './lib/theme.js';

// Synchronously apply stored color-scheme before first paint (zero inline JS required -> strict CSP)
applyTheme(readStoredTheme(), false);

async function bootstrap() {
  let payload = null;
  const dataEl = document.getElementById('usage-data');
  const raw = dataEl?.textContent?.trim() || '';

  if (raw.startsWith('{')) {
    try {
      payload = JSON.parse(raw);
    } catch {
      payload = null;
    }
  }

  // Fallback for `npm run dev` (Vite proxy -> ghnt serve)
  if (!payload) {
    try {
      const resp = await fetch('/api/usage', { cache: 'no-store' });
      if (resp.ok) payload = await resp.json();
    } catch {
      payload = null;
    }
  }

  const store = createGhntStore(payload);
  const target = document.getElementById('app');
  if (target) {
    mount(App, { target, props: { store } });
  }
}

function initGlassSpecular() {
  if (
    typeof window === 'undefined' ||
    !window.matchMedia?.('(pointer: fine)').matches ||
    window.matchMedia?.('(prefers-reduced-motion: reduce)').matches
  ) {
    return;
  }
  const SEL = '.kpi-card, .panel, .live-cluster, .guard-card, .filter-tray, .sb-item.active, .onboard-card, dialog[open]';
  const tracked = new Map(); // el -> { x, y, tx, ty, o, to }
  let activeEl = null;
  let raf = 0;

  const schedule = () => {
    if (!raf) raf = requestAnimationFrame(tick);
  };

  const tick = () => {
    raf = 0;
    let keepGoing = false;
    for (const [el, st] of tracked) {
      if (!el.isConnected) {
        tracked.delete(el);
        continue;
      }
      st.x += (st.tx - st.x) * 0.11;
      st.y += (st.ty - st.y) * 0.11;
      st.o += (st.to - st.o) * 0.10;

      if (st.to === 0 && st.o < 0.005) {
        el.style.removeProperty('--spec-a');
        el.style.removeProperty('--mx');
        el.style.removeProperty('--my');
        tracked.delete(el);
        continue;
      }

      el.style.setProperty('--mx', `${st.x.toFixed(1)}px`);
      el.style.setProperty('--my', `${st.y.toFixed(1)}px`);
      el.style.setProperty('--spec-a', `${(st.o * 100).toFixed(1)}%`);

      if (
        Math.abs(st.tx - st.x) > 0.4 ||
        Math.abs(st.ty - st.y) > 0.4 ||
        Math.abs(st.to - st.o) > 0.005
      ) {
        keepGoing = true;
      }
    }
    if (keepGoing) schedule();
  };

  const releaseEl = (el) => {
    const st = el ? tracked.get(el) : null;
    if (st) {
      st.to = 0;
      schedule();
    }
  };

  document.addEventListener(
    'pointermove',
    (ev) => {
      const hit = ev.target?.closest?.(SEL) || null;
      if (hit !== activeEl) {
        releaseEl(activeEl);
        activeEl = hit;
      }
      if (!activeEl) return;
      const r = activeEl.getBoundingClientRect();
      const tx = ev.clientX - r.left;
      const ty = ev.clientY - r.top;
      let st = tracked.get(activeEl);
      if (!st) {
        st = { x: tx, y: ty, tx, ty, o: 0, to: 1 };
        tracked.set(activeEl, st);
      } else {
        st.tx = tx;
        st.ty = ty;
        st.to = 1;
      }
      schedule();
    },
    { passive: true },
  );

  document.addEventListener('pointerleave', () => {
    releaseEl(activeEl);
    activeEl = null;
  });
}

bootstrap();
initGlassSpecular();
