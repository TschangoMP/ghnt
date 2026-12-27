#!/usr/bin/env python3
"""Generate the GHNT primary mark and 8 sidebar crystal logos as crisp flat-faceted SVGs.

All marks share one 64x64 mineral geometry system:
  - 45-degree chamfered edges, zero blur/glow/soft gradients.
  - Consistent 135-degree (top-left) specular directional lighting across flat crystal facets.
  - Emits three variants per mark:
      1. logos/<id>.svg          — Full crystal emblem on dark chamfered mineral die
      2. logos/sidebar/<id>.svg  — Floating faceted crystal mark (transparent, sharp on dark & light)
      3. logos/mono/<id>.svg     — Monochrome faceted mark using currentColor + stepped opacities
"""
from __future__ import annotations

from pathlib import Path
from typing import NamedTuple

# Calibrated GHNT Gahnite Crystal Palette (flat cleavage planes)
ICE = "#dff3ff"       # 1. Specular top-left plane (clean ice highlight)
GLACIER = "#9ed7ff"   # 2. Lit highlight plane (readable on both dark & white)
CRYSTAL = "#63bfff"   # 3. Upper-mid plane
ACCENT = "#389eff"    # 4. Mid table facet
GAHNITE = "#1c7ae4"   # 5. Core blue facet
SAPPHIRE = "#1358be"  # 6. Lower-right shaded facet
ABYSS = "#0f3f92"     # 7. Deep shadow facet
DIE_DARK = "#0c172b"  # Mineral die body (dark side)
DIE_MID = "#13233e"   # Mineral die body (lit side)
BG_TILE = "#0b1018"   # Favicon backing

# Light-safe specular swap for floating marks (keeps edge contrast on pure white)
SIDEBAR_LIGHT_MAP = {
    ICE: "#c4e8ff",
}

MONO_ALPHA = {
    ICE: "1",
    GLACIER: "0.86",
    CRYSTAL: "0.72",
    ACCENT: "0.62",
    GAHNITE: "0.52",
    SAPPHIRE: "0.42",
    ABYSS: "0.32",
}


class Poly(NamedTuple):
    pts: tuple[tuple[float, float], ...]
    color: str


def _fmt_pts(pts: tuple[tuple[float, float], ...]) -> str:
    return " ".join(f"{x:g},{y:g}" for x, y in pts)


def _scale_polys(polys: list[Poly], scale: float, cx: float = 32.0, cy: float = 32.0) -> list[Poly]:
    out = []
    for p in polys:
        npts = tuple((round(cx + (x - cx) * scale, 2), round(cy + (y - cy) * scale, 2)) for x, y in p.pts)
        out.append(Poly(npts, p.color))
    return out


# Outer chamfered octagonal die (4 faceted rim planes + 2-plane dark mineral core)
DIE_RIM_AND_BODY: list[Poly] = [
    Poly(((20, 3), (44, 3), (42.5, 6.5), (21.5, 6.5), (6.5, 21.5), (6.5, 42.5), (3, 44), (3, 20)), GLACIER),
    Poly(((44, 3), (61, 20), (57.5, 21.5), (42.5, 6.5)), CRYSTAL),
    Poly(((61, 20), (61, 44), (44, 61), (20, 61), (21.5, 57.5), (42.5, 57.5), (57.5, 42.5), (57.5, 21.5)), ABYSS),
    Poly(((3, 44), (20, 61), (21.5, 57.5), (6.5, 42.5)), GAHNITE),
    Poly(((21.5, 6.5), (42.5, 6.5), (57.5, 21.5), (6.5, 42.5), (6.5, 21.5)), DIE_MID),
    Poly(((57.5, 21.5), (57.5, 42.5), (42.5, 57.5), (21.5, 57.5), (6.5, 42.5)), DIE_DARK),
]


