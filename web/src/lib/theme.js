// Color-scheme manager following Modern Web Guidance dark-mode-toggle:
// - Keeps CSS `:root { color-scheme: light dark; }` mapped from `<meta name="color-scheme">`
// - Persists explicit overrides in localStorage (`light` | `dark`, removes key for `system`)
// - Defaults to `dark` on first load (matches GHNT instrument dark-default preference)
// - Synchronizes across tabs via `window` `storage` event without retroactively erasing pinned values.

const STORAGE_KEY = 'ghnt-color-scheme';

function getMeta() {
  let meta = document.querySelector('meta[name="color-scheme"]');
  if (!meta) {
    meta = document.createElement('meta');
    meta.name = 'color-scheme';
    document.head.appendChild(meta);
  }
  return meta;
}

export function readStoredTheme() {
  try {
    const v = localStorage.getItem(STORAGE_KEY);
    if (v === 'light' || v === 'dark' || v === 'system') return v;
  } catch {
    // storage disabled
  }
  return 'dark';
}

export function applyTheme(mode, persist = true) {
  const valid = mode === 'light' || mode === 'dark' || mode === 'system' ? mode : 'dark';
  const metaContent = valid === 'system' ? 'light dark' : valid;
  getMeta().content = metaContent;
  if (typeof document !== 'undefined') {
    document.documentElement.style.colorScheme = metaContent;
  }

  if (persist) {
    try {
      if (valid === 'system') localStorage.setItem(STORAGE_KEY, 'system');
      else localStorage.setItem(STORAGE_KEY, valid);
    } catch {
      // ignore storage errors
    }
  }
  return valid;
}

export function isDarkEffective(mode) {
  if (mode === 'dark') return true;
  if (mode === 'light') return false;
  return typeof window !== 'undefined' && window.matchMedia?.('(prefers-color-scheme: dark)').matches;
}

export function watchThemeStorage(onChange) {
  const handler = (e) => {
    if (e.key === STORAGE_KEY) {
      const next = readStoredTheme();
      applyTheme(next, false);
      onChange(next);
    }
  };
  window.addEventListener('storage', handler);
  return () => window.removeEventListener('storage', handler);
}
