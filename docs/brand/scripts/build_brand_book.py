#!/usr/bin/env python3
"""Assemble the self-contained offline GHNT Brand Book (brand-book.html).

Embeds:
  - Compiled GHNTDisplay-Medium.woff2 and GHNTDisplay-Bold.woff2 as base64 data URIs.
  - GHNT Crystal Liquid Glass material stylesheet (glass.css) and specular physics (glass.js).
  - All 8 SVG logo marks across full-emblem, sidebar, and monochrome variants.
  - Exact WCAG contrast ratios computed from tokens.json.
  - Zero external network dependencies (no http/https links).
"""
from __future__ import annotations

import base64
import json
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent


def _b64(path: Path) -> str:
    return base64.b64encode(path.read_bytes()).decode("ascii")


def _rel_lum(hex_c: str) -> float:
    h = hex_c.lstrip("#")
    r, g, b = (int(h[i : i + 2], 16) / 255.0 for i in (0, 2, 4))

    def lin(v: float) -> float:
        return v / 12.92 if v <= 0.04045 else ((v + 0.055) / 1.055) ** 2.4

    return 0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b)


def _contrast(a: str, b: str) -> float:
    la, lb = _rel_lum(a), _rel_lum(b)
    return (max(la, lb) + 0.05) / (min(la, lb) + 0.05)


def _safe_json(obj: object) -> str:
    return json.dumps(obj, ensure_ascii=False, separators=(",", ":")).replace("</", "<\\/")