def logo_definitions() -> dict[str, tuple[str, float, list[Poly]]]:
    """Return {id: (label, emblem_inner_scale, polygons_in_64x64)}."""
    return {
        # 0. Primary GHNT Mark — Brilliant-cut Octahedral Gahnite Gem
        "ghnt": (
            "GHNT",
            0.66,
            [
                Poly(((32, 6), (32, 19), (19, 32), (6, 32)), ICE),
                Poly(((32, 6), (58, 32), (45, 32), (32, 19)), CRYSTAL),
                Poly(((6, 32), (19, 32), (32, 45), (32, 58)), GAHNITE),
                Poly(((58, 32), (32, 58), (32, 45), (45, 32)), ABYSS),
                # Central elevated crystal table split into two planar specular faces
                Poly(((32, 19), (45, 32), (19, 32)), GLACIER),
                Poly(((19, 32), (45, 32), (32, 45)), ACCENT),
            ],
        ),
        # 1. Overview — Three Ascending Cleaved Crystal Telemetry Pillars
        "overview": (
            "Overview",
            0.60,
            [
                # Left short crystal pillar (x=7..19, y=33..56)
                Poly(((13, 33), (19, 39), (13, 41), (7, 39)), ICE),
                Poly(((7, 39), (13, 41), (13, 56), (7, 56)), GLACIER),
                Poly(((13, 41), (19, 39), (19, 56), (13, 56)), GAHNITE),
                # Center medium crystal pillar (x=25..39, y=21..56)
                Poly(((32, 21), (39, 28), (32, 30), (25, 28)), ICE),
                Poly(((25, 28), (32, 30), (32, 56), (25, 56)), CRYSTAL),
                Poly(((32, 30), (39, 28), (39, 56), (32, 56)), SAPPHIRE),
                # Right tall crystal obelisk (x=45..57, y=8..56)
                Poly(((51, 8), (57, 15), (51, 18), (45, 15)), ICE),
                Poly(((45, 15), (51, 18), (51, 56), (45, 56)), GLACIER),
                Poly(((51, 18), (57, 15), (57, 56), (51, 56)), ABYSS),
            ],
        ),
        # 2. Trends — Clean Cleaved Crystal Trajectory Shard & Octahedral Apex
        "trends": (
            "Trends",
            0.60,
            [
                # Bold ascending faceted crystal trajectory (no stray sub-shapes)
                # Upper specular bevel ribbon
                Poly(((6, 47), (25, 24), (34, 33), (45, 20), (49, 24), (34, 41), (25, 32), (10, 52)), ICE),
                # Lower shaded crystal ribbon
                Poly(((10, 52), (25, 32), (34, 41), (49, 24), (53, 28), (34, 49), (25, 40), (14, 56)), GAHNITE),
                # Sharp faceted crystal arrowhead (34,10)-(58,10)-(58,34)
                Poly(((34, 10), (58, 10), (48, 20), (39, 20)), GLACIER),
                Poly(((58, 10), (58, 34), (48, 29), (48, 20)), SAPPHIRE),
                # Inner crystal wedge anchoring arrowhead to trajectory
                Poly(((39, 20), (48, 20), (48, 29)), ACCENT),
            ],
        ),
        # 3. Explore — Octagonal Mineral Inspection Loupe (clean mitered collar)
        "explore": (
            "Explore",
            0.60,
            [
                # Chamfered octagonal crystal lens rim (centered 26,26)
                Poly(((18, 6), (34, 6), (31, 14), (21, 14), (14, 21), (14, 31), (6, 34), (6, 18)), ICE),
                Poly(((34, 6), (46, 18), (38, 21), (31, 14)), CRYSTAL),
                Poly(((46, 18), (46, 34), (34, 46), (18, 46), (21, 38), (31, 38), (38, 31), (38, 21)), SAPPHIRE),
                Poly(((6, 34), (18, 46), (21, 38), (14, 31)), GAHNITE),
                # Inner crisp mineral refraction glint inside aperture
                Poly(((20, 19), (28, 19), (20, 27)), GLACIER),
                Poly(((28, 19), (33, 24), (24, 33), (20, 27)), ACCENT),
                # Clean flush-joined 45-deg crystal handle starting cleanly on outer bottom-right bevel
                Poly(((43, 37), (59, 53), (55, 55), (40, 40)), ICE),
                Poly(((40, 40), (55, 55), (53, 59), (37, 43)), ABYSS),
            ],
        ),
        # 4. Logs — Staggered 45-deg Beveled Crystal Strata Bars
        "logs": (
            "Logs",
            0.60,
            [
                # Top full crystal bar (x=6..58, y=10..21)
                Poly(((10, 10), (58, 10), (54, 15.5), (6, 15.5)), ICE),
                Poly(((6, 15.5), (54, 15.5), (50, 21), (6, 21)), ACCENT),
                # Middle crystal bar (x=6..46, y=27..38)
                Poly(((10, 27), (46, 27), (42, 32.5), (6, 32.5)), GLACIER),
                Poly(((6, 32.5), (42, 32.5), (38, 38), (6, 38)), GAHNITE),
                # Bottom short crystal bar (x=6..32, y=44..55)
                Poly(((10, 44), (32, 44), (28, 49.5), (6, 49.5)), CRYSTAL),
                Poly(((6, 49.5), (28, 49.5), (24, 55), (6, 55)), SAPPHIRE),
                # Trailing diamond index crystal
                Poly(((48, 42), (56, 49.5), (48, 49.5)), ICE),
                Poly(((48, 42), (48, 49.5), (40, 49.5)), GLACIER),
                Poly(((40, 49.5), (48, 49.5), (48, 57)), GAHNITE),
                Poly(((48, 49.5), (56, 49.5), (48, 57)), ABYSS),
            ],
        ),
        # 5. Cache — Stacked Suspended Hexagonal Crystal Wafers (clean vertical top axis)
        "cache": (
            "Cache",
            0.62,
            [
                # Top hexagonal crystal wafer split cleanly along its central vertical crystal ridge
                Poly(((32, 7), (32, 27), (8, 17)), ICE),
                Poly(((32, 7), (56, 17), (32, 27)), GLACIER),
                Poly(((8, 17), (32, 27), (32, 34), (8, 24)), ACCENT),
                Poly(((32, 27), (56, 17), (56, 24), (32, 34)), SAPPHIRE),
                # Middle crystal wafer
                Poly(((8, 30), (32, 40), (32, 46), (8, 36)), CRYSTAL),
                Poly(((32, 40), (56, 30), (56, 36), (32, 46)), GAHNITE),
                # Bottom crystal wafer
                Poly(((8, 42), (32, 52), (32, 58), (8, 48)), GAHNITE),
                Poly(((32, 52), (56, 42), (56, 48), (32, 58)), ABYSS),
            ],
        ),
        # 6. Compare — Twin Mirrored Chamfered Crystal Monoliths (wider clear cleavage channel)
        "compare": (
            "Compare",
            0.60,
            [
                # Left monolith (x=6..26, y=9..55)
                Poly(((14, 9), (26, 9), (26, 22), (16, 22), (6, 18)), ICE),
                Poly(((6, 18), (16, 22), (16, 42), (6, 46)), GLACIER),
                Poly(((16, 22), (26, 22), (26, 42), (16, 42)), CRYSTAL),
                Poly(((6, 46), (16, 42), (26, 42), (26, 55), (14, 55)), GAHNITE),
                # Right monolith (x=38..58, y=9..55)
                Poly(((38, 9), (50, 9), (58, 18), (48, 22), (38, 22)), CRYSTAL),
                Poly(((38, 22), (48, 22), (48, 42), (38, 42)), GAHNITE),
                Poly(((48, 22), (58, 18), (58, 46), (48, 42)), SAPPHIRE),
                Poly(((38, 42), (48, 42), (58, 46), (50, 55), (38, 55)), ABYSS),
                # Central octahedral fulcrum diamond
                Poly(((32, 23), (36, 32), (32, 32)), ICE),
                Poly(((32, 23), (32, 32), (28, 32)), GLACIER),
                Poly(((28, 32), (32, 32), (32, 41)), ACCENT),
                Poly(((32, 32), (36, 32), (32, 41)), SAPPHIRE),
            ],
        ),
        # 7. Benchmarks — Octagonal Crystal Chronometer / Speed Gauge
        "bench": (
            "Benchmarks",
            0.60,
            [
                # Top faceted stopwatch crown button (x=23..41, y=5..11)
                Poly(((25, 5), (39, 5), (39, 10), (25, 10)), ICE),
                Poly(((32, 5), (39, 5), (39, 10), (32, 10)), CRYSTAL),
                # Stem collar
                Poly(((29, 10), (35, 10), (35, 14), (29, 14)), GAHNITE),
                # Chamfered octagonal crystal bezel centered at (32, 36), outer R=22, inner R=13
                Poly(((23, 14), (41, 14), (37, 22), (27, 22), (18, 31), (18, 41), (10, 45), (10, 27)), ICE),
                Poly(((41, 14), (54, 27), (46, 31), (37, 22)), CRYSTAL),
                Poly(((54, 27), (54, 45), (41, 58), (23, 58), (27, 50), (37, 50), (46, 41), (46, 31)), SAPPHIRE),
                Poly(((10, 45), (23, 58), (27, 50), (18, 41)), GAHNITE),
                # Sharp faceted crystal dial needle pointing up-right (45-deg speed peak)
                Poly(((30, 34), (42, 24), (43, 25), (34, 38)), ICE),
                Poly(((34, 38), (43, 25), (44, 26), (35, 39)), ACCENT),
                # Center octahedral hub diamond
                Poly(((32, 31), (37, 36), (27, 36)), GLACIER),
                Poly(((27, 36), (37, 36), (32, 41)), ABYSS),
            ],
        ),
        # 8. Reliability — Four-Plane Octahedral Aegis Crystal Shield
        "reliability": (
            "Reliability",
            0.62,
            [
                Poly(((18, 7), (32, 7), (32, 19), (21, 30), (9, 30), (9, 16)), ICE),
                Poly(((32, 7), (46, 7), (55, 16), (55, 30), (43, 30), (32, 19)), CRYSTAL),
                Poly(((9, 30), (21, 30), (32, 42), (32, 58), (14, 43)), GAHNITE),
                Poly(((43, 30), (55, 30), (50, 43), (32, 58), (32, 42)), ABYSS),
                Poly(((32, 19), (43, 30), (21, 30)), GLACIER),
                Poly(((21, 30), (43, 30), (32, 42)), ACCENT),
            ],
        ),
    }


def _svg_doc(
    polys: list[Poly],
    *,
    aria_label: str,
    svg_class: str | None = None,
    mono: bool = False,
    light_safe: bool = False,
    bg_rect: str | None = None,
) -> str:
    cls = f' class="{svg_class}"' if svg_class else ""
    lines = [
        f'<svg xmlns="http://www.w3.org/2000/svg"{cls} viewBox="0 0 64 64" fill="none" role="img" aria-label="{aria_label}">'
    ]
    if bg_rect:
        lines.append(f'  <rect width="64" height="64" rx="14" fill="{bg_rect}"/>')
    for poly in polys:
        pts = _fmt_pts(poly.pts)
        if mono:
            alpha = MONO_ALPHA.get(poly.color, "0.65")
            op = "" if alpha == "1" else f' fill-opacity="{alpha}"'
            lines.append(f'  <polygon points="{pts}" fill="currentColor"{op}/>')
        else:
            fill = SIDEBAR_LIGHT_MAP.get(poly.color, poly.color) if light_safe else poly.color
            lines.append(f'  <polygon points="{pts}" fill="{fill}"/>')
    lines.append("</svg>\n")
    return "\n".join(lines)


def _write_wordmark(out_path: Path, text_fill: str = "#eef6ff") -> None:
    """Standalone horizontal GHNT crystal lockup SVG."""
    _, scale, g_polys = logo_definitions()["ghnt"]
    mark_polys = DIE_RIM_AND_BODY + _scale_polys(g_polys, scale)
    mark_str = "\n".join(f'    <polygon points="{_fmt_pts(p.pts)}" fill="{p.color}"/>' for p in mark_polys)
    svg = f"""<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 264 64" fill="none" role="img" aria-label="GHNT logo">
  <g>
{mark_str}
  </g>
  <g fill="{text_fill}" transform="translate(80, 12)">
    <path d="M35 12H27V7L23 3H11L7 7V33L11 37H23L27 33V24H17V18H35V33L28 40H7L0 33V7L7 0H28L35 7V12Z"/>
    <path d="M45 0H53V16H69V0H77V40H69V23H53V40H45V0Z"/>
    <path d="M88 0H98L113 27V0H121V40H111L96 13V40H88V0Z"/>
    <path d="M131 0H167V7H153V40H145V7H131V0Z"/>
  </g>
</svg>
"""
    out_path.write_text(svg, encoding="utf-8")