def main() -> None:
    tokens = json.loads((ROOT / "tokens.json").read_text(encoding="utf-8"))
    med_b64 = _b64(ROOT / "fonts" / "GHNTDisplay-Medium.woff2")
    bold_b64 = _b64(ROOT / "fonts" / "GHNTDisplay-Bold.woff2")
    fav_b64 = _b64(ROOT / "logos" / "ghnt-favicon.svg")
    glass_css = (ROOT / "glass.css").read_text(encoding="utf-8")
    glass_js = (ROOT / "glass.js").read_text(encoding="utf-8")

    mark_ids = ["ghnt", "overview", "trends", "explore", "logs", "cache", "compare", "bench", "reliability"]
    mark_labels = {
        "ghnt": "GHNT",
        "overview": "Overview",
        "trends": "Trends",
        "explore": "Explore",
        "logs": "Logs",
        "cache": "Cache",
        "compare": "Compare",
        "bench": "Benchmarks",
        "reliability": "Reliability",
    }
    mark_motifs = {
        "ghnt": "Octahedral gahnite gem inside chamfered mineral die",
        **{m["id"]: m["motif"] for m in tokens["sidebarLogos"]},
    }

    def _inline_svg(path: Path) -> str:
        return path.read_text(encoding="utf-8").strip().replace(' xmlns="http://www.w3.org/2000/svg"', "")

    svgs: dict[str, dict[str, str]] = {}
    for mid in mark_ids:
        svgs[mid] = {
            "sidebar": _inline_svg(ROOT / "logos" / "sidebar" / f"{mid}.svg"),
            "emblem": _inline_svg(ROOT / "logos" / f"{mid}.svg"),
            "mono": _inline_svg(ROOT / "logos" / "mono" / f"{mid}.svg"),
        }

    dark_p = tokens["palette"]["dark"]
    light_p = tokens["palette"]["light"]
    contrast_table = {}
    for theme_name, pal in (("dark", dark_p), ("light", light_p)):
        sf = pal["surface"]
        contrast_table[theme_name] = {
            k: round(_contrast(pal[k], sf), 2)
            for k in ("fg", "fg-2", "muted", "accent", "ok", "warn", "err", "cache", "border-ctrl")
        }

    payload = {
        "tokens": tokens,
        "markIds": mark_ids,
        "markLabels": mark_labels,
        "markMotifs": mark_motifs,
        "svgs": svgs,
        "contrast": contrast_table,
    }

    html = f"""<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="UTF-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1.0" />
  <meta name="color-scheme" content="light dark" />
  <script>
    try {{
      var s = localStorage.getItem("ghnt-color-scheme");
      if (s === "light" || s === "dark") {{
        document.querySelector('meta[name="color-scheme"]').content = s;
      }}
    }} catch (e) {{}}
  </script>
  <title>GHNT Brand System</title>
  <link rel="icon" type="image/svg+xml" href="data:image/svg+xml;base64,{fav_b64}" />
  <style>
    @font-face {{
      font-family: "GHNT Display";
      src: url("data:font/woff2;base64,{med_b64}") format("woff2");
      font-weight: 500;
      font-style: normal;
      font-display: swap;
    }}
    @font-face {{
      font-family: "GHNT Display";
      src: url("data:font/woff2;base64,{bold_b64}") format("woff2");
      font-weight: 700;
      font-style: normal;
      font-display: swap;
    }}

    :root {{
      color-scheme: light dark;
      --ghnt-bg: #eef4fb;
      --ghnt-surface: #ffffff;
      --ghnt-surface-2: #e7eff8;
      --bg: #eef4fb;
      --surface: #ffffff;
      --surface-2: #e7eff8;
      --surface-hover: #dbe7f5;
      --active-bg: #dceafa;
      --border: #cddae9;
      --border-ctrl: #7088a6;
      --border-soft: #dde7f3;
      --fg: #0c1726;
      --fg-2: #283b54;
      --muted: #4b607a;
      --accent: #135cc4;
      --accent-soft: color-mix(in oklab, #135cc4 11%, transparent);
      --accent-fg: #ffffff;
      --ok: #0c7752;
      --warn: #8f5500;
      --err: #c42830;
      --err-bg: #fce4e6;
      --cache: #0c6f78;
      --font-display: "GHNT Display", -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif;
      --font-sans: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, "Helvetica Neue", Arial, sans-serif;
      --font-mono: ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace;
      --radius-sm: 5px;
      --radius-md: 10px;
      --radius-lg: 14px;
    }}

    :root:has(> head > meta[name="color-scheme"][content="dark"]) {{
      color-scheme: dark;
      --ghnt-bg: #080d16;
      --ghnt-surface: #111824;
      --ghnt-surface-2: #172132;
      --bg: #080d16;
      --surface: #111824;
      --surface-2: #172132;
      --surface-hover: #1e2b40;
      --active-bg: #17273f;
      --border: #243347;
      --border-ctrl: #536e8f;
      --border-soft: #1a2638;
      --fg: #eef6ff;
      --fg-2: #bad0e8;
      --muted: #829bb8;
      --accent: #4cb3ff;
      --accent-soft: color-mix(in oklab, #4cb3ff 15%, transparent);
      --accent-fg: #07111e;
      --ok: #3dd69d;
      --warn: #f0b84c;
      --err: #f57070;
      --err-bg: #351b21;
      --cache: #44d1d6;
    }}

    :root:has(> head > meta[name="color-scheme"][content="light"]) {{
      color-scheme: light;
    }}

    @media (prefers-color-scheme: dark) {{
      :root:not(:has(> head > meta[name="color-scheme"][content="light"])) {{
        color-scheme: dark;
        --ghnt-bg: #080d16;
        --ghnt-surface: #111824;
        --ghnt-surface-2: #172132;
        --bg: #080d16;
        --surface: #111824;
        --surface-2: #172132;
        --surface-hover: #1e2b40;
        --active-bg: #17273f;
        --border: #243347;
        --border-ctrl: #536e8f;
        --border-soft: #1a2638;
        --fg: #eef6ff;
        --fg-2: #bad0e8;
        --muted: #829bb8;
        --accent: #4cb3ff;
        --accent-soft: color-mix(in oklab, #4cb3ff 15%, transparent);
        --accent-fg: #07111e;
        --ok: #3dd69d;
        --warn: #f0b84c;
        --err: #f57070;
        --err-bg: #351b21;
        --cache: #44d1d6;
      }}
    }}

{glass_css}

    *, *::before, *::after {{ box-sizing: border-box; }}

    html {{
      background: var(--bg);
      color: var(--fg);
      scrollbar-color: var(--border) transparent;
      scrollbar-width: thin;
      scroll-padding-top: 5rem;
    }}

    body {{
      margin: 0;
      color: var(--fg);
      font-family: var(--font-sans);
      font-size: 0.9375rem;
      line-height: 1.5;
      -webkit-font-smoothing: antialiased;
    }}

    :focus-visible {{
      outline: 2px solid var(--accent);
      outline-offset: 2px;
    }}

    h1, h2, h3 {{
      margin: 0;
      text-wrap: balance;
      line-height: 1.2;
    }}

    p {{
      margin: 0;
      text-wrap: pretty;
      max-width: 65ch;
      color: var(--fg-2);
    }}

    .display {{
      font-family: var(--font-display);
      font-variant-numeric: tabular-nums;
      font-size-adjust: from-font;
    }}

    .mono {{ font-family: var(--font-mono); }}
    .num {{ font-variant-numeric: tabular-nums; }}

    .page {{
      max-width: 82rem;
      margin: 0 auto;
      padding: 1.5rem 1.5rem 4rem;
      display: flex;
      flex-direction: column;
      gap: 3rem;
    }}

    /* Floating Liquid Glass Topbar */
    .topbar {{
      position: sticky;
      top: 0.75rem;
      z-index: 30;
      display: flex;
      flex-wrap: wrap;
      align-items: center;
      justify-content: space-between;
      gap: 0.75rem 1.25rem;
      padding: 0.625rem 1rem;
      border-radius: var(--radius-md);
    }}

    .brand-lockup {{
      display: flex;
      align-items: center;
      gap: 0.625rem;
    }}

    .brand-lockup svg {{
      width: 2rem;
      height: 2rem;
      flex: none;
    }}

    .brand-title {{
      font-family: var(--font-display);
      font-weight: 700;
      font-size: 1.375rem;
      letter-spacing: 0.05em;
      color: var(--fg);
    }}

    .topnav {{
      display: flex;
      flex-wrap: wrap;
      align-items: center;
      gap: 1.125rem;
    }}

    .topnav a {{
      color: var(--fg-2);
      text-decoration: none;
      font-size: 0.875rem;
    }}

    .topnav a:hover {{
      color: var(--fg);
    }}

    .top-controls {{
      display: flex;
      flex-wrap: wrap;
      align-items: center;
      gap: 0.5rem;
    }}

    .seg {{
      display: inline-flex;
      background: color-mix(in oklab, var(--surface-2) 72%, transparent);
      border-radius: 6px;
      padding: 0.1875rem;
      gap: 0.125rem;
      border: 1px solid color-mix(in oklab, var(--border) 70%, transparent);
    }}

    .seg button {{
      appearance: none;
      border: 0;
      background: transparent;
      color: var(--fg-2);
      font-family: var(--font-sans);
      font-size: 0.8125rem;
      font-weight: 500;
      padding: 0.375rem 0.75rem;
      min-block-size: 2rem;
      border-radius: 4px;
      cursor: pointer;
      transition: background-color 140ms ease, color 140ms ease, transform 120ms ease;
    }}

    .seg button:hover {{
      color: var(--fg);
      background: color-mix(in oklab, var(--surface-hover) 65%, transparent);
    }}

    .seg button:active {{
      transform: scale(0.975);
    }}

    .seg button[aria-pressed="true"] {{
      background: var(--ghnt-glass-bg-pill);
      color: var(--fg);
      box-shadow: inset 0 1px 0 var(--ghnt-glass-inset-top);
    }}

    .section {{
      display: flex;
      flex-direction: column;
      gap: 1.25rem;
    }}

    .section-head {{
      display: flex;
      flex-wrap: wrap;
      align-items: baseline;
      justify-content: space-between;
      gap: 0.75rem 1.5rem;
    }}

    .section-head h2 {{
      font-family: var(--font-display);
      font-weight: 700;
      font-size: 1.375rem;
      letter-spacing: 0.01em;
    }}

    .controls-row {{
      display: flex;
      flex-wrap: wrap;
      align-items: center;
      gap: 0.75rem;
    }}

    /* Interactive Liquid Glass Optics Playground */
    .optics-stage {{
      position: relative;
      border-radius: var(--radius-lg);
      padding: 2rem;
      overflow: hidden;
      background:
        radial-gradient(30rem 22rem at 16% 24%, rgba(76, 179, 255, 0.28), transparent 64%),
        radial-gradient(28rem 22rem at 82% 76%, rgba(19, 92, 196, 0.34), transparent 66%),
        repeating-linear-gradient(
          45deg,
          color-mix(in oklab, var(--border) 22%, transparent) 0 1px,
          transparent 1px 2.25rem
        ),
        var(--bg);
      border: 1px solid var(--border);
      display: grid;
      grid-template-columns: 1.15fr 1fr 0.95fr;
      gap: 1.25rem;
      align-items: stretch;
    }}

    @media (max-width: 980px) {{
      .optics-stage {{
        grid-template-columns: 1fr;
      }}
    }}

    .crystal-showcase-card {{
      border-radius: var(--radius-lg);
      padding: 1.5rem;
      display: flex;
      flex-direction: column;
      justify-content: space-between;
      gap: 1.25rem;
    }}

    .crystal-card-top {{
      display: flex;
      align-items: flex-start;
      justify-content: space-between;
      gap: 1rem;
    }}

    .crystal-emblem-wrap {{
      width: 3.5rem;
      height: 3.5rem;
      border-radius: 10px;
      padding: 0.375rem;
      display: grid;
      place-items: center;
    }}

    .crystal-emblem-wrap svg {{
      width: 100%;
      height: 100%;
    }}

    .crystal-metric-row {{
      display: grid;
      grid-template-columns: repeat(2, minmax(0, 1fr));
      gap: 0.75rem;
    }}

    .crystal-metric {{
      padding: 0.75rem;
      border-radius: 8px;
      background: color-mix(in oklab, var(--bg) 42%, transparent);
    }}

    .crystal-metric-lbl {{
      font-size: 0.75rem;
      color: var(--muted);
      display: block;
    }}

    .crystal-metric-val {{
      font-family: var(--font-display);
      font-weight: 700;
      font-size: 1.375rem;
      color: var(--fg);
      font-size-adjust: from-font;
    }}

    .dock-preview {{
      display: flex;
      flex-direction: column;
      gap: 0.875rem;
    }}

    .glass-dock {{
      display: grid;
      grid-template-columns: repeat(4, minmax(0, 1fr));
      gap: 0.375rem;
      padding: 0.375rem;
      border-radius: 10px;
    }}

    .dock-btn {{
      appearance: none;
      border: 0;
      background: transparent;
      color: var(--fg-2);
      border-radius: 7px;
      padding: 0.625rem 0.375rem;
      display: flex;
      flex-direction: column;
      align-items: center;
      gap: 0.375rem;
      font-family: var(--font-sans);
      font-size: 0.75rem;
      font-weight: 500;
      cursor: pointer;
      transition: background-color 150ms ease, transform 130ms ease, color 150ms ease;
    }}

    .dock-btn svg {{
      width: 1.5rem;
      height: 1.5rem;
    }}

    .dock-btn:hover {{
      color: var(--fg);
      background: color-mix(in oklab, var(--surface-hover) 55%, transparent);
    }}

    .dock-btn:active {{
      transform: scale(0.96);
    }}

    .dock-btn[aria-pressed="true"] {{
      color: var(--fg);
      background: var(--ghnt-glass-bg-pill);
      box-shadow: inset 0 1px 0 var(--ghnt-glass-inset-top);
    }}

    .tier-stack {{
      display: flex;
      flex-direction: column;
      gap: 0.625rem;
    }}

    .tier-item {{
      border-radius: 8px;
      padding: 0.75rem 0.875rem;
      display: flex;
      align-items: baseline;
      justify-content: space-between;
      gap: 0.75rem;
    }}

    .tier-name {{
      font-family: var(--font-display);
      font-weight: 700;
      font-size: 0.9375rem;
    }}

    .tier-spec {{
      font-family: var(--font-mono);
      font-size: 0.75rem;
      color: var(--muted);
    }}

    /* Hero product preview: Sidebar + Live Telemetry Stage */
    .stage-grid {{
      display: grid;
      grid-template-columns: 16.5rem minmax(0, 1fr);
      border-radius: var(--radius-lg);
      overflow: hidden;
    }}

    @media (max-width: 820px) {{
      .stage-grid {{
        grid-template-columns: 1fr;
      }}
    }}

    .sidebar-demo {{
      border-right: 1px solid color-mix(in oklab, var(--border) 68%, transparent);
      padding: 1rem 0.75rem;
      display: flex;
      flex-direction: column;
      gap: 0.25rem;
    }}

    @media (max-width: 820px) {{
      .sidebar-demo {{
        border-right: 0;
        border-bottom: 1px solid color-mix(in oklab, var(--border) 68%, transparent);
      }}
    }}

    .sidebar-brand {{
      display: flex;
      align-items: center;
      gap: 0.625rem;
      padding: 0.25rem 0.625rem 0.875rem;
      margin-bottom: 0.375rem;
      border-bottom: 1px solid var(--border-soft);
    }}

    .sidebar-brand svg {{
      width: 1.625rem;
      height: 1.625rem;
    }}

    .sidebar-brand span {{
      font-family: var(--font-display);
      font-weight: 700;
      font-size: 1.125rem;
      letter-spacing: 0.05em;
    }}

    .nav-sep {{
      height: 1px;
      background: var(--border-soft);
      margin: 0.5rem 0.5rem;
    }}

    .nav-item {{
      appearance: none;
      border: 0;
      background: transparent;
      color: var(--fg-2);
      font-family: var(--font-sans);
      font-size: 0.9375rem;
      font-weight: 500;
      display: flex;
      align-items: center;
      gap: 0.75rem;
      width: 100%;
      padding: 0.5rem 0.625rem;
      min-block-size: 2.5rem;
      border-radius: 7px;
      cursor: pointer;
      text-align: left;
      position: relative;
      transition: background-color 150ms ease, color 150ms ease, transform 120ms ease;
    }}

    .nav-item:hover {{
      background: color-mix(in oklab, var(--surface-hover) 58%, transparent);
      color: var(--fg);
    }}

    .nav-item:active {{
      transform: scale(0.985);
    }}

    .nav-item[aria-current="page"] {{
      color: var(--fg);
    }}

    .nav-icon {{
      width: 1.25rem;
      height: 1.25rem;
      flex: none;
      display: inline-flex;
      align-items: center;
      justify-content: center;
      color: var(--muted);
    }}

    .nav-icon svg {{
      width: 100%;
      height: 100%;
    }}

    .nav-label {{ flex: 1 1 auto; }}

    .nav-badge {{
      font-family: var(--font-display);
      font-weight: 700;
      font-size: 0.75rem;
      min-width: 1.5rem;
      padding: 0.125rem 0.375rem;
      border-radius: 4px;
      background: var(--err-bg);
      color: var(--err);
      text-align: center;
    }}

    .stage-main {{
      padding: 1.5rem;
      display: flex;
      flex-direction: column;
      gap: 1.5rem;
    }}

    .stage-header {{
      display: flex;
      align-items: center;
      gap: 0.875rem;
    }}

    .stage-header-icon {{
      width: 2.5rem;
      height: 2.5rem;
      flex: none;
    }}

    .stage-header h1 {{
      font-family: var(--font-display);
      font-weight: 700;
      font-size: 1.5rem;
    }}

    .kpi-grid {{
      display: grid;
      grid-template-columns: repeat(4, minmax(0, 1fr));
      gap: 0.875rem;
    }}

    @media (max-width: 1080px) {{
      .kpi-grid {{ grid-template-columns: repeat(2, minmax(0, 1fr)); }}
    }}

    .kpi {{
      border-radius: 8px;
      padding: 1rem;
      display: flex;
      flex-direction: column;
      gap: 0.375rem;
    }}

    .kpi-label {{
      font-size: 0.8125rem;
      color: var(--muted);
    }}

    .kpi-val {{
      font-family: var(--font-display);
      font-weight: 700;
      font-size: clamp(1.375rem, 1.1rem + 0.9vw, 1.875rem);
      line-height: 1.1;
      color: var(--fg);
      font-variant-numeric: tabular-nums;
      font-size-adjust: from-font;
    }}

    .kpi-delta {{
      font-family: var(--font-display);
      font-weight: 500;
      font-size: 0.8125rem;
      color: var(--ok);
    }}

    .kpi-delta.is-err {{ color: var(--err); }}
    .kpi-delta.is-accent {{ color: var(--accent); }}

    .chart-card {{
      border-radius: 8px;
      padding: 1rem 1.125rem;
      display: flex;
      flex-direction: column;
      gap: 0.75rem;
    }}

    .chart-head {{
      display: flex;
      align-items: baseline;
      justify-content: space-between;
      gap: 1rem;
    }}

    .chart-title {{
      font-size: 0.875rem;
      font-weight: 600;
      color: var(--fg);
    }}

    .chart-unit {{
      font-family: var(--font-display);
      font-size: 0.8125rem;
      color: var(--muted);
    }}

    .chart-svg {{
      width: 100%;
      height: auto;
      display: block;
    }}

    /* Typography tester */
    .type-surface {{
      border-radius: var(--radius-md);
      padding: 1.5rem;
      display: flex;
      flex-direction: column;
      gap: 1.5rem;
    }}

    .type-input {{
      width: 100%;
      border: 0;
      border-bottom: 1px solid var(--border);
      background: transparent;
      color: var(--fg);
      font-family: var(--font-display);
      font-weight: 700;
      font-size: 3rem;
      line-height: 1.15;
      padding: 0.5rem 0 0.75rem;
      font-variant-numeric: tabular-nums;
      font-size-adjust: from-font;
    }}

    .type-input:focus {{
      outline: none;
      border-bottom-color: var(--accent);
    }}

    .size-control {{
      display: flex;
      align-items: center;
      gap: 0.625rem;
      font-size: 0.8125rem;
      color: var(--muted);
    }}

    .size-control input[type="range"] {{
      accent-color: var(--accent);
      width: 8rem;
    }}

    .tabular-table {{
      width: 100%;
      border-collapse: collapse;
    }}

    .tabular-table th,
    .tabular-table td {{
      padding: 0.625rem 0.75rem;
      border-bottom: 1px solid var(--border-soft);
      text-align: left;
    }}

    .tabular-table th {{
      font-size: 0.8125rem;
      font-weight: 500;
      color: var(--muted);
    }}

    .tabular-table td.num-col,
    .tabular-table th.num-col {{ text-align: right; }}

    .tabular-table td.stat {{
      font-family: var(--font-display);
      font-weight: 500;
      font-size: 1.125rem;
      font-variant-numeric: tabular-nums;
      font-size-adjust: from-font;
    }}

    .glyph-grid {{
      display: grid;
      grid-template-columns: repeat(auto-fill, minmax(3rem, 1fr));
      gap: 0.25rem;
    }}

    .glyph-cell {{
      background: color-mix(in oklab, var(--surface-2) 72%, transparent);
      border-radius: 4px;
      padding: 0.5rem 0.25rem;
      text-align: center;
      font-family: var(--font-display);
      font-size: 1.375rem;
      line-height: 1.2;
      color: var(--fg);
    }}

    /* Color scheme swatches */
    .swatch-grid {{
      display: grid;
      grid-template-columns: repeat(auto-fill, minmax(11.5rem, 1fr));
      gap: 0.75rem;
    }}

    .swatch {{
      appearance: none;
      border: 0;
      padding: 0;
      border-radius: 8px;
      overflow: hidden;
      cursor: pointer;
      text-align: left;
      display: flex;
      flex-direction: column;
    }}

    .swatch-chip {{
      height: 3.5rem;
      width: 100%;
      display: flex;
      align-items: flex-end;
      justify-content: flex-end;
      padding: 0.375rem 0.5rem;
      font-family: var(--font-display);
      font-size: 0.75rem;
      font-weight: 700;
    }}

    .swatch-meta {{
      padding: 0.625rem 0.75rem;
      display: flex;
      flex-direction: column;
      gap: 0.125rem;
    }}

    .swatch-name {{
      font-size: 0.8125rem;
      font-weight: 600;
      color: var(--fg);
    }}

    .swatch-code {{
      font-family: var(--font-mono);
      font-size: 0.75rem;
      color: var(--muted);
    }}

    /* Logo gallery */
    .logo-grid {{
      display: grid;
      grid-template-columns: repeat(auto-fill, minmax(14.5rem, 1fr));
      gap: 0.875rem;
    }}

    .logo-card {{
      border-radius: 8px;
      padding: 1.125rem;
      display: flex;
      flex-direction: column;
      gap: 0.875rem;
    }}

    .logo-preview {{
      display: flex;
      align-items: center;
      justify-content: space-between;
      gap: 1rem;
      padding: 0.75rem;
      background: color-mix(in oklab, var(--bg) 60%, transparent);
      border-radius: 6px;
    }}

    .logo-preview .lg {{
      width: 4rem;
      height: 4rem;
      color: var(--fg);
    }}

    .logo-preview .sm {{
      width: 1.25rem;
      height: 1.25rem;
      color: var(--fg-2);
    }}

    .logo-preview svg {{
      width: 100%;
      height: 100%;
      display: block;
    }}

    .logo-foot {{
      display: flex;
      align-items: center;
      justify-content: space-between;
      gap: 0.5rem;
    }}

    .logo-name {{
      font-family: var(--font-display);
      font-weight: 700;
      font-size: 1rem;
    }}

    .logo-motif {{
      font-size: 0.8125rem;
      color: var(--muted);
    }}

    .btn-copy {{
      appearance: none;
      border: 1px solid var(--border-ctrl);
      background: transparent;
      color: var(--fg);
      font-family: var(--font-sans);
      font-size: 0.75rem;
      font-weight: 500;
      padding: 0.3125rem 0.625rem;
      min-block-size: 1.75rem;
      border-radius: 4px;
      cursor: pointer;
    }}

    .btn-copy:hover {{
      background: var(--surface-hover);
    }}

    .rules-grid {{
      display: grid;
      grid-template-columns: repeat(auto-fit, minmax(18rem, 1fr));
      gap: 0.875rem;
    }}

    .rule-card {{
      border-radius: 8px;
      padding: 1.125rem;
      display: flex;
      flex-direction: column;
      gap: 0.5rem;
    }}

    .rule-card h3 {{
      font-family: var(--font-display);
      font-weight: 700;
      font-size: 1rem;
      color: var(--fg);
    }}

    .rule-list {{
      margin: 0;
      padding-left: 1.125rem;
      color: var(--fg-2);
      font-size: 0.875rem;
      display: flex;
      flex-direction: column;
      gap: 0.375rem;
    }}

    .toast {{
      position: fixed;
      right: 1.25rem;
      bottom: 1.25rem;
      z-index: 40;
      background: var(--fg);
      color: var(--bg);
      font-size: 0.8125rem;
      font-weight: 500;
      padding: 0.5rem 0.875rem;
      border-radius: 6px;
      opacity: 0;
      pointer-events: none;
      transition: opacity 160ms ease;
    }}

    .toast.is-shown {{ opacity: 1; }}
  </style>
</head>
<body class="ghnt-mineral-canvas">
  <div class="page">
    <header class="topbar ghnt-glass-elevated" data-glass-specular>
      <div class="brand-lockup">
        {svgs["ghnt"]["emblem"]}
        <span class="brand-title">GHNT</span>
      </div>
      <nav class="topnav" aria-label="Brand sections">
        <a href="#preview">Sidebar</a>
        <a href="#glass">Liquid Glass</a>
        <a href="#typography">Typography</a>
        <a href="#colors">Colors</a>
        <a href="#marks">Logos</a>
        <a href="#rules">Rules</a>
      </nav>
      <div class="top-controls">
        <div class="seg" role="group" aria-label="Material finish">
          <button type="button" data-glass-mode="liquid" aria-pressed="true">Liquid Glass</button>
          <button type="button" data-glass-mode="solid" aria-pressed="false">Solid</button>
        </div>
        <div class="seg" role="group" aria-label="Color scheme">
          <button type="button" data-scheme="system" aria-pressed="true">System</button>
          <button type="button" data-scheme="light" aria-pressed="false">Light</button>
          <button type="button" data-scheme="dark" aria-pressed="false">Dark</button>
        </div>
      </div>
    </header>

    <section class="section" id="preview">
      <div class="section-head">
        <h2>Sidebar and Telemetry Preview</h2>
        <div class="controls-row">
          <div class="seg" role="group" aria-label="Sidebar logo mode">
            <button type="button" data-sbmode="crystal" aria-pressed="true">Full crystal</button>
            <button type="button" data-sbmode="mono-active" aria-pressed="false">Mono inactive</button>
          </div>
        </div>
      </div>

      <div class="stage-grid ghnt-glass-elevated" data-glass-specular>
        <aside class="sidebar-demo" aria-label="GHNT sidebar preview">
          <div class="sidebar-brand">
            {svgs["ghnt"]["emblem"]}
            <span>GHNT</span>
          </div>
          <div id="sidebar-list"></div>
        </aside>

        <div class="stage-main">
          <div class="stage-header">
            <div class="stage-header-icon" id="stage-icon"></div>
            <div>
              <h1 id="stage-title">Logs</h1>
            </div>
          </div>

          <div class="kpi-grid" id="stage-kpis"></div>

          <div class="chart-card ghnt-glass" data-glass-specular>
            <div class="chart-head">
              <span class="chart-title" id="chart-title">Decode throughput over 12 buckets</span>
              <span class="chart-unit" id="chart-unit">tokens/s</span>
            </div>
            <svg class="chart-svg" id="stage-chart" viewBox="0 0 760 156" role="img" aria-label="Metric trend chart"></svg>
          </div>
        </div>
      </div>
    </section>

    <section class="section" id="glass">
      <div class="section-head">
        <h2>Crystal Liquid Glass Optics</h2>
        <p>Move your pointer across the cards to inspect the 1px Fresnel specular rim, diagonal refraction sheen, and restrained 3D weight.</p>
      </div>

      <div class="optics-stage">
        <article class="crystal-showcase-card ghnt-glass-elevated ghnt-crystal-card ghnt-sheen" data-glass-specular data-glass-tilt="3.2">
          <div class="ghnt-crystal-card-glint" aria-hidden="true"></div>
          <div class="crystal-card-top">
            <div class="crystal-emblem-wrap ghnt-glass-pill">{svgs["ghnt"]["sidebar"]}</div>
            <span class="display" style="font-size:0.8125rem;color:var(--accent)">GHNT GLASS</span>
          </div>
          <div>
            <h3 class="display" style="font-size:1.375rem;margin-bottom:0.375rem">Refractive Telemetry Card</h3>
            <p style="font-size:0.875rem">Frosted glacial depth, directional 135-degree Fresnel edge reflection, and compositor-only sheen sweep.</p>
          </div>
          <div class="crystal-metric-row">
            <div class="crystal-metric">
              <span class="crystal-metric-lbl">Decode p50</span>
              <span class="crystal-metric-val">142.8 t/s</span>
            </div>
            <div class="crystal-metric">
              <span class="crystal-metric-lbl">Prefix hit</span>
              <span class="crystal-metric-val">86.4%</span>
            </div>
          </div>
          <div>
            <button type="button" class="ghnt-glass-btn ghnt-sheen" id="btn-sheen-demo">Inspect Logs</button>
          </div>
        </article>

        <article class="crystal-showcase-card ghnt-glass-elevated ghnt-crystal-card ghnt-sheen" data-glass-specular data-glass-tilt="2.6">
          <div class="ghnt-crystal-card-glint" aria-hidden="true"></div>
          <div class="dock-preview">
            <h3 class="display" style="font-size:1.125rem">Liquid Glass Action Dock</h3>
            <p style="font-size:0.875rem">Active states lift into a specular pill with crisp top refraction rather than heavy outlines.</p>
            <div class="glass-dock ghnt-glass" data-glass-specular role="group" aria-label="Crystal dock demo">
              <button type="button" class="dock-btn" data-dock="overview" aria-pressed="false">{svgs["overview"]["sidebar"]}<span>Overview</span></button>
              <button type="button" class="dock-btn" data-dock="trends" aria-pressed="false">{svgs["trends"]["sidebar"]}<span>Trends</span></button>
              <button type="button" class="dock-btn" data-dock="logs" aria-pressed="true">{svgs["logs"]["sidebar"]}<span>Logs</span></button>
              <button type="button" class="dock-btn" data-dock="cache" aria-pressed="false">{svgs["cache"]["sidebar"]}<span>Cache</span></button>
            </div>
          </div>
          <div class="crystal-metric">
            <span class="crystal-metric-lbl">Selected module</span>
            <span class="crystal-metric-val" id="dock-readout">Logs</span>
          </div>
        </article>

        <article class="crystal-showcase-card ghnt-glass" data-glass-specular>
          <h3 class="display" style="font-size:1.125rem">Elevation Layers</h3>
          <div class="tier-stack">
            <div class="tier-item ghnt-glass" data-glass-specular>
              <span class="tier-name">Surface</span>
              <span class="tier-spec">.ghnt-glass</span>
            </div>
            <div class="tier-item ghnt-glass-elevated" data-glass-specular>
              <span class="tier-name">Elevated</span>
              <span class="tier-spec">.ghnt-glass-elevated</span>
            </div>
            <div class="tier-item ghnt-glass-pill" data-glass-specular>
              <span class="tier-name">Active Pill</span>
              <span class="tier-spec">.ghnt-glass-pill</span>
            </div>
          </div>
          <p style="font-size:0.8125rem;color:var(--muted)">Automatically degrades to crisp solid surfaces under reduced-transparency or forced-colors modes.</p>
        </article>
      </div>
    </section>

    <section class="section" id="typography">
      <div class="section-head">
        <h2>GHNT Display Typeface</h2>
        <div class="controls-row">
          <div class="seg" role="group" aria-label="Font weight">
            <button type="button" data-weight="500" aria-pressed="false">Medium 500</button>
            <button type="button" data-weight="700" aria-pressed="true">Bold 700</button>
          </div>
          <label class="size-control">
            <span>Size</span>
            <input type="range" id="type-size" min="20" max="88" value="48" />
            <span class="display" id="type-size-val">48px</span>
          </label>
        </div>
      </div>

      <div class="type-surface ghnt-glass" data-glass-specular>
        <input
          type="text"
          class="type-input"
          id="type-tester"
          aria-label="Test text in GHNT Display"
          value="GHNT 142.8 t/s  99.94%  $0.042"
        />

        <table class="tabular-table" aria-label="Tabular numeral alignment">
          <thead>
            <tr>
              <th>Metric</th>
              <th class="num-col">Decode</th>
              <th class="num-col">Cache Hit</th>
              <th class="num-col">VRAM</th>
              <th class="num-col">Delta</th>
            </tr>
          </thead>
          <tbody>
            <tr>
              <td class="mono">qwen3-32b-q4</td>
              <td class="num-col stat">142.8 t/s</td>
              <td class="num-col stat">94.12%</td>
              <td class="num-col stat">18.4 GiB</td>
              <td class="num-col stat" style="color:var(--ok)">+12.4% ↑</td>
            </tr>
            <tr>
              <td class="mono">llama-3.2-8b-q8</td>
              <td class="num-col stat">215.0 t/s</td>
              <td class="num-col stat">88.05%</td>
              <td class="num-col stat">08.2 GiB</td>
              <td class="num-col stat" style="color:var(--ok)">+04.1% ↑</td>
            </tr>
            <tr>
              <td class="mono">mistral-small-24b-q4</td>
              <td class="num-col stat">088.3 t/s</td>
              <td class="num-col stat">61.90%</td>
              <td class="num-col stat">14.6 GiB</td>
              <td class="num-col stat" style="color:var(--err)">-03.1% ↓</td>
            </tr>
          </tbody>
        </table>

        <div class="glyph-grid" id="glyph-grid" aria-label="GHNT Display character set"></div>
      </div>
    </section>

    <section class="section" id="colors">
      <div class="section-head">
        <h2>Color Scheme</h2>
        <p>Click any swatch to copy its hex value. Contrast ratios are measured against the active surface token.</p>
      </div>
      <div class="swatch-grid" id="crystal-swatches"></div>
      <div class="swatch-grid" id="theme-swatches"></div>
    </section>

    <section class="section" id="marks">
      <div class="section-head">
        <h2>Primary and Sidebar Logos</h2>
        <div class="controls-row">
          <div class="seg" role="group" aria-label="Logo variant">
            <button type="button" data-variant="sidebar" aria-pressed="true">Sidebar crystal</button>
            <button type="button" data-variant="emblem" aria-pressed="false">Full emblem</button>
            <button type="button" data-variant="mono" aria-pressed="false">Monochrome</button>
          </div>
        </div>
      </div>
      <div class="logo-grid" id="logo-grid"></div>
    </section>

    <section class="section" id="rules">
      <div class="section-head">
        <h2>Corporate Design Rules</h2>
      </div>
      <div class="rules-grid">
        <div class="rule-card ghnt-glass" data-glass-specular>
          <h3>Crystal Geometry</h3>
          <ul class="rule-list">
            <li>Every mark is built on a 64x64 grid with 45-degree chamfer cuts.</li>
            <li>Directional light enters at 135 degrees (top-left) across flat polygons.</li>
            <li>Keep marks crisp without soft blur; reserve Liquid Glass for UI surfaces.</li>
            <li>Maintain at least 25% clear space around the primary mark.</li>
          </ul>
        </div>
        <div class="rule-card ghnt-glass" data-glass-specular>
          <h3>Liquid Glass Discipline</h3>
          <ul class="rule-list">
            <li>Ice blue and glacial white specular rims only; never neon magenta or sparkles.</li>
            <li>Use 1px masked Fresnel bevels and subtle hover sheen sweeps over frosted depth.</li>
            <li>Cap 3D perspective tilt to 3.5 degrees on featured cards only; keep data tables flat.</li>
            <li>Honor reduced-transparency, reduced-motion, and forced-colors preferences.</li>
          </ul>
        </div>
        <div class="rule-card ghnt-glass" data-glass-specular>
          <h3>Typography and Numbers</h3>
          <ul class="rule-list">
            <li>GHNT Display Bold (700) for wordmark, page titles, and KPI totals.</li>
            <li>GHNT Display Medium (500) for numeric columns and gauge readouts.</li>
            <li>Digits 0 through 9 share locked tabular widths (610 Medium, 636 Bold).</li>
            <li>Keep font weight constant across inactive, hover, and selected states.</li>
          </ul>
        </div>
      </div>
    </section>
  </div>

  <div class="toast" id="toast" role="status" aria-live="polite"></div>

  <script id="ghnt-brand-data" type="application/json">{_safe_json(payload)}</script>
  <script>
{glass_js}
  </script>
  <script>
    (function () {{
      const DATA = JSON.parse(document.getElementById("ghnt-brand-data").textContent);
      const SIDEBAR_GROUPS = [
        ["overview", "trends", "explore"],
        ["logs", "cache", "compare", "bench", "reliability"]
      ];
      const STAGE_DATA = {{
        overview: {{
          kpis: [
            ["Total tokens", "4.82M", "+8.4% ↑", "ok"],
            ["Median decode", "142.8 t/s", "+3.2% ↑", "ok"],
            ["Cache hit rate", "86.4%", "2.1M cached", "accent"],
            ["Error rate", "0.18%", "3 failed", "err"]
          ],
          chartTitle: "Aggregate decode speed",
          unit: "tokens/s",
          pts: [118, 124, 121, 134, 139, 136, 145, 142, 148, 141, 146, 143]
        }},
        trends: {{
          kpis: [
            ["7d throughput", "138.4 t/s", "+11.2% ↑", "ok"],
            ["Median TTFT", "0.34 s", "-14.0% ↓", "ok"],
            ["Daily volume", "690K", "tokens", "accent"],
            ["Peak hour", "15:00", "UTC", "accent"]
          ],
          chartTitle: "7-day decode trend",
          unit: "tokens/s",
          pts: [104, 108, 115, 112, 121, 127, 125, 133, 135, 139, 141, 144]
        }},
        explore: {{
          kpis: [
            ["Active models", "4", "2 engines", "accent"],
            ["Harnesses", "3", "Claude Code OpenCode Codex", "accent"],
            ["Matching rows", "1,482", "last 24h", "accent"],
            ["Avg prompt", "3,240", "tokens", "ok"]
          ],
          chartTitle: "Filtered prompt length distribution",
          unit: "tokens",
          pts: [1800, 2400, 2100, 3200, 2900, 3800, 3400, 4100, 3600, 3100, 3500, 3240]
        }},
        logs: {{
          kpis: [
            ["Captured requests", "1,482", "200 OK 99.8%", "ok"],
            ["Median duration", "1.84 s", "p95 5.42 s", "accent"],
            ["Decode p50", "142.8 t/s", "llama.cpp engine", "ok"],
            ["Est. cloud eq.", "$4.18", "local $0.00", "accent"]
          ],
          chartTitle: "Request latency by 5m bucket",
          unit: "seconds",
          pts: [1.6, 1.9, 1.7, 2.2, 1.8, 1.5, 2.4, 1.9, 1.7, 1.8, 1.6, 1.84]
        }},
        cache: {{
          kpis: [
            ["Prefix hit rate", "86.4%", "+6.1% ↑", "ok"],
            ["Cached tokens", "2.14M", "saved prefill", "accent"],
            ["KV allocation", "4.6 GiB", "of 24.0 GiB", "accent"],
            ["Time saved", "18m 42s", "last 24h", "ok"]
          ],
          chartTitle: "Prefix cache hit ratio",
          unit: "percent",
          pts: [72, 76, 81, 79, 84, 88, 86, 90, 89, 85, 87, 86.4]
        }},
        compare: {{
          kpis: [
            ["Qwen3 32B Q4", "142.8 t/s", "llama.cpp", "accent"],
            ["Llama 3.2 8B Q8", "215.0 t/s", "Ollama", "ok"],
            ["Speed ratio", "1.51x", "fast vs main", "accent"],
            ["VRAM delta", "-10.2 GiB", "8.2 vs 18.4", "ok"]
          ],
          chartTitle: "Throughput comparison across runs",
          unit: "tokens/s",
          pts: [138, 141, 140, 144, 143, 142, 145, 143, 141, 144, 143, 142.8]
        }},
        bench: {{
          kpis: [
            ["Best decode", "215.0 t/s", "Llama 3.2 8B Q8", "ok"],
            ["Best prefill", "3,420 t/s", "Qwen3 32B Q4", "accent"],
            ["Runs logged", "18", "standardized", "accent"],
            ["Avg TTFT", "0.28 s", "context 4K", "ok"]
          ],
          chartTitle: "Benchmark decode across context depths",
          unit: "tokens/s",
          pts: [215, 212, 206, 198, 191, 184, 176, 169, 161, 154, 148, 143]
        }},
        reliability: {{
          kpis: [
            ["Open alerts", "5", "action required", "err"],
            ["Availability", "99.82%", "last 24h", "ok"],
            ["5xx responses", "3", "upstream 503", "err"],
            ["Stream aborts", "2", "client disconnect", "err"]
          ],
          chartTitle: "Non-200 status count per hour",
          unit: "errors",
          pts: [0, 0, 1, 0, 0, 0, 2, 0, 1, 0, 0, 1]
        }}
      }};

      let activeNav = "logs";
      let sbMode = "crystal";
      let logoVariant = "sidebar";
      let toastTimer = null;

      function toast(msg) {{
        const el = document.getElementById("toast");
        el.textContent = msg;
        el.classList.add("is-shown");
        clearTimeout(toastTimer);
        toastTimer = setTimeout(() => el.classList.remove("is-shown"), 1600);
      }}

      function copyText(text, label) {{
        if (navigator.clipboard) {{
          navigator.clipboard.writeText(text).then(() => toast("Copied " + label)).catch(() => {{}});
        }}
      }}

      function currentThemeName() {{
        const content = document.querySelector('meta[name="color-scheme"]').content;
        if (content === "dark" || content === "light") return content;
        return window.matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light";
      }}

      function applyScheme(mode) {{
        const meta = document.querySelector('meta[name="color-scheme"]');
        if (mode === "system") {{
          meta.content = "light dark";
          try {{ localStorage.removeItem("ghnt-color-scheme"); }} catch (e) {{}}
        }} else {{
          meta.content = mode;
          try {{ localStorage.setItem("ghnt-color-scheme", mode); }} catch (e) {{}}
        }}
        document.querySelectorAll("[data-scheme]").forEach((btn) => {{
          btn.setAttribute("aria-pressed", String(btn.dataset.scheme === mode));
        }});
        renderThemeSwatches();
      }}

      function renderSidebar() {{
        const host = document.getElementById("sidebar-list");
        host.innerHTML = "";
        SIDEBAR_GROUPS.forEach((group, gIdx) => {{
          if (gIdx > 0) {{
            const sep = document.createElement("div");
            sep.className = "nav-sep";
            host.appendChild(sep);
          }}
          group.forEach((id) => {{
            const btn = document.createElement("button");
            btn.type = "button";
            const isAct = id === activeNav;
            btn.className = isAct ? "nav-item ghnt-glass-pill ghnt-sheen" : "nav-item";
            if (isAct) {{
              btn.setAttribute("aria-current", "page");
              btn.setAttribute("data-glass-specular", "");
            }}
            const iconKey = sbMode === "mono-active" && !isAct ? "mono" : "sidebar";
            const badgeHtml = id === "reliability" ? '<span class="nav-badge">5</span>' : "";
            btn.innerHTML =
              '<span class="nav-icon">' + DATA.svgs[id][iconKey] + "</span>" +
              '<span class="nav-label">' + DATA.markLabels[id] + "</span>" +
              badgeHtml;
            btn.addEventListener("click", () => {{
              activeNav = id;
              renderSidebar();
              renderStage();
            }});
            host.appendChild(btn);
          }});
        }});
        if (window.GHNTGlass) window.GHNTGlass.bind(host);
      }}

      function renderStage() {{
        const spec = STAGE_DATA[activeNav];
        document.getElementById("stage-icon").innerHTML = DATA.svgs[activeNav].emblem;
        document.getElementById("stage-title").textContent = DATA.markLabels[activeNav];
        const kpis = document.getElementById("stage-kpis");
        kpis.innerHTML = spec.kpis.map(([lbl, val, delta, cls]) => {{
          const dcls = cls === "err" ? " is-err" : (cls === "accent" ? " is-accent" : "");
          return (
            '<div class="kpi ghnt-glass" data-glass-specular>' +
            '<span class="kpi-label">' + lbl + "</span>" +
            '<span class="kpi-val">' + val + "</span>" +
            '<span class="kpi-delta' + dcls + '">' + delta + "</span>" +
            "</div>"
          );
        }}).join("");
        if (window.GHNTGlass) window.GHNTGlass.bind(kpis);

        document.getElementById("chart-title").textContent = spec.chartTitle;
        document.getElementById("chart-unit").textContent = spec.unit;

        const svg = document.getElementById("stage-chart");
        const W = 760, H = 156, padL = 44, padR = 16, padT = 14, padB = 26;
        const pts = spec.pts;
        const minV = Math.min(...pts) * 0.9;
        const maxV = Math.max(...pts) * 1.08 || 1;
        const span = Math.max(maxV - minV, 1e-6);
        const coords = pts.map((v, i) => [
          padL + (i / (pts.length - 1)) * (W - padL - padR),
          padT + (1 - (v - minV) / span) * (H - padT - padB)
        ]);
        const strokeCol = activeNav === "reliability" ? "var(--err)" : "var(--accent)";
        const gridLines = [0, 0.5, 1].map((t) => {{
          const y = padT + t * (H - padT - padB);
          const val = maxV - t * span;
          const lbl = val >= 100 ? Math.round(val) : val.toFixed(1);
          return (
            '<line x1="' + padL + '" y1="' + y.toFixed(1) + '" x2="' + (W - padR) + '" y2="' + y.toFixed(1) + '" stroke="var(--border-soft)" stroke-width="1"/>' +
            '<text x="' + (padL - 8) + '" y="' + (y + 4).toFixed(1) + '" text-anchor="end" fill="var(--muted)" font-family="var(--font-display)" font-size="11">' + lbl + "</text>"
          );
        }}).join("");
        const poly = coords.map(([x, y]) => x.toFixed(1) + "," + y.toFixed(1)).join(" ");
        const squares = coords.map(([x, y]) =>
          '<rect x="' + (x - 3.5).toFixed(1) + '" y="' + (y - 3.5).toFixed(1) + '" width="7" height="7" fill="' + strokeCol + '"/>'
        ).join("");
        svg.innerHTML =
          gridLines +
          '<polyline points="' + poly + '" fill="none" stroke="' + strokeCol + '" stroke-width="2" stroke-linejoin="miter"/>' +
          squares;
      }}

      function renderGlyphs() {{
        const chars = "GHNT0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz.,:;+-=*/%€$°×÷≠≤≥↑↓→←ΔμÄÖÜäöüß";
        const host = document.getElementById("glyph-grid");
        host.innerHTML = [...chars].map((ch) => '<div class="glyph-cell">' + ch + "</div>").join("");
      }}

      function renderCrystalSwatches() {{
        const host = document.getElementById("crystal-swatches");
        const crystal = DATA.tokens.palette.crystal;
        host.innerHTML = Object.entries(crystal).map(([name, info]) => {{
          const darkInk = ["ice-100", "ice-200", "crystal-300", "crystal-400"].includes(name);
          const ink = darkInk ? "#07111e" : "#eef6ff";
          return (
            '<button type="button" class="swatch ghnt-glass" data-glass-specular data-copy="' + info.hex + '" data-label="' + name + '">' +
            '<div class="swatch-chip" style="background:' + info.hex + ';color:' + ink + '">' + info.hex + "</div>" +
            '<div class="swatch-meta">' +
            '<span class="swatch-name">' + name + "</span>" +
            '<span class="swatch-code">' + info.role + "</span>" +
            "</div></button>"
          );
        }}).join("");
        host.querySelectorAll("[data-copy]").forEach((el) => {{
          el.addEventListener("click", () => copyText(el.dataset.copy, el.dataset.label));
        }});
        if (window.GHNTGlass) window.GHNTGlass.bind(host);
      }}

      function renderThemeSwatches() {{
        const mode = currentThemeName();
        const pal = DATA.tokens.palette[mode];
        const cr = DATA.contrast[mode];
        const keys = ["bg", "surface", "surface-2", "fg", "fg-2", "muted", "accent", "ok", "warn", "err", "cache", "border-ctrl"];
        const host = document.getElementById("theme-swatches");
        host.innerHTML = keys.map((k) => {{
          const hex = pal[k];
          const ratio = cr[k] ? cr[k].toFixed(2) + ":1" : mode;
          const isLightChip = (mode === "light" && ["bg", "surface", "surface-2"].includes(k)) ||
            (mode === "dark" && ["fg", "fg-2", "accent", "ok", "warn", "err", "cache"].includes(k));
          const ink = isLightChip ? "#07111e" : "#eef6ff";
          return (
            '<button type="button" class="swatch ghnt-glass" data-glass-specular data-copy="' + hex + '" data-label="--ghnt-' + k + '">' +
            '<div class="swatch-chip" style="background:' + hex + ';color:' + ink + '">' + ratio + "</div>" +
            '<div class="swatch-meta">' +
            '<span class="swatch-name">--ghnt-' + k + "</span>" +
            '<span class="swatch-code">' + hex + "</span>" +
            "</div></button>"
          );
        }}).join("");
        host.querySelectorAll("[data-copy]").forEach((el) => {{
          el.addEventListener("click", () => copyText(el.dataset.copy, el.dataset.label));
        }});
        if (window.GHNTGlass) window.GHNTGlass.bind(host);
      }}

      function renderLogos() {{
        const host = document.getElementById("logo-grid");
        host.innerHTML = DATA.markIds.map((id) => {{
          const svg = DATA.svgs[id][logoVariant];
          return (
            '<div class="logo-card ghnt-glass ghnt-sheen" data-glass-specular>' +
            '<div class="logo-preview">' +
            '<div class="lg">' + svg + "</div>" +
            '<div class="sm" title="20px sidebar scale">' + svg + "</div>" +
            "</div>" +
            '<div class="logo-foot">' +
            '<span class="logo-name">' + DATA.markLabels[id] + "</span>" +
            '<button type="button" class="btn-copy" data-svg-id="' + id + '">Copy SVG</button>' +
            "</div>" +
            '<span class="logo-motif">' + DATA.markMotifs[id] + "</span>" +
            "</div>"
          );
        }}).join("");
        host.querySelectorAll("[data-svg-id]").forEach((btn) => {{
          btn.addEventListener("click", () => {{
            const id = btn.dataset.svgId;
            const ns = "http" + "://www.w3.org/2000/svg";
            const standalone = DATA.svgs[id][logoVariant].replace("<svg ", '<svg xmlns="' + ns + '" ');
            copyText(standalone, DATA.markLabels[id] + " SVG");
          }});
        }});
        if (window.GHNTGlass) window.GHNTGlass.bind(host);
      }}

      document.querySelectorAll("[data-scheme]").forEach((btn) => {{
        btn.addEventListener("click", () => applyScheme(btn.dataset.scheme));
      }});
      const stored = (() => {{ try {{ return localStorage.getItem("ghnt-color-scheme"); }} catch (e) {{ return null; }} }})();
      applyScheme(stored === "light" || stored === "dark" ? stored : "system");

      document.querySelectorAll("[data-glass-mode]").forEach((btn) => {{
        btn.addEventListener("click", () => {{
          const m = btn.dataset.glassMode;
          document.documentElement.setAttribute("data-glass", m);
          document.querySelectorAll("[data-glass-mode]").forEach((b) => b.setAttribute("aria-pressed", String(b === btn)));
        }});
      }});

      document.querySelectorAll("[data-sbmode]").forEach((btn) => {{
        btn.addEventListener("click", () => {{
          sbMode = btn.dataset.sbmode;
          document.querySelectorAll("[data-sbmode]").forEach((b) => b.setAttribute("aria-pressed", String(b === btn)));
          renderSidebar();
        }});
      }});

      document.querySelectorAll("[data-variant]").forEach((btn) => {{
        btn.addEventListener("click", () => {{
          logoVariant = btn.dataset.variant;
          document.querySelectorAll("[data-variant]").forEach((b) => b.setAttribute("aria-pressed", String(b === btn)));
          renderLogos();
        }});
      }});

      document.querySelectorAll("[data-dock]").forEach((btn) => {{
        btn.addEventListener("click", () => {{
          const id = btn.dataset.dock;
          document.querySelectorAll("[data-dock]").forEach((b) => b.setAttribute("aria-pressed", String(b === btn)));
          document.getElementById("dock-readout").textContent = DATA.markLabels[id];
        }});
      }});

      document.getElementById("btn-sheen-demo").addEventListener("click", () => {{
        activeNav = "logs";
        renderSidebar();
        renderStage();
        document.getElementById("preview").scrollIntoView({{ behavior: "smooth" }});
      }});

      const tester = document.getElementById("type-tester");
      const sizeInput = document.getElementById("type-size");
      const sizeVal = document.getElementById("type-size-val");
      document.querySelectorAll("[data-weight]").forEach((btn) => {{
        btn.addEventListener("click", () => {{
          tester.style.fontWeight = btn.dataset.weight;
          document.querySelectorAll("[data-weight]").forEach((b) => b.setAttribute("aria-pressed", String(b === btn)));
        }});
      }});
      sizeInput.addEventListener("input", () => {{
        tester.style.fontSize = sizeInput.value + "px";
        sizeVal.textContent = sizeInput.value + "px";
      }});

      window.matchMedia("(prefers-color-scheme: dark)").addEventListener("change", () => {{
        if (document.querySelector('meta[name="color-scheme"]').content === "light dark") {{
          renderThemeSwatches();
        }}
      }});

      renderSidebar();
      renderStage();
      renderGlyphs();
      renderCrystalSwatches();
      renderThemeSwatches();
      renderLogos();
      if (window.GHNTGlass) window.GHNTGlass.bind(document);
    }})();
  </script>
</body>
</html>
"""
    out = ROOT / "brand-book.html"
    out.write_text(html, encoding="utf-8")
    print(f"Wrote {out} ({out.stat().st_size} bytes, offline=True)")


if __name__ == "__main__":
    main()