def main() -> None:
    base = Path(__file__).resolve().parent.parent / "logos"
    sidebar_dir = base / "sidebar"
    mono_dir = base / "mono"
    for d in (base, sidebar_dir, mono_dir):
        d.mkdir(parents=True, exist_ok=True)

    defs = logo_definitions()
    for key, (label, inner_scale, raw_polys) in defs.items():
        emblem_polys = DIE_RIM_AND_BODY + _scale_polys(raw_polys, inner_scale)
        (base / f"{key}.svg").write_text(
            _svg_doc(emblem_polys, aria_label=f"GHNT {label} emblem" if key != "ghnt" else "GHNT logo"),
            encoding="utf-8",
        )
        (sidebar_dir / f"{key}.svg").write_text(
            _svg_doc(raw_polys, aria_label=f"{label} icon", light_safe=True),
            encoding="utf-8",
        )
        (mono_dir / f"{key}.svg").write_text(
            _svg_doc(raw_polys, aria_label=f"{label} monochrome icon", mono=True),
            encoding="utf-8",
        )

    _, g_scale, g_polys = defs["ghnt"]
    fav_polys = _scale_polys(DIE_RIM_AND_BODY, 0.86) + _scale_polys(g_polys, g_scale * 0.86)
    (base / "ghnt-favicon.svg").write_text(
        _svg_doc(fav_polys, aria_label="GHNT favicon", bg_rect=BG_TILE),
        encoding="utf-8",
    )
    _write_wordmark(base / "ghnt-wordmark.svg", "#eef6ff")
    _write_wordmark(base / "ghnt-wordmark-light.svg", "#0c1726")
    print(f"Generated {len(defs)} emblem SVGs, {len(defs)} sidebar SVGs, {len(defs)} mono SVGs + favicon + dark/light wordmarks.")


if __name__ == "__main__":
    main()
