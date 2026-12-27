#!/usr/bin/env python3
"""Build the GHNT Display custom typeface (.ttf, .otf, .woff2).

Geometry:
  - Architectural grotesque proportions with 45-degree octagonal crystal chamfers
    on curved bowls (gahnite cleavage DNA), while straight pillars remain sharp 90 deg.
  - Strict tabular figures (0-9 share identical advance width) for numbers-heavy UIs.
  - Optical stroke compensation (horizontal bars ~87% of vertical stems, exact
    perpendicular thickness on 45 deg bevels and arbitrary diagonals).
  - Exports Medium (500) and Bold (700) in TTF, OTF, and WOFF2.
"""
from __future__ import annotations

import math
from dataclasses import dataclass
from pathlib import Path

from fontTools.feaLib.builder import addOpenTypeFeaturesFromString
from fontTools.fontBuilder import FontBuilder
from fontTools.pens.t2CharStringPen import T2CharStringPen
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.ttLib import TTFont, newTable
from fontTools.ttLib.tables._k_e_r_n import KernTable_format_0

UPM = 1000
ASCENDER = 820
DESCENDER = -200
CAP = 720
XH = 524
SQRT2 = math.sqrt(2.0)

Point = tuple[int, int]
Contour = list[Point]


@dataclass(frozen=True)
class WeightSpec:
    style: str
    ps_suffix: str
    weight_class: int
    sv: int       # vertical stem width (caps)
    sh: int       # horizontal bar thickness (caps)
    lsv: int      # vertical stem width (lowercase)
    lsh: int      # horizontal bar thickness (lowercase)
    cut_cap: int  # outer 45-deg chamfer on capitals / digits
    cut_x: int    # outer 45-deg chamfer on lowercase
    sb: int       # base sidebearing
    fig_adv: int  # strict tabular figure advance width
    cap_w: int    # standard uppercase box width (O, H, N, G, etc.)
    lc_w: int     # standard lowercase box width (o, n, e, etc.)
    is_bold: bool


REGULAR = WeightSpec(
    style="Regular",
    ps_suffix="Regular",
    weight_class=400,
    sv=74,
    sh=64,
    lsv=68,
    lsh=58,
    cut_cap=106,
    cut_x=84,
    sb=56,
    fig_adv=610,
    cap_w=534,
    lc_w=454,
    is_bold=False,
)

MEDIUM = WeightSpec(
    style="Medium",
    ps_suffix="Medium",
    weight_class=500,
    sv=90,
    sh=78,
    lsv=84,
    lsh=72,
    cut_cap=116,
    cut_x=92,
    sb=52,
    fig_adv=610,
    cap_w=540,
    lc_w=460,
    is_bold=False,
)

BOLD = WeightSpec(
    style="Bold",
    ps_suffix="Bold",
    weight_class=700,
    sv=120,
    sh=102,
    lsv=110,
    lsh=94,
    cut_cap=132,
    cut_x=104,
    sb=48,
    fig_adv=636,
    cap_w=564,
    lc_w=484,
    is_bold=True,
)


def _signed_area(pts: Contour) -> float:
    area = 0.0
    n = len(pts)
    for i in range(n):
        x0, y0 = pts[i]
        x1, y1 = pts[(i + 1) % n]
        area += x0 * y1 - x1 * y0
    return 0.5 * area


def _clean_pts(pts: list[tuple[float, float]]) -> Contour:
    rounded = [(int(round(x)), int(round(y))) for x, y in pts]
    out: Contour = []
    for p in rounded:
        if not out or out[-1] != p:
            out.append(p)
    while len(out) > 1 and out[0] == out[-1]:
        out.pop()
    # Drop collinear middle vertices along axis-aligned or exact 45-deg segments
    cleaned: Contour = []
    n = len(out)
    for i in range(n):
        p0 = out[(i - 1) % n]
        p1 = out[i]
        p2 = out[(i + 1) % n]
        cross = (p1[0] - p0[0]) * (p2[1] - p1[1]) - (p1[1] - p0[1]) * (p2[0] - p1[0])
        if cross != 0:
            cleaned.append(p1)
    return cleaned if len(cleaned) >= 3 else out


def wind(pts: list[tuple[float, float]], *, hole: bool = False) -> Contour:
    """Return TrueType-wound contour: CW (area < 0) for outer, CCW (area > 0) for hole."""
    c = _clean_pts(pts)
    if len(c) < 3:
        return c
    area = _signed_area(c)
    want_ccw = hole
    if (area > 0) != want_ccw:
        c.reverse()
    return c


def inner_cut(c_out: float, sv: float, sh: float) -> float:
    """Exact inner chamfer so 45-deg bevel thickness matches optical stem average."""
    return max(0.0, c_out - 0.2928932188 * (sv + sh))


def rect(x0: float, y0: float, x1: float, y1: float, *, hole: bool = False) -> Contour:
    return wind([(x0, y0), (x0, y1), (x1, y1), (x1, y0)], hole=hole)


def oct_rect(
    x0: float,
    y0: float,
    x1: float,
    y1: float,
    *,
    tl: float = 0,
    tr: float = 0,
    br: float = 0,
    bl: float = 0,
    hole: bool = False,
) -> Contour:
    pts: list[tuple[float, float]] = [
        (x0 + bl, y0),
        (x0, y0 + bl),
        (x0, y1 - tl),
        (x0 + tl, y1),
        (x1 - tr, y1),
        (x1, y1 - tr),
        (x1, y0 + br),
        (x1 - br, y0),
    ]
    return wind(pts, hole=hole)


def oct_ring(
    x0: float,
    y0: float,
    x1: float,
    y1: float,
    sv: float,
    sh: float,
    c: float,
    *,
    tl: bool = True,
    tr: bool = True,
    br: bool = True,
    bl: bool = True,
) -> list[Contour]:
    ci = inner_cut(c, sv, sh)
    outer = oct_rect(
        x0, y0, x1, y1,
        tl=c if tl else 0,
        tr=c if tr else 0,
        br=c if br else 0,
        bl=c if bl else 0,
    )
    hole = oct_rect(
        x0 + sv, y0 + sh, x1 - sv, y1 - sh,
        tl=ci if tl else 0,
        tr=ci if tr else 0,
        br=ci if br else 0,
        bl=ci if bl else 0,
        hole=True,
    )
    return [outer, hole]


def diag_hcap(x0: float, y0: float, x1: float, y1: float, w: float) -> Contour:
    """Diagonal stroke from (x0,y0) to (x1,y1) with horizontal end caps and perp width w."""
    dx = x1 - x0
    dy = y1 - y0
    hw = w * math.hypot(dx, dy) / abs(dy)
    half = hw * 0.5
    return wind([
        (x0 - half, y0),
        (x1 - half, y1),
        (x1 + half, y1),
        (x0 + half, y0),
    ])


def diag_perp(x0: float, y0: float, x1: float, y1: float, w: float) -> Contour:
    """Diagonal bar from (x0,y0) to (x1,y1) with perpendicular square caps."""
    dx = x1 - x0
    dy = y1 - y0
    ln = math.hypot(dx, dy)
    nx = -dy / ln * (w * 0.5)
    ny = dx / ln * (w * 0.5)
    return wind([
        (x0 + nx, y0 + ny),
        (x1 + nx, y1 + ny),
        (x1 - nx, y1 - ny),
        (x0 - nx, y0 - ny),
    ])


def c_bowl(
    x0: float,
    y0: float,
    x1: float,
    y1: float,
    sv: float,
    sh: float,
    c: float,
    gap_y0: float,
    gap_y1: float,
    *,
    spur_x: float | None = None,
    spur_y: float | None = None,
) -> Contour:
    """Single non-overlapping open octagonal C/G bowl polygon."""
    ci = inner_cut(c, sv, sh)
    pts: list[tuple[float, float]] = [
        # Outer perimeter starting at bottom of opening, going CW around C
        (x1, gap_y0),
        (x1, y0 + c),
        (x1 - c, y0),
        (x0 + c, y0),
        (x0, y0 + c),
        (x0, y1 - c),
        (x0 + c, y1),
        (x1 - c, y1),
        (x1, y1 - c),
        (x1, gap_y1),
        # Step inward at top terminal
        (x1 - sv, gap_y1),
        (x1 - sv, y1 - sh - ci),
        (x1 - sv - ci, y1 - sh),
        (x0 + sv + ci, y1 - sh),
        (x0 + sv, y1 - sh - ci),
        (x0 + sv, y0 + sh + ci),
        (x0 + sv + ci, y0 + sh),
        (x1 - sv - ci, y0 + sh),
        (x1 - sv, y0 + sh + ci),
    ]
    if spur_x is not None and spur_y is not None:
        # G-style crystal horizontal spur projecting inward from right wall
        spur_bot = spur_y - sh
        pts.extend([
            (x1 - sv, spur_bot),
            (spur_x, spur_bot),
            (spur_x, spur_y),
            (x1, spur_y),
        ])
        # Replace starting point with spur_y cleanly:
        pts[0] = (x1, spur_y)
    else:
        pts.append((x1 - sv, gap_y0))
    return wind(pts)


def s_glyph(x0: float, y0: float, x1: float, y1: float, sv: float, sh: float, c: float) -> Contour:
    """Clean continuous faceted octagonal S (single non-overlapping polygon)."""
    h = y1 - y0
    mid = y0 + h * 0.515
    mh = sh * 0.96
    my0 = mid - mh * 0.5
    my1 = mid + mh * 0.5
    c_top = c * 0.88
    c_bot = c * 0.94
    c_mid = c * 0.70
    ci_top = inner_cut(c_top, sv, sh)
    ci_bot = inner_cut(c_bot, sv, sh)
    ci_mid = inner_cut(c_mid, sv, mh)
    top_term_y = min(y1 - c_top - 22, mid + h * 0.16)
    bot_term_y = max(y0 + c_bot + 22, mid - h * 0.16)
    # Slight optical top inset so S isn't top-heavy
    tx0 = x0 + 8
    tx1 = x1 - 8

    pts: list[tuple[float, float]] = [
        # Start at bottom-left terminal outer edge
        (x0, bot_term_y),
        (x0, y0 + c_bot),
        (x0 + c_bot, y0),
        (x1 - c_bot, y0),
        (x1, y0 + c_bot),
        (x1, my1 - c_mid),
        (x1 - c_mid, my1),
        # Upper-inner turn along top bar of waist
        (tx0 + sv + ci_mid, my1),
        (tx0 + sv, my1 + ci_mid),
        (tx0 + sv, y1 - sh - ci_top),
        (tx0 + sv + ci_top, y1 - sh),
        (tx1 - sv - ci_top, y1 - sh),
        (tx1 - sv, y1 - sh - ci_top),
        (tx1 - sv, top_term_y),
        # Step to top-right terminal outer edge
        (tx1, top_term_y),
        (tx1, y1 - c_top),
        (tx1 - c_top, y1),
        (tx0 + c_top, y1),
        (tx0, y1 - c_top),
        (tx0, my0 + c_mid),
        (tx0 + c_mid, my0),
        # Lower-inner turn along bottom bar of waist
        (x1 - sv - ci_mid, my0),
        (x1 - sv, my0 - ci_mid),
        (x1 - sv, y0 + sh + ci_bot),
        (x1 - sv - ci_bot, y0 + sh),
        (x0 + sv + ci_bot, y0 + sh),
        (x0 + sv, y0 + sh + ci_bot),
        (x0 + sv, bot_term_y),
    ]
    return wind(pts)


def build_glyphs(sp: WeightSpec) -> tuple[dict[str, list[Contour]], dict[str, int]]:
    """Build complete glyph outlines and horizontal advances for one weight."""
    glyphs: dict[str, list[Contour]] = {}
    adv: dict[str, int] = {}

    sv, sh = sp.sv, sp.sh
    lsv, lsh = sp.lsv, sp.lsh
    c, cx = sp.cut_cap, sp.cut_x
    sb = sp.sb
    W = sp.cap_w
    LW = sp.lc_w
    FADV = sp.fig_adv
    # Digit active box inside strict tabular advance
    fsb = 50 if not sp.is_bold else 46
    fx0, fx1 = fsb, FADV - fsb

    def add(name: str, contours: list[Contour], width: int) -> None:
        glyphs[name] = contours
        adv[name] = int(round(width))

    # .notdef (faceted crystal diamond box)
    add(".notdef", [
        *oct_ring(sb, 0, sb + W, CAP, sv * 0.7, sh * 0.7, c * 0.8),
        wind([
            (sb + W * 0.5, CAP * 0.5 + 115),
            (sb + W * 0.5 + 115, CAP * 0.5),
            (sb + W * 0.5, CAP * 0.5 - 115),
            (sb + W * 0.5 - 115, CAP * 0.5),
        ]),
    ], W + 2 * sb)

    add("space", [], int(round(W * 0.56)))
    add("nbspace", [], int(round(W * 0.56)))

    # =========================================================================
    # TABULAR FIGURES 0-9 (all exact advanceWidth = FADV)
    # =========================================================================
    # 0: Octagonal crystal zero with subtle interior 45-deg mineral cleavage bar
    f_cut = c * 0.96
    zero_contours = oct_ring(fx0, 0, fx1, CAP, sv, sh, f_cut)
    # Interior cleavage slash spanning cleanly inside counter without touching walls
    cx0 = (fx0 + fx1) * 0.5
    cy0 = CAP * 0.5
    zero_contours.append(diag_perp(cx0 - 82, cy0 - 118, cx0 + 82, cy0 + 118, sv * 0.50))
    add("zero", zero_contours, FADV)

    # 1: Architectural crystal pillar with crisp 45-deg top-left beveled flag + balanced base
    one_cx = FADV * 0.5 + 12
    ox0 = one_cx - sv * 0.5
    ox1 = one_cx + sv * 0.5
    flag_x = fx0 + 62
    flag_y_top = CAP - 122
    flag_y_bot = flag_y_top - sh * 1.05
    one_poly = wind([
        (fx0 + 48, 0),
        (fx0 + 48, sh),
        (ox0, sh),
        (ox0, CAP - sh * 1.15 - 38),
        (flag_x, flag_y_bot),
        (flag_x, flag_y_top),
        (ox0 + 6, CAP),
        (ox1, CAP),
        (ox1, sh),
        (fx1 - 32, sh),
        (fx1 - 32, 0),
    ])
    add("one", [one_poly], FADV)

    # 2: Faceted octagonal crown dropping along a razor diagonal to a flat baseline
    c2 = c * 0.90
    ci2 = inner_cut(c2, sv, sh)
    two_turn = 468
    two_diag_top = 420
    # Compute exact horizontal width of diagonal so stroke matches sv in both Medium & Bold
    d2_dx = (fx1 - sv * 0.5) - (fx0 + sv * 0.5)
    d2_dy = (two_diag_top - 10) - sh
    two_hw = sv * 0.96 * math.hypot(d2_dx, d2_dy) / d2_dy
    two_inner_diag_x = fx0 + two_hw
    two_outer_top_y = two_diag_top - two_hw * (d2_dy / d2_dx)
    two_poly = wind([
        (fx0, 0),
        (fx0, sh + 36),
        (fx1 - sv, two_diag_top),
        (fx1 - sv, CAP - sh - ci2),
        (fx1 - sv - ci2, CAP - sh),
        (fx0 + sv + ci2, CAP - sh),
        (fx0 + sv, CAP - sh - ci2),
        (fx0 + sv, two_turn),
        (fx0, two_turn),
        (fx0, CAP - c2),
        (fx0 + c2, CAP),
        (fx1 - c2, CAP),
        (fx1, CAP - c2),
        (fx1, max(sh + 80, two_outer_top_y + 72)),
        (two_inner_diag_x, sh),
        (fx1, sh),
        (fx1, 0),
    ])
    add("two", [two_poly], FADV)

    # 3: Twin faceted octagonal chambers (upper slightly narrower for optical stability)
    c3t = c * 0.84
    c3b = c * 0.94
    ci3t = inner_cut(c3t, sv, sh)
    ci3b = inner_cut(c3b, sv, sh)
    mid3 = 376
    mh3 = sh * 0.94
    m3_0 = mid3 - mh3 * 0.5
    m3_1 = mid3 + mh3 * 0.5
    ux0 = fx0 + 14
    ux1 = fx1 - 12
    notch = 38 if not sp.is_bold else 32
    three_poly = wind([
        (fx0, 214),
        (fx0, c3b),
        (fx0 + c3b, 0),
        (fx1 - c3b, 0),
        (fx1, c3b),
        (fx1, m3_0 - notch * 0.45),
        (fx1 - notch, mid3),
        (ux1, m3_1 + notch * 0.45),
        (ux1, CAP - c3t),
        (ux1 - c3t, CAP),
        (ux0 + c3t, CAP),
        (ux0, CAP - c3t),
        (ux0, CAP - 208),
        (ux0 + sv, CAP - 208),
        (ux0 + sv, CAP - sh - ci3t),
        (ux0 + sv + ci3t, CAP - sh),
        (ux1 - sv - ci3t, CAP - sh),
        (ux1 - sv, CAP - sh - ci3t),
        (ux1 - sv, m3_1 + 22),
        (ux1 - sv - 22, m3_1),
        (fx0 + 150, m3_1),
        (fx0 + 150, m3_0),
        (fx1 - sv - 24, m3_0),
        (fx1 - sv, m3_0 - 24),
        (fx1 - sv, sh + ci3b),
        (fx1 - sv - ci3b, sh),
        (fx0 + sv + ci3b, sh),
        (fx0 + sv, sh + ci3b),
        (fx0 + sv, 214),
    ])
    add("three", [three_poly], FADV)

    # 4: Crisp closed faceted triangle + sturdy vertical stem + projecting right bar
    stem4_x0 = fx1 - sv - 56
    stem4_x1 = stem4_x0 + sv
    bar4_y0 = 186
    bar4_y1 = bar4_y0 + sh
    # Slope from (fx0, bar4_y1) to (stem4_x0 - 26, CAP)
    apex4_x = stem4_x0 - 14
    slope_dx = apex4_x - fx0
    slope_dy = CAP - bar4_y1
    hw4 = sv * 0.94 * math.hypot(slope_dx, slope_dy) / slope_dy
    in_bot_x = fx0 + hw4
    # Inner triangle top where inner diagonal hits x = stem4_x0
    t_hit = (stem4_x0 - in_bot_x) / slope_dx
    in_top_y = bar4_y1 + t_hit * slope_dy
    four_outer = wind([
        (fx0, bar4_y0),
        (fx0, bar4_y1),
        (apex4_x, CAP),
        (stem4_x1, CAP),
        (stem4_x1, bar4_y1),
        (fx1, bar4_y1),
        (fx1, bar4_y0),
        (stem4_x1, bar4_y0),
        (stem4_x1, 0),
        (stem4_x0, 0),
        (stem4_x0, bar4_y0),
    ])
    four_hole = wind([
        (in_bot_x, bar4_y1),
        (stem4_x0, bar4_y1),
        (stem4_x0, min(CAP - sh, in_top_y)),
    ], hole=True)
    add("four", [four_outer, four_hole], FADV)

    # 5: Razor rectangular top table + taut drop into faceted octagonal lower bowl
    c5 = c * 0.92
    ci5 = inner_cut(c5, sv, sh)
    mid5 = 438
    s5_x0 = fx0 + 10
    five_poly = wind([
        (fx0, 206),
        (fx0, c5),
        (fx0 + c5, 0),
        (fx1 - c5, 0),
        (fx1, c5),
        (fx1, mid5 - c5 * 0.85),
        (fx1 - c5 * 0.85, mid5),
        (s5_x0 + sv, mid5),
        (s5_x0 + sv, CAP - sh),
        (fx1 - 20, CAP - sh),
        (fx1 - 20, CAP),
        (s5_x0, CAP),
        (s5_x0, mid5 - sh),
        (fx1 - sv - ci5 * 0.82, mid5 - sh),
        (fx1 - sv, mid5 - sh - ci5 * 0.82),
        (fx1 - sv, sh + ci5),
        (fx1 - sv - ci5, sh),
        (fx0 + sv + ci5, sh),
        (fx0 + sv, sh + ci5),
        (fx0 + sv, 206),
    ])
    add("five", [five_poly], FADV)

    # 6: Crisp faceted upper crown sweeping into an octagonal lower chamber
    c6 = c * 0.90
    ci6 = inner_cut(c6, sv, sh)
    b6_top = 418
    six_outer = wind([
        (fx0, b6_top - c6 * 0.5),
        (fx0, CAP - c6),
        (fx0 + c6, CAP),
        (fx1 - c6, CAP),
        (fx1, CAP - c6),
        (fx1, CAP - 190),
        (fx1 - sv, CAP - 190),
        (fx1 - sv, CAP - sh - ci6),
        (fx1 - sv - ci6, CAP - sh),
        (fx0 + sv + ci6, CAP - sh),
        (fx0 + sv, CAP - sh - ci6),
        (fx0 + sv, b6_top),
        (fx1 - c6 * 0.90, b6_top),
        (fx1, b6_top - c6 * 0.90),
        (fx1, c6),
        (fx1 - c6, 0),
        (fx0 + c6, 0),
        (fx0, c6),
    ])
    six_hole = oct_rect(
        fx0 + sv, sh, fx1 - sv, b6_top - sh,
        tl=ci6 * 0.82, tr=ci6 * 0.82, br=ci6, bl=ci6, hole=True,
    )
    add("six", [six_outer, six_hole], FADV)

    # 7: Bold top table + crisp diagonal crystal cleave to baseline
    s7_bot_x = fx0 + 106
    s7_drop = CAP - sh
    s7_dx = fx1 - s7_bot_x
    s7_dy = s7_drop
    s7_hw = sv * 1.02 * math.hypot(s7_dx, s7_dy) / s7_dy
    seven_poly = wind([
        (fx0 + 10, CAP - sh),
        (fx0 + 10, CAP),
        (fx1, CAP),
        (fx1, CAP - sh - 22),
        (s7_bot_x + s7_hw, 0),
        (s7_bot_x, 0),
        (fx1 - s7_hw, CAP - sh),
    ])
    add("seven", [seven_poly], FADV)

    # 8: Twin stacked faceted octagonal chambers pinched cleanly at waist
    c8t = c * 0.84
    c8b = c * 0.94
    ci8t = inner_cut(c8t, sv, sh)
    ci8b = inner_cut(c8b, sv, sh)
    mid8 = 376
    mh8 = sh * 0.92
    m8_0 = mid8 - mh8 * 0.5
    m8_1 = mid8 + mh8 * 0.5
    u8x0, u8x1 = fx0 + 14, fx1 - 14
    pinch = 36 if not sp.is_bold else 30
    eight_outer = wind([
        (fx0, c8b),
        (fx0, m8_0 - pinch * 0.5),
        (fx0 + pinch, mid8),
        (u8x0, m8_1 + pinch * 0.5),
        (u8x0, CAP - c8t),
        (u8x0 + c8t, CAP),
        (u8x1 - c8t, CAP),
        (u8x1, CAP - c8t),
        (u8x1, m8_1 + pinch * 0.5),
        (fx1 - pinch, mid8),
        (fx1, m8_0 - pinch * 0.5),
        (fx1, c8b),
        (fx1 - c8b, 0),
        (fx0 + c8b, 0),
    ])
    eight_top_hole = oct_rect(
        u8x0 + sv, m8_1, u8x1 - sv, CAP - sh,
        tl=ci8t, tr=ci8t, br=ci8t * 0.72, bl=ci8t * 0.72, hole=True,
    )
    eight_bot_hole = oct_rect(
        fx0 + sv, sh, fx1 - sv, m8_0,
        tl=ci8b * 0.72, tr=ci8b * 0.72, br=ci8b, bl=ci8b, hole=True,
    )
    add("eight", [eight_outer, eight_top_hole, eight_bot_hole], FADV)

    # 9: Exact 180-deg crystal twin of 6
    c9 = c * 0.90
    ci9 = inner_cut(c9, sv, sh)
    b9_bot = CAP - 418
    nine_outer = wind([
        (fx1, b9_bot + c9 * 0.5),
        (fx1, c9),
        (fx1 - c9, 0),
        (fx0 + c9, 0),
        (fx0, c9),
        (fx0, 190),
        (fx0 + sv, 190),
        (fx0 + sv, sh + ci9),
        (fx0 + sv + ci9, sh),
        (fx1 - sv - ci9, sh),
        (fx1 - sv, sh + ci9),
        (fx1 - sv, b9_bot),
        (fx0 + c9 * 0.90, b9_bot),
        (fx0, b9_bot + c9 * 0.90),
        (fx0, CAP - c9),
        (fx0 + c9, CAP),
        (fx1 - c9, CAP),
        (fx1, CAP - c9),
    ])
    nine_hole = oct_rect(
        fx0 + sv, b9_bot + sh, fx1 - sv, CAP - sh,
        tl=ci9, tr=ci9, br=ci9 * 0.82, bl=ci9 * 0.82, hole=True,
    )
    add("nine", [nine_outer, nine_hole], FADV)

    # =========================================================================
    # UPPERCASE A-Z
    # =========================================================================
    # A: Crisp faceted crystal A with truncated flat apex table
    aw = W + 44
    ax0, ax1 = sb - 10, sb - 10 + aw
    amid = (ax0 + ax1) * 0.5
    apex_half = sv * 0.62
    a_dx = (amid - apex_half) - ax0
    a_hw = sv * 0.96 * math.hypot(a_dx, CAP) / CAP
    bar_y0, bar_y1 = 186, 186 + sh
    # Inner x at y = bar_y0 and bar_y1
    def lx_at(y: float) -> float:
        return ax0 + a_hw + (y / CAP) * a_dx

    def rx_at(y: float) -> float:
        return ax1 - a_hw - (y / CAP) * a_dx
    # Apex inner triangle top where inner legs meet
    y_meet = CAP * (amid - (ax0 + a_hw)) / a_dx
    y_meet = min(CAP - sh * 1.25, y_meet)
    a_outer = wind([
        (ax0, 0),
        (amid - apex_half, CAP),
        (amid + apex_half, CAP),
        (ax1, 0),
        (ax1 - a_hw, 0),
        (rx_at(bar_y0), bar_y0),
        (lx_at(bar_y0), bar_y0),
        (ax0 + a_hw, 0),
    ])
    a_hole = wind([
        (lx_at(bar_y1), bar_y1),
        (rx_at(bar_y1), bar_y1),
        (amid, y_meet),
    ], hole=True)
    add("A", [a_outer, a_hole], aw + 2 * (sb - 10))

    # B: Sharp architectural spine + twin faceted octagonal bowls
    bw = W - 10
    bx0, bx1 = sb, sb + bw
    ux1 = bx1 - 20
    mb = 372
    mhb = sh * 0.94
    mb0, mb1 = mb - mhb * 0.5, mb + mhb * 0.5
    cbt, cbb = c * 0.84, c * 0.92
    cibt, cibb = inner_cut(cbt, sv, sh), inner_cut(cbb, sv, sh)
    b_outer = wind([
        (bx0, 0),
        (bx0, CAP),
        (ux1 - cbt, CAP),
        (ux1, CAP - cbt),
        (ux1, mb1 + 36),
        (ux1 - 36, mb),
        (bx1, mb0 - 36),
        (bx1, cbb),
        (bx1 - cbb, 0),
    ])
    b_top_h = oct_rect(bx0 + sv, mb1, ux1 - sv, CAP - sh, tr=cibt, br=cibt * 0.65, hole=True)
    b_bot_h = oct_rect(bx0 + sv, sh, bx1 - sv, mb0, tr=cibb * 0.65, br=cibb, hole=True)
    add("B", [b_outer, b_top_h, b_bot_h], bw + 2 * sb)

    # C: Open octagonal crystal bowl
    cw = W - 10
    add("C", [c_bowl(sb, 0, sb + cw, CAP, sv, sh, c, 214, CAP - 214)], cw + 2 * sb)

    # D: Architectural spine + right-faceted crystal bowl
    dw = W + 6
    add("D", oct_ring(sb, 0, sb + dw, CAP, sv, sh, c * 1.12, tl=False, bl=False), dw + 2 * sb)

    # E: Razor orthogonal architectural E
    ew = W - 56
    ex0, ex1 = sb, sb + ew
    emx = ex1 - 34
    my = 368
    my0, my1 = my - sh * 0.5, my + sh * 0.5
    e_poly = wind([
        (ex0, 0), (ex0, CAP), (ex1, CAP), (ex1, CAP - sh),
        (ex0 + sv, CAP - sh), (ex0 + sv, my1), (emx, my1), (emx, my0),
        (ex0 + sv, my0), (ex0 + sv, sh), (ex1, sh), (ex1, 0),
    ])
    add("E", [e_poly], ew + 2 * sb)

    # F: Razor orthogonal architectural F
    fw_c = W - 70
    fx0_c, fx1_c = sb, sb + fw_c
    f_poly = wind([
        (fx0_c, 0), (fx0_c, CAP), (fx1_c, CAP), (fx1_c, CAP - sh),
        (fx0_c + sv, CAP - sh), (fx0_c + sv, my1), (fx1_c - 26, my1), (fx1_c - 26, my0),
        (fx0_c + sv, my0), (fx0_c + sv, 0),
    ])
    add("F", [f_poly], fw_c + 2 * sb)

    # G: SIGNATURE GHNT CHARACTER — Faceted octagonal bowl + razor horizontal mineral tongue
    gw = W + 16
    gx0, gx1 = sb, sb + gw
    g_spur_y = 376
    g_spur_x = gx0 + gw * 0.48
    add("G", [c_bowl(gx0, 0, gx1, CAP, sv, sh, c, 210, CAP - 210, spur_x=g_spur_x, spur_y=g_spur_y)], gw + 2 * sb)

    # H: SIGNATURE GHNT CHARACTER — Crisp architectural pillars & precision crossbar
    hw_c = W + 4
    hx0, hx1 = sb, sb + hw_c
    h_poly = wind([
        (hx0, 0), (hx0, CAP), (hx0 + sv, CAP), (hx0 + sv, my1),
        (hx1 - sv, my1), (hx1 - sv, CAP), (hx1, CAP), (hx1, 0),
        (hx1 - sv, 0), (hx1 - sv, my0), (hx0 + sv, my0), (hx0 + sv, 0),
    ])
    add("H", [h_poly], hw_c + 2 * sb)

    # I: Pure vertical crystal pillar
    add("I", [rect(sb + 14, 0, sb + 14 + sv, CAP)], sv + 2 * (sb + 14))

    # J: Clean pillar turning into a faceted bottom crystal hook
    jw = W - 110
    jx0, jx1 = sb, sb + jw
    cj = c * 0.90
    cij = inner_cut(cj, sv, sh)
    j_poly = wind([
        (jx0, 210),
        (jx0, cj),
        (jx0 + cj, 0),
        (jx1 - cj, 0),
        (jx1, cj),
        (jx1, CAP),
        (jx1 - sv, CAP),
        (jx1 - sv, sh + cij),
        (jx1 - sv - cij, sh),
        (jx0 + sv + cij, sh),
        (jx0 + sv, sh + cij),
        (jx0 + sv, 210),
    ])
    add("J", [j_poly], jw + 2 * sb)

    # K: Architectural spine + cleaved angular crystal diagonals (clean single junction)
    kw = W - 6
    kx0, kx1 = sb, sb + kw
    k_join_y = 336
    k_u_dx = (kx1 - 18) - (kx0 + sv)
    k_u_dy = CAP - k_join_y
    k_u_hw = sv * 0.94 * math.hypot(k_u_dx, k_u_dy) / k_u_dy
    k_l_top_x = kx0 + sv + 96
    k_l_top_y = k_join_y + (96 / k_u_dx) * k_u_dy - 4
    k_l_dx = (kx1 - 8) - k_l_top_x
    k_l_dy = k_l_top_y
    k_l_hw = sv * 0.96 * math.hypot(k_l_dx, k_l_dy) / k_l_dy
    k_poly = wind([
        (kx0, 0), (kx0, CAP), (kx0 + sv, CAP), (kx0 + sv, k_join_y + 72),
        (kx1 - k_u_hw, CAP), (kx1, CAP), (k_l_top_x + k_l_hw * 0.32, k_l_top_y + 18),
        (kx1, 0), (kx1 - k_l_hw, 0), (k_l_top_x - k_l_hw * 0.52, k_l_top_y - 34),
        (kx0 + sv, k_join_y - 46), (kx0 + sv, 0),
    ])
    add("K", [k_poly], kw + 2 * sb)

    # L: Razor orthogonal L
    lw_c = W - 88
    lx0, lx1 = sb, sb + lw_c
    l_poly = wind([
        (lx0, 0), (lx0, CAP), (lx0 + sv, CAP), (lx0 + sv, sh), (lx1, sh), (lx1, 0),
    ])
    add("L", [l_poly], lw_c + 2 * sb)

    # M: Broad precision architectural M with faceted V cleavage center
    mw = W + 116
    mx0, mx1 = sb, sb + mw
    mmid = (mx0 + mx1) * 0.5
    m_v_bot = 176
    m_sv = sv * 0.92
    # Single clean M polygon
    m_dx = mmid - (mx0 + m_sv)
    m_dy = CAP - m_v_bot
    m_hw = sv * 0.86 * math.hypot(m_dx, m_dy) / m_dy
    m_poly = wind([
        (mx0, 0),
        (mx0, CAP),
        (mx0 + m_sv + m_hw * 0.45, CAP),
        (mmid, m_v_bot + 104),
        (mx1 - m_sv - m_hw * 0.45, CAP),
        (mx1, CAP),
        (mx1, 0),
        (mx1 - m_sv, 0),
        (mx1 - m_sv, CAP - 196),
        (mmid + m_hw * 0.36, m_v_bot),
        (mmid - m_hw * 0.36, m_v_bot),
        (mx0 + m_sv, CAP - 196),
        (mx0 + m_sv, 0),
    ])
    add("M", [m_poly], mw + 2 * sb)

    # N: SIGNATURE GHNT CHARACTER — Crisp architectural pillars + razor diagonal cleavage
    nw = W + 10
    nx0, nx1 = sb, sb + nw
    n_sv = sv * 0.95
    n_join = 36 if not sp.is_bold else 44
    n_poly = wind([
        (nx0, 0),
        (nx0, CAP),
        (nx0 + n_sv + n_join, CAP),
        (nx1 - n_sv, 174),
        (nx1 - n_sv, CAP),
        (nx1, CAP),
        (nx1, 0),
        (nx1 - n_sv - n_join, 0),
        (nx0 + n_sv, CAP - 174),
        (nx0 + n_sv, 0),
    ])
    add("N", [n_poly], nw + 2 * sb)

    # O: Pure octagonal gahnite crystal ring
    ow = W + 24
    add("O", oct_ring(sb, 0, sb + ow, CAP, sv, sh, c * 1.06), ow + 2 * sb)

    # P: Architectural spine + faceted octagonal upper chamber
    pw = W - 20
    px0, px1 = sb, sb + pw
    py_mid = 304
    cp = c * 0.90
    cip = inner_cut(cp, sv, sh)
    p_outer = wind([
        (px0, 0), (px0, CAP), (px1 - cp, CAP), (px1, CAP - cp),
        (px1, py_mid + cp), (px1 - cp, py_mid), (px0 + sv, py_mid), (px0 + sv, 0),
    ])
    p_hole = oct_rect(px0 + sv, py_mid + sh, px1 - sv, CAP - sh, tr=cip, br=cip, hole=True)
    add("P", [p_outer, p_hole], pw + 2 * sb)

    # Q: Octagonal crystal O + razor cleaved tail facet
    qw = ow
    q_tail = diag_perp(sb + qw * 0.56, 176, sb + qw + 18, -56, sv * 0.88)
    add("Q", [*oct_ring(sb, 0, sb + qw, CAP, sv, sh, c * 1.06), q_tail], qw + 2 * sb)

    # R: Faceted P + cleaved crystalline diagonal leg
    rw = W - 4
    rx0, rx1 = sb, sb + rw
    ry_mid = 312
    cr = c * 0.88
    cir = inner_cut(cr, sv, sh)
    r_leg_top = rx0 + rw * 0.56
    r_leg_dx = (rx1 - 24) - r_leg_top
    r_leg_hw = sv * 0.96 * math.hypot(r_leg_dx, ry_mid) / ry_mid
    r_outer = wind([
        (rx0, 0), (rx0, CAP), (rx1 - 12 - cr, CAP), (rx1 - 12, CAP - cr),
        (rx1 - 12, ry_mid + cr), (rx1 - 12 - cr, ry_mid),
        (r_leg_top + r_leg_hw * 0.45, ry_mid),
        (rx1, 0), (rx1 - r_leg_hw, 0),
        (r_leg_top - r_leg_hw * 0.55, ry_mid),
        (rx0 + sv, ry_mid), (rx0 + sv, 0),
    ])
    r_hole = oct_rect(rx0 + sv, ry_mid + sh, rx1 - 12 - sv, CAP - sh, tr=cir, br=cir, hole=True)
    add("R", [r_outer, r_hole], rw + 2 * sb)

    # S: Continuous faceted crystal S
    sw_c = W - 16
    add("S", [s_glyph(sb, 0, sb + sw_c, CAP, sv, sh, c)], sw_c + 2 * sb)

    # T: SIGNATURE GHNT CHARACTER — Bold flat table + crisp central crystal pillar
    tw = W - 20
    tx0, tx1 = sb - 6, sb - 6 + tw
    tmid = (tx0 + tx1) * 0.5
    t_poly = wind([
        (tx0, CAP - sh), (tx0, CAP), (tx1, CAP), (tx1, CAP - sh),
        (tmid + sv * 0.5, CAP - sh), (tmid + sv * 0.5, 0),
        (tmid - sv * 0.5, 0), (tmid - sv * 0.5, CAP - sh),
    ])
    add("T", [t_poly], tw + 2 * (sb - 6))

    # U: Crisp pillars descending into faceted octagonal base
    uw = W + 4
    ux0_c, ux1_c = sb, sb + uw
    cu = c * 1.02
    ciu = inner_cut(cu, sv, sh)
    u_poly = wind([
        (ux0_c, CAP), (ux0_c + sv, CAP), (ux0_c + sv, sh + ciu),
        (ux0_c + sv + ciu, sh), (ux1_c - sv - ciu, sh), (ux1_c - sv, sh + ciu),
        (ux1_c - sv, CAP), (ux1_c, CAP), (ux1_c, cu),
        (ux1_c - cu, 0), (ux0_c + cu, 0), (ux0_c, cu),
    ])
    add("U", [u_poly], uw + 2 * sb)

    # V: Inverted crystal prism A
    vw = W + 24
    vx0, vx1 = sb - 10, sb - 10 + vw
    vmid = (vx0 + vx1) * 0.5
    v_dx = (vmid - apex_half) - vx0
    v_hw = sv * 0.96 * math.hypot(v_dx, CAP) / CAP
    v_inner_y = CAP * (1.0 - (vmid - (vx0 + v_hw)) / v_dx)
    v_inner_y = max(sh * 1.4, v_inner_y)
    v_poly = wind([
        (vx0, CAP), (vx0 + v_hw, CAP), (vmid, v_inner_y),
        (vx1 - v_hw, CAP), (vx1, CAP),
        (vmid + apex_half, 0), (vmid - apex_half, 0),
    ])
    add("V", [v_poly], vw + 2 * (sb - 10))

    # W: Double crystal prism
    ww = W + 190
    wx0, wx1 = sb - 10, sb - 10 + ww
    wmid = (wx0 + wx1) * 0.5
    w_q1 = wx0 + ww * 0.26
    w_q3 = wx1 - ww * 0.26
    w_hw = sv * 0.90
    w_poly = wind([
        (wx0, CAP), (wx0 + w_hw, CAP), (w_q1, 166),
        (wmid - w_hw * 0.45, CAP - 120), (wmid + w_hw * 0.45, CAP - 120),
        (w_q3, 166), (wx1 - w_hw, CAP), (wx1, CAP),
        (w_q3 + w_hw * 0.45, 0), (w_q3 - w_hw * 0.45, 0),
        (wmid, CAP - 252),
        (w_q1 + w_hw * 0.45, 0), (w_q1 - w_hw * 0.45, 0),
    ])
    add("W", [w_poly], ww + 2 * (sb - 10))

    # X: Crossed crystal cleavage planes
    xw = W + 8
    xx0, xx1 = sb - 6, sb - 6 + xw
    x_w = sv * 0.94
    x_hw = x_w * math.hypot(xw - x_w, CAP) / CAP
    add("X", [
        diag_hcap(xx0 + x_hw * 0.5, 0, xx1 - x_hw * 0.5, CAP, x_w),
        diag_hcap(xx0 + x_hw * 0.5, CAP, xx1 - x_hw * 0.5, 0, x_w),
    ], xw + 2 * (sb - 6))

    # Y: Faceted V fork into crystal pillar
    yw = W + 4
    yx0, yx1 = sb - 6, sb - 6 + yw
    ymid = (yx0 + yx1) * 0.5
    y_fork = 324
    y_hw = sv * 0.95 * math.hypot(ymid - yx0, CAP - y_fork) / (CAP - y_fork)
    y_poly = wind([
        (yx0, CAP), (yx0 + y_hw, CAP), (ymid, y_fork + 96),
        (yx1 - y_hw, CAP), (yx1, CAP),
        (ymid + sv * 0.5, y_fork - 14), (ymid + sv * 0.5, 0),
        (ymid - sv * 0.5, 0), (ymid - sv * 0.5, y_fork - 14),
    ])
    add("Y", [y_poly], yw + 2 * (sb - 6))

    # Z: Flat tables + razor crystal cleavage diagonal
    zw = W - 26
    zx0, zx1 = sb, sb + zw
    z_dx = zw - 40
    z_dy = CAP - 2 * sh
    z_hw = sv * 0.95 * math.hypot(z_dx, z_dy) / z_dy
    z_poly = wind([
        (zx0, CAP - sh), (zx0, CAP), (zx1, CAP), (zx1, CAP - sh - 22),
        (zx0 + z_hw, sh), (zx1, sh), (zx1, 0), (zx0, 0),
        (zx0, sh + 22), (zx1 - z_hw, CAP - sh),
    ])
    add("Z", [z_poly], zw + 2 * sb)

    # =========================================================================
    # LOWERCASE a-z (crisp architectural x-height = 524, octagonal crystal bowls)
    # =========================================================================
    lsb = sb - 6
    cxi = inner_cut(cx, lsv, lsh)

    # a: Modern faceted single-story/two-story geometric crystal 'a'
    # Two-story geometric crystal 'a' gives superior legibility in UI labels & stats!
    aw_l = LW - 8
    ax0_l, ax1_l = lsb, lsb + aw_l
    a_mid_y = 296
    ca_b = cx * 0.78
    cia_b = inner_cut(ca_b, lsv, lsh)
    a_l_outer = wind([
        (ax0_l + 18, XH - 134),
        (ax0_l + 18, XH - cx * 0.85),
        (ax0_l + 18 + cx * 0.85, XH),
        (ax1_l - cx * 0.90, XH),
        (ax1_l, XH - cx * 0.90),
        (ax1_l, 0),
        (ax1_l - lsv, 0),
        (ax1_l - lsv, 32),
        (ax1_l - lsv - 32, 0),
        (ax0_l + ca_b, 0),
        (ax0_l, ca_b),
        (ax0_l, a_mid_y - ca_b),
        (ax0_l + ca_b, a_mid_y),
        (ax1_l - lsv, a_mid_y),
        (ax1_l - lsv, XH - lsh - cxi * 0.82),
        (ax1_l - lsv - cxi * 0.82, XH - lsh),
        (ax0_l + 18 + lsv + cxi * 0.75, XH - lsh),
        (ax0_l + 18 + lsv, XH - lsh - cxi * 0.75),
        (ax0_l + 18 + lsv, XH - 134),
    ])
    a_l_hole = oct_rect(
        ax0_l + lsv, lsh, ax1_l - lsv, a_mid_y - lsh,
        tl=cia_b, tr=0, br=cia_b * 0.5, bl=cia_b, hole=True,
    )
    add("a", [a_l_outer, a_l_hole], aw_l + 2 * lsb)

    # b: Tall stem + octagonal bowl
    bw_l = LW
    bx0_l, bx1_l = lsb, lsb + bw_l
    b_l_outer = wind([
        (bx0_l, 0), (bx0_l, CAP), (bx0_l + lsv, CAP), (bx0_l + lsv, XH - 28),
        (bx0_l + lsv + 28, XH), (bx1_l - cx, XH), (bx1_l, XH - cx),
        (bx1_l, cx), (bx1_l - cx, 0),
    ])
    b_l_hole = oct_rect(bx0_l + lsv, lsh, bx1_l - lsv, XH - lsh, tr=cxi, br=cxi, tl=cxi * 0.45, bl=cxi * 0.45, hole=True)
    add("b", [b_l_outer, b_l_hole], bw_l + 2 * lsb)

    # c: Open octagonal bowl at x-height
    cw_l = LW - 26
    add("c", [c_bowl(lsb, 0, lsb + cw_l, XH, lsv, lsh, cx, 162, XH - 162)], cw_l + 2 * lsb)

    # d: Mirror of b
    dw_l = LW
    dx0_l, dx1_l = lsb, lsb + dw_l
    d_l_outer = wind([
        (dx1_l, 0), (dx1_l, CAP), (dx1_l - lsv, CAP), (dx1_l - lsv, XH - 28),
        (dx1_l - lsv - 28, XH), (dx0_l + cx, XH), (dx0_l, XH - cx),
        (dx0_l, cx), (dx0_l + cx, 0),
    ])
    d_l_hole = oct_rect(dx0_l + lsv, lsh, dx1_l - lsv, XH - lsh, tl=cxi, bl=cxi, tr=cxi * 0.45, br=cxi * 0.45, hole=True)
    add("d", [d_l_outer, d_l_hole], dw_l + 2 * lsb)

    # e: Faceted octagonal e with crisp horizontal crossbar
    ew_l = LW - 6
    ex0_l, ex1_l = lsb, lsb + ew_l
    e_bar_y0 = 236
    e_bar_y1 = e_bar_y0 + lsh * 0.94
    e_l_outer = wind([
        (ex1_l, 152), (ex1_l, cx), (ex1_l - cx, 0),
        (ex0_l + cx, 0), (ex0_l, cx), (ex0_l, XH - cx),
        (ex0_l + cx, XH), (ex1_l - cx, XH), (ex1_l, XH - cx),
        (ex1_l, e_bar_y0),
        (ex0_l + lsv, e_bar_y0),
        (ex0_l + lsv, lsh + cxi),
        (ex0_l + lsv + cxi, lsh),
        (ex1_l - lsv - cxi, lsh),
        (ex1_l - lsv, lsh + cxi),
        (ex1_l - lsv, 152),
    ])
    e_l_hole = oct_rect(ex0_l + lsv, e_bar_y1, ex1_l - lsv, XH - lsh, tl=cxi, tr=cxi, hole=True)
    add("e", [e_l_outer, e_l_hole], ew_l + 2 * lsb)

    # f: Crisp crystal hook + crossbar
    fw_l = 290 if not sp.is_bold else 314
    fx0_l, fx1_l = lsb - 8, lsb - 8 + fw_l
    f_sx = fx0_l + 68
    cf = cx * 0.72
    cif = inner_cut(cf, lsv, lsh)
    f_l_poly = wind([
        (f_sx, 0), (f_sx, XH - lsh), (fx0_l, XH - lsh), (fx0_l, XH), (f_sx, XH),
        (f_sx, CAP - cf), (f_sx + cf, CAP), (fx1_l, CAP), (fx1_l, CAP - lsh),
        (f_sx + lsv + cif, CAP - lsh), (f_sx + lsv, CAP - lsh - cif),
        (f_sx + lsv, XH), (fx1_l - 12, XH), (fx1_l - 12, XH - lsh),
        (f_sx + lsv, XH - lsh), (f_sx + lsv, 0),
    ])
    add("f", [f_l_poly], fw_l + 2 * (lsb - 8))

    # g: Single-story octagonal bowl + faceted descender hook (flush right stem)
    gw_l = LW
    gx0_l, gx1_l = lsb, lsb + gw_l
    g_l_outer = wind([
        (gx0_l + 18, DESCENDER + 148),
        (gx0_l + 18, DESCENDER + cx * 0.85),
        (gx0_l + 18 + cx * 0.85, DESCENDER),
        (gx1_l - cx, DESCENDER),
        (gx1_l, DESCENDER + cx),
        (gx1_l, XH),
        (gx0_l + cx, XH),
        (gx0_l, XH - cx),
        (gx0_l, cx),
        (gx0_l + cx, 0),
        (gx1_l - lsv - 24, 0),
        (gx1_l - lsv, 24),
        (gx1_l - lsv, DESCENDER + lsh + cxi),
        (gx1_l - lsv - cxi, DESCENDER + lsh),
        (gx0_l + 18 + lsv + cxi * 0.82, DESCENDER + lsh),
        (gx0_l + 18 + lsv, DESCENDER + lsh + cxi * 0.82),
        (gx0_l + 18 + lsv, DESCENDER + 148),
    ])
    g_l_hole = oct_rect(gx0_l + lsv, lsh, gx1_l - lsv, XH - lsh, tl=cxi, bl=cxi, tr=0, br=cxi * 0.45, hole=True)
    add("g", [g_l_outer, g_l_hole], gw_l + 2 * lsb)

    # h: Tall pillar + faceted shoulder arch
    hw_l = LW - 8
    hx0_l, hx1_l = lsb, lsb + hw_l
    h_l_poly = wind([
        (hx0_l, 0), (hx0_l, CAP), (hx0_l + lsv, CAP), (hx0_l + lsv, XH - 36),
        (hx0_l + lsv + 36, XH), (hx1_l - cx, XH), (hx1_l, XH - cx), (hx1_l, 0),
        (hx1_l - lsv, 0), (hx1_l - lsv, XH - lsh - cxi),
        (hx1_l - lsv - cxi, XH - lsh), (hx0_l + lsv + cxi * 0.65, XH - lsh),
        (hx0_l + lsv, XH - lsh - cxi * 0.65), (hx0_l + lsv, 0),
    ])
    add("h", [h_l_poly], hw_l + 2 * lsb)

    # i: Pillar + crisp square crystal dot
    isb = lsb + 12
    dot_s = round(lsv * 1.06)
    dot_x0 = isb - (dot_s - lsv) * 0.5
    add("i", [
        rect(isb, 0, isb + lsv, XH),
        rect(dot_x0, CAP - dot_s + 6, dot_x0 + dot_s, CAP + 6),
    ], lsv + 2 * isb)

    # j: Descender crystal hook + square dot
    jw_l = 228 if not sp.is_bold else 254
    jx0_l, jx1_l = lsb - 12, lsb - 12 + jw_l
    cj_l = cx * 0.72
    cij_l = inner_cut(cj_l, lsv, lsh)
    j_l_poly = wind([
        (jx0_l, DESCENDER), (jx0_l, DESCENDER + lsh),
        (jx1_l - lsv - cij_l, DESCENDER + lsh), (jx1_l - lsv, DESCENDER + lsh + cij_l),
        (jx1_l - lsv, XH), (jx1_l, XH), (jx1_l, DESCENDER + cj_l), (jx1_l - cj_l, DESCENDER),
    ])
    jdot_x0 = jx1_l - lsv - (dot_s - lsv) * 0.5
    add("j", [j_l_poly, rect(jdot_x0, CAP - dot_s + 6, jdot_x0 + dot_s, CAP + 6)], jw_l + 2 * (lsb - 12))

    # k: Tall pillar + cleaved crystal arm/leg (single clean polygon)
    kw_l = LW - 24
    kx0_l, kx1_l = lsb, lsb + kw_l
    kl_jy = 240
    kl_u_dx = (kx1_l - 12) - (kx0_l + lsv)
    kl_u_dy = XH - kl_jy
    kl_u_hw = lsv * 0.92 * math.hypot(kl_u_dx, kl_u_dy) / kl_u_dy
    kl_lx = kx0_l + lsv + 76
    kl_ly = kl_jy + (76 / kl_u_dx) * kl_u_dy - 4
    kl_l_dx = (kx1_l - 4) - kl_lx
    kl_l_hw = lsv * 0.94 * math.hypot(kl_l_dx, kl_ly) / kl_ly
    kl_poly = wind([
        (kx0_l, 0), (kx0_l, CAP), (kx0_l + lsv, CAP), (kx0_l + lsv, kl_jy + 56),
        (kx1_l - kl_u_hw, XH), (kx1_l, XH), (kl_lx + kl_l_hw * 0.30, kl_ly + 14),
        (kx1_l, 0), (kx1_l - kl_l_hw, 0), (kl_lx - kl_l_hw * 0.50, kl_ly - 28),
        (kx0_l + lsv, kl_jy - 38), (kx0_l + lsv, 0),
    ])
    add("k", [kl_poly], kw_l + 2 * lsb)

    # l: Pure tall pillar
    add("l", [rect(isb, 0, isb + lsv, CAP)], lsv + 2 * isb)

    # m: Double faceted shoulder arch (crisp balanced rhythm)
    mw_l = LW + 228
    mx0_l, mx1_l = lsb, lsb + mw_l
    m_mid = (mx0_l + mx1_l) * 0.5
    m_sv = round(lsv * 0.94)
    cm = cx * 0.78
    cim = inner_cut(cm, m_sv, lsh)
    m_l_poly = wind([
        (mx0_l, 0), (mx0_l, XH), (mx0_l + m_sv, XH), (mx0_l + m_sv, XH - 22),
        (mx0_l + m_sv + 22, XH), (m_mid - cm * 0.32, XH), (m_mid, XH - cm * 0.32),
        (m_mid + cm * 0.32, XH), (mx1_l - cm, XH), (mx1_l, XH - cm), (mx1_l, 0),
        (mx1_l - m_sv, 0), (mx1_l - m_sv, XH - lsh - cim),
        (mx1_l - m_sv - cim, XH - lsh), (m_mid + m_sv * 0.5 + cim * 0.42, XH - lsh),
        (m_mid + m_sv * 0.5, XH - lsh - cim * 0.42), (m_mid + m_sv * 0.5, 0),
        (m_mid - m_sv * 0.5, 0), (m_mid - m_sv * 0.5, XH - lsh - cim * 0.42),
        (m_mid - m_sv * 0.5 - cim * 0.42, XH - lsh), (mx0_l + m_sv + cim * 0.45, XH - lsh),
        (mx0_l + m_sv, XH - lsh - cim * 0.45), (mx0_l + m_sv, 0),
    ])
    add("m", [m_l_poly], mw_l + 2 * lsb)

    # n: Single faceted shoulder arch
    nw_l = LW - 8
    nx0_l, nx1_l = lsb, lsb + nw_l
    n_l_poly = wind([
        (nx0_l, 0), (nx0_l, XH), (nx0_l + lsv, XH), (nx0_l + lsv, XH - 36),
        (nx0_l + lsv + 36, XH), (nx1_l - cx, XH), (nx1_l, XH - cx), (nx1_l, 0),
        (nx1_l - lsv, 0), (nx1_l - lsv, XH - lsh - cxi),
        (nx1_l - lsv - cxi, XH - lsh), (nx0_l + lsv + cxi * 0.65, XH - lsh),
        (nx0_l + lsv, XH - lsh - cxi * 0.65), (nx0_l + lsv, 0),
    ])
    add("n", [n_l_poly], nw_l + 2 * lsb)

    # o: Pure octagonal crystal ring at x-height
    ow_l = LW + 4
    add("o", oct_ring(lsb, 0, lsb + ow_l, XH, lsv, lsh, cx), ow_l + 2 * lsb)

    # p: Descender pillar + faceted octagonal bowl
    pw_l = LW
    px0_l, px1_l = lsb, lsb + pw_l
    p_l_outer = wind([
        (px0_l, DESCENDER), (px0_l, XH), (px0_l + lsv, XH), (px0_l + lsv, XH - 28),
        (px0_l + lsv + 28, XH), (px1_l - cx, XH), (px1_l, XH - cx),
        (px1_l, cx), (px1_l - cx, 0), (px0_l + lsv + 28, 0),
        (px0_l + lsv, 28), (px0_l + lsv, DESCENDER),
    ])
    p_l_hole = oct_rect(px0_l + lsv, lsh, px1_l - lsv, XH - lsh, tr=cxi, br=cxi, tl=cxi * 0.45, bl=cxi * 0.45, hole=True)
    add("p", [p_l_outer, p_l_hole], pw_l + 2 * lsb)

    # q: Mirror of p
    qw_l = LW
    qx0_l, qx1_l = lsb, lsb + qw_l
    q_l_outer = wind([
        (qx1_l, DESCENDER), (qx1_l, XH), (qx1_l - lsv, XH), (qx1_l - lsv, XH - 28),
        (qx1_l - lsv - 28, XH), (qx0_l + cx, XH), (qx0_l, XH - cx),
        (qx0_l, cx), (qx0_l + cx, 0), (qx1_l - lsv - 28, 0),
        (qx1_l - lsv, 28), (qx1_l - lsv, DESCENDER),
    ])
    q_l_hole = oct_rect(qx0_l + lsv, lsh, qx1_l - lsv, XH - lsh, tl=cxi, bl=cxi, tr=cxi * 0.45, br=cxi * 0.45, hole=True)
    add("q", [q_l_outer, q_l_hole], qw_l + 2 * lsb)

    # r: Pillar + crisp faceted crystal flag
    rw_l = 296 if not sp.is_bold else 322
    rx0_l, rx1_l = lsb, lsb + rw_l
    cr_l = cx * 0.72
    cir_l = inner_cut(cr_l, lsv, lsh)
    r_l_poly = wind([
        (rx0_l, 0), (rx0_l, XH), (rx0_l + lsv, XH), (rx0_l + lsv, XH - 36),
        (rx0_l + lsv + 36, XH), (rx1_l, XH), (rx1_l, XH - lsh),
        (rx0_l + lsv + cir_l, XH - lsh), (rx0_l + lsv, XH - lsh - cir_l),
        (rx0_l + lsv, 0),
    ])
    add("r", [r_l_poly], rw_l + 2 * lsb)

    # s: Continuous faceted crystal s
    sw_l = LW - 32
    add("s", [s_glyph(lsb, 0, lsb + sw_l, XH, lsv, lsh, cx * 0.90)], sw_l + 2 * lsb)

    # t: Pillar + crossbar + faceted crystal foot
    tw_l = 304 if not sp.is_bold else 328
    tx0_l, tx1_l = lsb - 8, lsb - 8 + tw_l
    t_sx = tx0_l + 68
    ct_l = cx * 0.72
    cit_l = inner_cut(ct_l, lsv, lsh)
    t_l_poly = wind([
        (t_sx, ct_l), (t_sx, XH - lsh), (tx0_l, XH - lsh), (tx0_l, XH),
        (t_sx, XH), (t_sx, CAP - 60), (t_sx + lsv, CAP - 60), (t_sx + lsv, XH),
        (tx1_l - 8, XH), (tx1_l - 8, XH - lsh), (t_sx + lsv, XH - lsh),
        (t_sx + lsv, lsh + cit_l), (t_sx + lsv + cit_l, lsh),
        (tx1_l, lsh), (tx1_l, 0), (t_sx + ct_l, 0),
    ])
    add("t", [t_l_poly], tw_l + 2 * (lsb - 8))

    # u: Faceted base bowl + right pillar
    uw_l = LW - 8
    ux0_l, ux1_l = lsb, lsb + uw_l
    u_l_poly = wind([
        (ux0_l, XH), (ux0_l + lsv, XH), (ux0_l + lsv, lsh + cxi),
        (ux0_l + lsv + cxi, lsh), (ux1_l - lsv - cxi * 0.65, lsh),
        (ux1_l - lsv, lsh + cxi * 0.65), (ux1_l - lsv, XH), (ux1_l, XH),
        (ux1_l, 0), (ux1_l - lsv, 0), (ux1_l - lsv, 36),
        (ux1_l - lsv - 36, 0), (ux0_l + cx, 0), (ux0_l, cx),
    ])
    add("u", [u_l_poly], uw_l + 2 * lsb)

    # v: Faceted prism v
    vw_l = LW - 8
    vx0_l, vx1_l = lsb - 8, lsb - 8 + vw_l
    vmid_l = (vx0_l + vx1_l) * 0.5
    v_ah = lsv * 0.56
    v_ldx = (vmid_l - v_ah) - vx0_l
    v_lhw = lsv * 0.94 * math.hypot(v_ldx, XH) / XH
    v_lin = max(lsh * 1.25, XH * (1.0 - (vmid_l - (vx0_l + v_lhw)) / v_ldx))
    v_l_poly = wind([
        (vx0_l, XH), (vx0_l + v_lhw, XH), (vmid_l, v_lin),
        (vx1_l - v_lhw, XH), (vx1_l, XH),
        (vmid_l + v_ah, 0), (vmid_l - v_ah, 0),
    ])
    add("v", [v_l_poly], vw_l + 2 * (lsb - 8))

    # w: Double prism w
    ww_l = LW + 220
    wx0_l, wx1_l = lsb - 8, lsb - 8 + ww_l
    wmid_l = (wx0_l + wx1_l) * 0.5
    wq1 = wx0_l + ww_l * 0.26
    wq3 = wx1_l - ww_l * 0.26
    wlhw = lsv * 0.90
    w_l_poly = wind([
        (wx0_l, XH), (wx0_l + wlhw, XH), (wq1, 128),
        (wmid_l - wlhw * 0.44, XH - 76), (wmid_l + wlhw * 0.44, XH - 76),
        (wq3, 128), (wx1_l - wlhw, XH), (wx1_l, XH),
        (wq3 + wlhw * 0.44, 0), (wq3 - wlhw * 0.44, 0),
        (wmid_l, XH - 190),
        (wq1 + wlhw * 0.44, 0), (wq1 - wlhw * 0.44, 0),
    ])
    add("w", [w_l_poly], ww_l + 2 * (lsb - 8))

    # x: Crossed crystal diagonals at x-height
    xw_l = LW - 16
    xx0_l, xx1_l = lsb - 6, lsb - 6 + xw_l
    xlw = lsv * 0.92
    xlhw = xlw * math.hypot(xw_l - xlw, XH) / XH
    add("x", [
        diag_hcap(xx0_l + xlhw * 0.5, 0, xx1_l - xlhw * 0.5, XH, xlw),
        diag_hcap(xx0_l + xlhw * 0.5, XH, xx1_l - xlhw * 0.5, 0, xlw),
    ], xw_l + 2 * (lsb - 6))

    # y: Crisp angled descender y (clean single polygon)
    yw_l = LW - 8
    yx0_l, yx1_l = lsb - 8, lsb - 8 + yw_l
    ymid_l = (yx0_l + yx1_l) * 0.5
    y_bot_x = yx0_l + 46
    y_r_dx = (yx1_l - 48) - y_bot_x
    y_r_dy = XH - DESCENDER
    y_r_hw = lsv * 0.92 * math.hypot(y_r_dx, y_r_dy) / y_r_dy
    y_l_dx = ymid_l - (yx0_l + 42)
    y_l_hw = lsv * 0.92 * math.hypot(y_l_dx, XH) / XH
    # Right diagonal left-edge x at y=0 and y=132
    def rx_at_y(y: float) -> float:
        return y_bot_x + ((y - DESCENDER) / y_r_dy) * y_r_dx
    y_l_poly = wind([
        (yx0_l, XH), (yx0_l + y_l_hw, XH),
        (rx_at_y(136), 136),
        (yx1_l - y_r_hw, XH), (yx1_l, XH),
        (y_bot_x + y_r_hw, DESCENDER), (y_bot_x, DESCENDER),
        (rx_at_y(0) - 22, 0),
    ])
    add("y", [y_l_poly], yw_l + 2 * (lsb - 8))

    # z: Crisp faceted z
    zw_l = LW - 46
    zx0_l, zx1_l = lsb, lsb + zw_l
    z_lhw = lsv * 0.94 * math.hypot(zw_l - 30, XH - 2 * lsh) / (XH - 2 * lsh)
    z_l_poly = wind([
        (zx0_l, XH - lsh), (zx0_l, XH), (zx1_l, XH), (zx1_l, XH - lsh - 16),
        (zx0_l + z_lhw, lsh), (zx1_l, lsh), (zx1_l, 0), (zx0_l, 0),
        (zx0_l, lsh + 16), (zx1_l - z_lhw, XH - lsh),
    ])
    add("z", [z_l_poly], zw_l + 2 * lsb)

    # =========================================================================
    # PUNCTUATION, MATH, CURRENCY, TELEMETRY SYMBOLS
    # =========================================================================
    pdot = round(sv * 1.12)
    psb = 58
    add("period", [rect(psb, 0, psb + pdot, pdot)], pdot + 2 * psb)
    add("comma", [wind([
        (psb, 0), (psb, pdot), (psb + pdot, pdot), (psb + pdot, 0),
        (psb + pdot * 0.35, -138), (psb - 18, -138), (psb + pdot * 0.38, 0),
    ])], pdot + 2 * psb)
    add("colon", [
        rect(psb, 0, psb + pdot, pdot),
        rect(psb, XH - pdot, psb + pdot, XH),
    ], pdot + 2 * psb)
    add("semicolon", [
        rect(psb, XH - pdot, psb + pdot, XH),
        wind([
            (psb, 0), (psb, pdot), (psb + pdot, pdot), (psb + pdot, 0),
            (psb + pdot * 0.35, -138), (psb - 18, -138), (psb + pdot * 0.38, 0),
        ]),
    ], pdot + 2 * psb)
    add("periodcentered", [rect(psb + 20, 360 - pdot * 0.5, psb + 20 + pdot, 360 + pdot * 0.5)], pdot + 2 * (psb + 20))
    add("bullet", [oct_rect(psb + 20, 360 - 96, psb + 20 + 192, 360 + 96, tl=52, tr=52, br=52, bl=52)], 192 + 2 * (psb + 20))
    add("ellipsis", [
        rect(psb, 0, psb + pdot, pdot),
        rect(psb + pdot + 72, 0, psb + 2 * pdot + 72, pdot),
        rect(psb + 2 * pdot + 144, 0, psb + 3 * pdot + 144, pdot),
    ], 3 * pdot + 144 + 2 * psb)

    add("exclam", [
        rect(psb + 10, 0, psb + 10 + pdot, pdot),
        rect(psb + 10 + (pdot - sv) * 0.5, pdot + 82, psb + 10 + (pdot + sv) * 0.5, CAP),
    ], pdot + 2 * (psb + 10))

    # question
    qmw = LW - 10
    qmx0, qmx1 = sb, sb + qmw
    q_cx = (qmx0 + qmx1) * 0.5
    cq = c * 0.85
    ciq = inner_cut(cq, sv, sh)
    q_hook = wind([
        (qmx0, CAP - 200), (qmx0, CAP - cq), (qmx0 + cq, CAP),
        (qmx1 - cq, CAP), (qmx1, CAP - cq), (qmx1, 380),
        (q_cx + sv * 0.5, 290), (q_cx + sv * 0.5, 200),
        (q_cx - sv * 0.5, 200), (q_cx - sv * 0.5, 326),
        (qmx1 - sv, 412), (qmx1 - sv, CAP - sh - ciq),
        (qmx1 - sv - ciq, CAP - sh), (qmx0 + sv + ciq, CAP - sh),
        (qmx0 + sv, CAP - sh - ciq), (qmx0 + sv, CAP - 200),
    ])
    add("question", [q_hook, rect(q_cx - pdot * 0.5, 0, q_cx + pdot * 0.5, pdot)], qmw + 2 * sb)

    # Hyphen, en-dash, em-dash, underscore
    add("hyphen", [rect(sb, 320, sb + 260, 320 + sh)], 260 + 2 * sb)
    add("endash", [rect(sb, 320, sb + 400, 320 + sh)], 400 + 2 * sb)
    add("emdash", [rect(sb, 320, sb + 640, 320 + sh)], 640 + 2 * sb)
    add("underscore", [rect(24, -120, 480, -120 + sh * 0.88)], 504)

    # Slashes & pipe
    add("slash", [diag_hcap(sb + 44, -60, sb + 310, CAP + 20, sv * 0.82)], 354 + 2 * sb)
    add("backslash", [diag_hcap(sb + 44, CAP + 20, sb + 310, -60, sv * 0.82)], 354 + 2 * sb)
    add("bar", [rect(sb + 30, -120, sb + 30 + sv * 0.78, CAP + 80)], round(sv * 0.78) + 2 * (sb + 30))

    # Parentheses, brackets, braces (crystal chamfered!)
    pbw = 196
    px_0 = sb + 10
    add("parenleft", [wind([
        (px_0 + pbw, CAP + 30), (px_0 + pbw, CAP - sh * 0.9 + 30),
        (px_0 + sv * 0.86, CAP - 120), (px_0 + sv * 0.86, 40),
        (px_0 + pbw, -110 + sh * 0.9), (px_0 + pbw, -110),
        (px_0 + pbw - 58, -110), (px_0, 14), (px_0, CAP - 94), (px_0 + pbw - 58, CAP + 30),
    ])], pbw + 2 * sb)
    add("parenright", [wind([
        (px_0, CAP + 30), (px_0 + 58, CAP + 30), (px_0 + pbw, CAP - 94),
        (px_0 + pbw, 14), (px_0 + 58, -110), (px_0, -110),
        (px_0, -110 + sh * 0.9), (px_0 + pbw - sv * 0.86, 40),
        (px_0 + pbw - sv * 0.86, CAP - 120), (px_0, CAP - sh * 0.9 + 30),
    ])], pbw + 2 * sb)

    add("bracketleft", [wind([
        (px_0, -110), (px_0, CAP + 30), (px_0 + pbw, CAP + 30), (px_0 + pbw, CAP + 30 - sh * 0.9),
        (px_0 + sv * 0.85, CAP + 30 - sh * 0.9), (px_0 + sv * 0.85, -110 + sh * 0.9),
        (px_0 + pbw, -110 + sh * 0.9), (px_0 + pbw, -110),
    ])], pbw + 2 * sb)
    add("bracketright", [wind([
        (px_0, -110), (px_0, -110 + sh * 0.9), (px_0 + pbw - sv * 0.85, -110 + sh * 0.9),
        (px_0 + pbw - sv * 0.85, CAP + 30 - sh * 0.9), (px_0, CAP + 30 - sh * 0.9),
        (px_0, CAP + 30), (px_0 + pbw, CAP + 30), (px_0 + pbw, -110),
    ])], pbw + 2 * sb)

    # Braces
    brw = 240
    bx_0 = sb + 10
    bmid = (CAP - 80) * 0.5
    add("braceleft", [wind([
        (bx_0 + brw, CAP + 30), (bx_0 + brw, CAP + 30 - sh * 0.85),
        (bx_0 + 132, CAP + 30 - sh * 0.85), (bx_0 + 132, bmid + 54),
        (bx_0 + 68, bmid), (bx_0 + 132, bmid - 54),
        (bx_0 + 132, -110 + sh * 0.85), (bx_0 + brw, -110 + sh * 0.85),
        (bx_0 + brw, -110), (bx_0 + 112, -110), (bx_0 + 62, -60),
        (bx_0 + 62, bmid - 32), (bx_0, bmid), (bx_0 + 62, bmid + 32),
        (bx_0 + 62, CAP - 20), (bx_0 + 112, CAP + 30),
    ])], brw + 2 * sb)
    add("braceright", [wind([
        (bx_0, CAP + 30), (bx_0 + brw - 112, CAP + 30), (bx_0 + brw - 62, CAP - 20),
        (bx_0 + brw - 62, bmid + 32), (bx_0 + brw, bmid), (bx_0 + brw - 62, bmid - 32),
        (bx_0 + brw - 62, -60), (bx_0 + brw - 112, -110), (bx_0, -110),
        (bx_0, -110 + sh * 0.85), (bx_0 + brw - 132, -110 + sh * 0.85),
        (bx_0 + brw - 132, bmid - 54), (bx_0 + brw - 68, bmid),
        (bx_0 + brw - 132, bmid + 54), (bx_0 + brw - 132, CAP + 30 - sh * 0.85),
        (bx_0, CAP + 30 - sh * 0.85),
    ])], brw + 2 * sb)

    # Quotes, apostrophe, curly quotes, backtick, caret, tilde
    add("quotesingle", [rect(psb, CAP - 210, psb + sv * 0.84, CAP)], round(sv * 0.84) + 2 * psb)
    add("quoteleft", [wind([
        (psb, CAP - 200), (psb, CAP - 70), (psb + sv * 0.5, CAP),
        (psb + sv * 0.92, CAP), (psb + sv * 0.45, CAP - 80),
        (psb + sv * 0.92, CAP - 80), (psb + sv * 0.92, CAP - 200),
    ])], round(sv * 0.92) + 2 * psb)
    add("quoteright", [wind([
        (psb, CAP - 120), (psb, CAP), (psb + sv * 0.92, CAP),
        (psb + sv * 0.92, CAP - 130), (psb + sv * 0.42, CAP - 200),
        (psb, CAP - 200), (psb + sv * 0.46, CAP - 120),
    ])], round(sv * 0.92) + 2 * psb)
    add("quotedbl", [
        rect(psb, CAP - 210, psb + sv * 0.82, CAP),
        rect(psb + sv * 0.82 + 64, CAP - 210, psb + 2 * sv * 0.82 + 64, CAP),
    ], round(2 * sv * 0.82 + 64) + 2 * psb)
    q2_off = round(sv * 0.92 + 52)
    add("quotedblleft", [
        *glyphs["quoteleft"],
        *[[(x + q2_off, y) for x, y in c_] for c_ in glyphs["quoteleft"]],
    ], adv["quoteleft"] + q2_off)
    add("quotedblright", [
        *glyphs["quoteright"],
        *[[(x + q2_off, y) for x, y in c_] for c_ in glyphs["quoteright"]],
    ], adv["quoteright"] + q2_off)
    add("guilsinglright", [wind([
        (sb + 10, 440), (sb + 210, 290), (sb + 210, 234),
        (sb + 10, 84), (sb + 10, 158), (sb + 136, 262), (sb + 10, 366),
    ])], 220 + 2 * sb)
    add("grave", [diag_hcap(psb + 20, CAP + 20, psb + 120, CAP - 150, sv * 0.78)], 140 + 2 * psb)
    add("asciicircum", [
        diag_hcap(sb + 20, 440, sb + 190, CAP, sv * 0.84),
        diag_hcap(sb + 360, 440, sb + 190, CAP, sv * 0.84),
    ], 380 + 2 * sb)
    add("asciitilde", [wind([
        (sb, 340), (sb + 110, 430), (sb + 290, 310), (sb + 400, 400),
        (sb + 400, 316), (sb + 290, 226), (sb + 110, 346), (sb, 256),
    ])], 400 + 2 * sb)

    # Math & comparison operators (aligned on figure optical axis y = 360)
    opw = 430
    op_x0 = sb
    op_cx = op_x0 + opw * 0.5
    op_cy = 360
    oh = sh * 0.92
    ov = sv * 0.92
    add("plus", [wind([
        (op_x0, op_cy - oh * 0.5), (op_x0, op_cy + oh * 0.5),
        (op_cx - ov * 0.5, op_cy + oh * 0.5), (op_cx - ov * 0.5, op_cy + opw * 0.5),
        (op_cx + ov * 0.5, op_cy + opw * 0.5), (op_cx + ov * 0.5, op_cy + oh * 0.5),
        (op_x0 + opw, op_cy + oh * 0.5), (op_x0 + opw, op_cy - oh * 0.5),
        (op_cx + ov * 0.5, op_cy - oh * 0.5), (op_cx + ov * 0.5, op_cy - opw * 0.5),
        (op_cx - ov * 0.5, op_cy - opw * 0.5), (op_cx - ov * 0.5, op_cy - oh * 0.5),
    ])], opw + 2 * sb)
    add("minus", [rect(op_x0, op_cy - oh * 0.5, op_x0 + opw, op_cy + oh * 0.5)], opw + 2 * sb)
    add("equal", [
        rect(op_x0, op_cy + 58, op_x0 + opw, op_cy + 58 + oh),
        rect(op_x0, op_cy - 58 - oh, op_x0 + opw, op_cy - 58),
    ], opw + 2 * sb)
    add("notequal", [
        rect(op_x0, op_cy + 58, op_x0 + opw, op_cy + 58 + oh),
        rect(op_x0, op_cy - 58 - oh, op_x0 + opw, op_cy - 58),
        diag_hcap(op_x0 + 88, op_cy - 210, op_x0 + opw - 88, op_cy + 210, sv * 0.78),
    ], opw + 2 * sb)
    add("multiply", [
        diag_perp(op_x0 + 50, op_cy - 165, op_x0 + opw - 50, op_cy + 165, sv * 0.84),
        diag_perp(op_x0 + 50, op_cy + 165, op_x0 + opw - 50, op_cy - 165, sv * 0.84),
    ], opw + 2 * sb)
    add("divide", [
        rect(op_x0, op_cy - oh * 0.5, op_x0 + opw, op_cy + oh * 0.5),
        rect(op_cx - pdot * 0.5, op_cy + 115, op_cx + pdot * 0.5, op_cy + 115 + pdot),
        rect(op_cx - pdot * 0.5, op_cy - 115 - pdot, op_cx + pdot * 0.5, op_cy - 115),
    ], opw + 2 * sb)
    add("plusminus", [
        rect(op_x0, op_cy + 40, op_x0 + opw, op_cy + 40 + oh),
        rect(op_cx - ov * 0.5, op_cy - 100, op_cx + ov * 0.5, op_cy + 250),
        rect(op_x0, op_cy - 210, op_x0 + opw, op_cy - 210 + oh),
    ], opw + 2 * sb)
    add("approxequal", [
        wind([
            (op_x0, op_cy + 98), (op_x0 + 115, op_cy + 180), (op_x0 + 315, op_cy + 72), (op_x0 + opw, op_cy + 154),
            (op_x0 + opw, op_cy + 76), (op_x0 + 315, op_cy - 6), (op_x0 + 115, op_cy + 102), (op_x0, op_cy + 20),
        ]),
        wind([
            (op_x0, op_cy - 76), (op_x0 + 115, op_cy + 6), (op_x0 + 315, op_cy - 102), (op_x0 + opw, op_cy - 20),
            (op_x0 + opw, op_cy - 98), (op_x0 + 315, op_cy - 180), (op_x0 + 115, op_cy - 72), (op_x0, op_cy - 154),
        ]),
    ], opw + 2 * sb)
    add("less", [wind([
        (op_x0 + opw - 20, op_cy + 185), (op_x0 + opw - 20, op_cy + 100),
        (op_x0 + 108, op_cy), (op_x0 + opw - 20, op_cy - 100),
        (op_x0 + opw - 20, op_cy - 185), (op_x0 + 20, op_cy - 36),
        (op_x0 + 20, op_cy + 36),
    ])], opw + 2 * sb)
    add("greater", [wind([
        (op_x0 + 20, op_cy + 185), (op_x0 + opw - 20, op_cy + 36),
        (op_x0 + opw - 20, op_cy - 36), (op_x0 + 20, op_cy - 185),
        (op_x0 + 20, op_cy - 100), (op_x0 + opw - 108, op_cy),
        (op_x0 + 20, op_cy + 100),
    ])], opw + 2 * sb)
    add("lessequal", [
        wind([
            (op_x0 + opw - 20, op_cy + 220), (op_x0 + opw - 20, op_cy + 138),
            (op_x0 + 108, op_cy + 46), (op_x0 + opw - 20, op_cy - 46),
            (op_x0 + opw - 20, op_cy - 128), (op_x0 + 20, op_cy + 12),
            (op_x0 + 20, op_cy + 80),
        ]),
        rect(op_x0 + 20, op_cy - 220, op_x0 + opw - 20, op_cy - 220 + oh),
    ], opw + 2 * sb)
    add("greaterequal", [
        wind([
            (op_x0 + 20, op_cy + 220), (op_x0 + opw - 20, op_cy + 80),
            (op_x0 + opw - 20, op_cy + 12), (op_x0 + 20, op_cy - 128),
            (op_x0 + 20, op_cy - 46), (op_x0 + opw - 108, op_cy + 46),
            (op_x0 + 20, op_cy + 138),
        ]),
        rect(op_x0 + 20, op_cy - 220, op_x0 + opw - 20, op_cy - 220 + oh),
    ], opw + 2 * sb)

    # Percent (twin octagonal crystal rings + razor slash)
    pct_w = 720
    px0_p = sb
    p_ring = 250
    p_cut = 62
    add("percent", [
        *oct_ring(px0_p, CAP - p_ring, px0_p + p_ring, CAP, sv * 0.68, sh * 0.68, p_cut),
        *oct_ring(px0_p + pct_w - p_ring, 0, px0_p + pct_w, p_ring, sv * 0.68, sh * 0.68, p_cut),
        diag_hcap(px0_p + 172, 0, px0_p + pct_w - 172, CAP, sv * 0.78),
    ], pct_w + 2 * sb)

    # Degree (small octagonal crystal ring)
    deg_d = 232
    add("degree", oct_ring(sb, CAP - deg_d, sb + deg_d, CAP, sv * 0.64, sh * 0.64, 58), deg_d + 2 * sb)

    # Euro (faceted C + twin precision bars)
    euw = W + 24
    ex0_e = sb + 56
    ex1_e = sb + euw
    add("Euro", [
        c_bowl(ex0_e, 0, ex1_e, CAP, sv, sh, c, 210, CAP - 210),
        rect(sb, 404, ex0_e + 300, 404 + sh * 0.82),
        rect(sb, 250, ex0_e + 260, 250 + sh * 0.82),
    ], euw + 2 * sb)

    # Dollar (faceted S + central crystal spine)
    dw_s = W - 16
    dcx = sb + dw_s * 0.5
    add("dollar", [
        s_glyph(sb, 0, sb + dw_s, CAP, sv, sh, c),
        rect(dcx - sv * 0.42, -90, dcx + sv * 0.42, CAP + 90),
    ], dw_s + 2 * sb)

    # Sterling £ and Yen ¥
    add("sterling", [
        c_bowl(sb + 40, 290, sb + W - 20, CAP, sv * 0.9, sh * 0.9, c * 0.85, 290, CAP - 190),
        rect(sb + 40, 0, sb + 40 + sv * 0.9, 340),
        rect(sb, 0, sb + W - 10, sh),
        rect(sb, 320, sb + W - 140, 320 + sh * 0.85),
    ], W + 2 * sb)
    add("yen", [
        *glyphs["Y"],
        rect(sb + 40, 310, sb + yw - 40, 310 + sh * 0.82),
        rect(sb + 40, 170, sb + yw - 40, 170 + sh * 0.82),
    ], adv["Y"])

    # Number sign #, asterisk *, ampersand &, at @
    nw_h = 540
    nx0_h = sb
    h_st = sv * 0.78
    add("numbersign", [
        diag_hcap(nx0_h + 115, 0, nx0_h + 185, CAP, h_st),
        diag_hcap(nx0_h + 355, 0, nx0_h + 425, CAP, h_st),
        rect(nx0_h + 24, 460, nx0_h + nw_h, 460 + sh * 0.84),
        rect(nx0_h, 194, nx0_h + nw_h - 24, 194 + sh * 0.84),
    ], nw_h + 2 * sb)

    # Asterisk (6-point crystal star)
    ast_cx = sb + 190
    ast_cy = 530
    ast_r = 160
    ast_contours = [rect(ast_cx - sv * 0.36, ast_cy - ast_r, ast_cx + sv * 0.36, ast_cy + ast_r)]
    for deg in (60, 120):
        rad = math.radians(deg)
        dx = math.cos(rad) * ast_r
        dy = math.sin(rad) * ast_r
        ast_contours.append(diag_perp(ast_cx - dx, ast_cy - dy, ast_cx + dx, ast_cy + dy, sv * 0.68))
    add("asterisk", ast_contours, 380 + 2 * sb)

    # Ampersand (crisp faceted geometric &)
    amp_w = W + 36
    ax0_m, ax1_m = sb, sb + amp_w
    add("ampersand", [
        *oct_ring(ax0_m + 52, 368, ax0_m + 372, CAP, sv * 0.80, sh * 0.80, 76),
        *oct_ring(ax0_m, 0, ax0_m + 412, 392, sv * 0.82, sh * 0.82, 92),
        diag_hcap(ax0_m + 228, 368, ax1_m - 36, 0, sv * 0.84),
    ], amp_w + 2 * sb)

    # At sign @ (balanced crystal spiral)
    at_w = W + 150
    add("at", [
        c_bowl(sb, -36, sb + at_w, CAP + 16, sv * 0.72, sh * 0.72, c * 1.05, 96, 260),
        *oct_ring(sb + 158, 166, sb + at_w - 158, 524, sv * 0.72, sh * 0.72, 74),
        rect(sb + at_w - 158 - sv * 0.72, 166, sb + at_w - 158, 524),
    ], at_w + 2 * sb)

    # Arrows (for KPI deltas ↑ ↓ → ←)
    arw = 480
    acx = sb + arw * 0.5
    ast_w = sv * 0.84
    add("arrowup", [
        rect(acx - ast_w * 0.5, 40, acx + ast_w * 0.5, CAP - 70),
        diag_perp(acx - 170, CAP - 210, acx, CAP - 40, ast_w),
        diag_perp(acx + 170, CAP - 210, acx, CAP - 40, ast_w),
    ], arw + 2 * sb)
    add("arrowdown", [
        rect(acx - ast_w * 0.5, 70, acx + ast_w * 0.5, CAP - 40),
        diag_perp(acx - 170, 210, acx, 40, ast_w),
        diag_perp(acx + 170, 210, acx, 40, ast_w),
    ], arw + 2 * sb)
    add("arrowright", [
        rect(sb, 360 - sh * 0.44, sb + arw - 50, 360 + sh * 0.44),
        diag_perp(sb + arw - 190, 360 + 165, sb + arw - 24, 360, ast_w),
        diag_perp(sb + arw - 190, 360 - 165, sb + arw - 24, 360, ast_w),
    ], arw + 2 * sb)
    add("arrowleft", [
        rect(sb + 50, 360 - sh * 0.44, sb + arw, 360 + sh * 0.44),
        diag_perp(sb + 190, 360 + 165, sb + 24, 360, ast_w),
        diag_perp(sb + 190, 360 - 165, sb + 24, 360, ast_w),
    ], arw + 2 * sb)
    # Sort & indicator symbols used across tables (↕ ⇅ ▲ ▼ ◆)
    add("arrowupdn", [
        rect(acx - ast_w * 0.46, 80, acx + ast_w * 0.46, CAP - 80),
        diag_perp(acx - 140, CAP - 190, acx, CAP - 40, ast_w * 0.92),
        diag_perp(acx + 140, CAP - 190, acx, CAP - 40, ast_w * 0.92),
        diag_perp(acx - 140, 190, acx, 40, ast_w * 0.92),
        diag_perp(acx + 140, 190, acx, 40, ast_w * 0.92),
    ], arw + 2 * sb)
    ud_w = 560
    ud_l = sb + 140
    ud_r = sb + ud_w - 140
    ud_st = ast_w * 0.82
    add("updownarrows", [
        rect(ud_l - ud_st * 0.5, 40, ud_l + ud_st * 0.5, CAP - 76),
        diag_perp(ud_l - 110, CAP - 180, ud_l, CAP - 46, ud_st),
        diag_perp(ud_l + 110, CAP - 180, ud_l, CAP - 46, ud_st),
        rect(ud_r - ud_st * 0.5, 76, ud_r + ud_st * 0.5, CAP - 40),
        diag_perp(ud_r - 110, 180, ud_r, 46, ud_st),
        diag_perp(ud_r + 110, 180, ud_r, 46, ud_st),
    ], ud_w + 2 * sb)
    tri_w = 460
    tri_cx = sb + tri_w * 0.5
    add("triagup", [wind([(sb, 140), (tri_cx, 580), (sb + tri_w, 140)])], tri_w + 2 * sb)
    add("triagdn", [wind([(sb, 580), (sb + tri_w, 580), (tri_cx, 140)])], tri_w + 2 * sb)
    add("diamond", [wind([
        (tri_cx, 620), (sb + tri_w, 360), (tri_cx, 100), (sb, 360),
    ])], tri_w + 2 * sb)

    # Latin-1 diacritics (Ä Ö Ü ä ö ü ß) + Greek Δ μ for telemetry (Δ latency, μs)
    def add_umlaut(base_name: str, target_name: str, y_top: float) -> None:
        base = glyphs[base_name]
        w = adv[base_name]
        ds = round(lsv * 0.96)
        gap = 74
        cx_u = w * 0.5
        y0_u = y_top + 68
        d1 = rect(cx_u - gap * 0.5 - ds, y0_u, cx_u - gap * 0.5, y0_u + ds)
        d2 = rect(cx_u + gap * 0.5, y0_u, cx_u + gap * 0.5 + ds, y0_u + ds)
        add(target_name, [*base, d1, d2], w)

    add_umlaut("A", "Adieresis", CAP)
    add_umlaut("O", "Odieresis", CAP)
    add_umlaut("U", "Udieresis", CAP)
    add_umlaut("a", "adieresis", XH)
    add_umlaut("o", "odieresis", XH)
    add_umlaut("u", "udieresis", XH)

    # Delta (crystal triangle Δ)
    add("Delta", [
        wind([(ax0, 0), (amid, CAP), (ax1, 0)]),
        wind([(ax0 + a_hw * 1.15, sh), (ax1 - a_hw * 1.15, sh), (amid, CAP - sh * 1.95)], hole=True),
    ], adv["A"])

    # mu (μ for microseconds)
    add("mu", [
        *glyphs["u"],
        rect(ux0_l, DESCENDER, ux0_l + lsv, 80),
    ], adv["u"])

    # germandbls ß
    szw = LW + 44
    sx0, sx1 = lsb, lsb + szw
    add("germandbls", [
        wind([
            (sx0, 0), (sx0, CAP - cx), (sx0 + cx, CAP), (sx1 - 24 - cx, CAP),
            (sx1 - 24, CAP - cx), (sx1 - 24, 430), (sx1 - 92, 376),
            (sx1, 316), (sx1, cx), (sx1 - cx, 0), (sx0 + lsv + 54, 0),
            (sx0 + lsv + 54, lsh), (sx1 - lsv - cxi, lsh), (sx1 - lsv, lsh + cxi),
            (sx1 - lsv, 290), (sx1 - lsv - 64, 344), (sx0 + lsv + 92, 344),
            (sx0 + lsv + 92, 408), (sx1 - 24 - lsv, 452),
            (sx1 - 24 - lsv, CAP - lsh - cxi), (sx1 - 24 - lsv - cxi, CAP - lsh),
            (sx0 + lsv + cxi, CAP - lsh), (sx0 + lsv, CAP - lsh - cxi),
            (sx0 + lsv, 0),
        ])
    ], szw + 2 * lsb)

    return glyphs, adv


CMAP: dict[int, str] = {
    0x0020: "space",
    0x0021: "exclam",
    0x0022: "quotedbl",
    0x0023: "numbersign",
    0x0024: "dollar",
    0x0025: "percent",
    0x0026: "ampersand",
    0x0027: "quotesingle",
    0x0028: "parenleft",
    0x0029: "parenright",
    0x002A: "asterisk",
    0x002B: "plus",
    0x002C: "comma",
    0x002D: "hyphen",
    0x002E: "period",
    0x002F: "slash",
    0x0030: "zero", 0x0031: "one", 0x0032: "two", 0x0033: "three", 0x0034: "four",
    0x0035: "five", 0x0036: "six", 0x0037: "seven", 0x0038: "eight", 0x0039: "nine",
    0x003A: "colon",
    0x003B: "semicolon",
    0x003C: "less",
    0x003D: "equal",
    0x003E: "greater",
    0x003F: "question",
    0x0040: "at",
    **{0x0041 + i: chr(65 + i) for i in range(26)},
    0x005B: "bracketleft",
    0x005C: "backslash",
    0x005D: "bracketright",
    0x005E: "asciicircum",
    0x005F: "underscore",
    0x0060: "grave",
    **{0x0061 + i: chr(97 + i) for i in range(26)},
    0x007B: "braceleft",
    0x007C: "bar",
    0x007D: "braceright",
    0x007E: "asciitilde",
    0x00A0: "nbspace",
    0x00A3: "sterling",
    0x00A5: "yen",
    0x00B0: "degree",
    0x00B1: "plusminus",
    0x00B7: "periodcentered",
    0x00C4: "Adieresis",
    0x00D6: "Odieresis",
    0x00D7: "multiply",
    0x00DC: "Udieresis",
    0x00DF: "germandbls",
    0x00E4: "adieresis",
    0x00F6: "odieresis",
    0x00F7: "divide",
    0x00FC: "udieresis",
    0x0394: "Delta",
    0x03BC: "mu",
    0x2013: "endash",
    0x2014: "emdash",
    0x2018: "quoteleft",
    0x2019: "quoteright",
    0x201C: "quotedblleft",
    0x201D: "quotedblright",
    0x2022: "bullet",
    0x2026: "ellipsis",
    0x203A: "guilsinglright",
    0x20AC: "Euro",
    0x2190: "arrowleft",
    0x2191: "arrowup",
    0x2192: "arrowright",
    0x2193: "arrowdown",
    0x2195: "arrowupdn",
    0x21C5: "updownarrows",
    0x2212: "minus",
    0x2248: "approxequal",
    0x2260: "notequal",
    0x2264: "lessequal",
    0x2265: "greaterequal",
    0x25B2: "triagup",
    0x25BC: "triagdn",
    0x25C6: "diamond",
}

KERNING: dict[tuple[str, str], int] = {
    # Signature diagonal pairs
    ("A", "V"): -56, ("V", "A"): -56, ("A", "W"): -44, ("W", "A"): -44,
    ("A", "T"): -52, ("T", "A"): -52, ("A", "Y"): -52, ("Y", "A"): -52,
    ("L", "T"): -56, ("L", "V"): -52, ("L", "W"): -42, ("L", "Y"): -56,
    ("F", "A"): -44, ("P", "A"): -48, ("T", "O"): -22, ("O", "T"): -22,
    ("V", "O"): -24, ("O", "V"): -24, ("W", "O"): -18, ("Y", "O"): -24,
    # Title-case pairs (for Overview, Trends, Explore, Logs, Cache, Compare, Reliability)
    ("T", "r"): -28, ("T", "e"): -34, ("T", "o"): -34, ("T", "a"): -34,
    ("V", "a"): -26, ("V", "e"): -26, ("V", "o"): -26,
    ("W", "a"): -22, ("W", "e"): -22, ("W", "o"): -22,
    ("Y", "a"): -30, ("Y", "e"): -30, ("Y", "o"): -30,
    ("F", "a"): -24, ("F", "e"): -20, ("F", "o"): -20,
    ("P", "a"): -20, ("P", "e"): -16, ("P", "o"): -16,
    ("L", "o"): -22, ("L", "e"): -18,
    ("r", "e"): -14, ("r", "o"): -14, ("r", "a"): -14,
    ("v", "e"): -16, ("w", "e"): -12, ("y", "e"): -16,
    # Brand wordmark micro-optical tuning
    ("G", "H"): -8, ("H", "N"): -6, ("N", "T"): -12,
    # Numeric punctuation (digits themselves stay strictly tabular!)
    ("seven", "period"): -44, ("seven", "comma"): -44,
    ("one", "period"): -24, ("four", "period"): -20,
    ("F", "period"): -54, ("P", "period"): -54, ("T", "period"): -54,
    ("V", "period"): -54, ("W", "period"): -44, ("Y", "period"): -54,
}


def _draw_contours(pen, contours: list[Contour], *, reverse_for_cff: bool = False) -> None:
    for contour in contours:
        if len(contour) < 3:
            continue
        pts = list(reversed(contour)) if reverse_for_cff else contour
        pen.moveTo(pts[0])
        for pt in pts[1:]:
            pen.lineTo(pt)
        pen.closePath()


def _metrics_for(glyphs: dict[str, list[Contour]], adv: dict[str, int]) -> dict[str, tuple[int, int]]:
    out: dict[str, tuple[int, int]] = {}
    for name, w in adv.items():
        cs = glyphs.get(name, [])
        xs = [p[0] for c in cs for p in c]
        lsb = min(xs) if xs else 0
        out[name] = (w, lsb)
    return out


def _name_strings(sp: WeightSpec) -> dict[str, str]:
    full = f"GHNT Display {sp.style}"
    ps = f"GHNTDisplay-{sp.ps_suffix}"
    return {
        "copyright": "Copyright (c) 2026 GHNT. Custom geometric crystal display typeface.",
        "familyName": "GHNT Display",
        "styleName": sp.style,
        "uniqueFontIdentifier": f"1.000;GHNT;{ps}",
        "fullName": full,
        "version": "Version 1.000",
        "psName": ps,
        "manufacturer": "GHNT",
        "designer": "GHNT Brand System",
        "description": "Faceted gahnite-crystal geometric display typeface with strict tabular figures.",
        "typographicFamily": "GHNT Display",
        "typographicSubfamily": sp.style,
    }


def _apply_kerning(font: TTFont, valid_kern: dict[tuple[str, str], int]) -> None:
    """Attach both legacy kern format-0 and OpenType GPOS kern feature."""
    if not valid_kern:
        return
    kern_table = newTable("kern")
    kern_table.version = 0
    sub = KernTable_format_0()
    sub.version = 0
    sub.coverage = 1
    sub.kernTable = dict(valid_kern)
    kern_table.kernTables = [sub]
    font["kern"] = kern_table

    lines = ["feature kern {"]
    for (left, right), val in sorted(valid_kern.items()):
        lines.append(f"  pos {left} {right} {val};")
    lines.append("} kern;")
    addOpenTypeFeaturesFromString(font, "\n".join(lines))


def _build_ttf(sp: WeightSpec, glyphs: dict[str, list[Contour]], adv: dict[str, int], out_dir: Path) -> Path:
    glyph_order = [".notdef"] + sorted(k for k in glyphs if k != ".notdef")
    fb = FontBuilder(UPM, isTTF=True)
    fb.setupGlyphOrder(glyph_order)
    fb.setupCharacterMap(CMAP)

    tt_glyphs = {}
    for name in glyph_order:
        pen = TTGlyphPen(None)
        _draw_contours(pen, glyphs[name], reverse_for_cff=False)
        tt_glyphs[name] = pen.glyph()
    fb.setupGlyf(tt_glyphs)

    metrics = _metrics_for(glyphs, adv)
    fb.setupHorizontalMetrics(metrics)
    fb.setupHorizontalHeader(ascent=ASCENDER, descent=DESCENDER, lineGap=120)
    fb.setupNameTable(_name_strings(sp))
    fs_sel = (1 << 5) if sp.is_bold else (1 << 6)
    fs_sel |= 1 << 7  # USE_TYPO_METRICS
    fb.setupOS2(
        version=4,
        sTypoAscender=ASCENDER,
        sTypoDescender=DESCENDER,
        sTypoLineGap=120,
        usWinAscent=ASCENDER + 40,
        usWinDescent=abs(DESCENDER) + 20,
        usWeightClass=sp.weight_class,
        sxHeight=XH,
        sCapHeight=CAP,
        fsSelection=fs_sel,
        fsType=0,
        achVendID="GHNT",
    )
    fb.setupPost()
    fb.setupHead(
        unitsPerEm=UPM,
        lowestRecPPEM=8,
        macStyle=1 if sp.is_bold else 0,
        created=3881116800,
        modified=3881116800,
    )

    valid_kern = {pair: val for pair, val in KERNING.items() if pair[0] in glyphs and pair[1] in glyphs}
    _apply_kerning(fb.font, valid_kern)

    stem = f"GHNTDisplay-{sp.ps_suffix}"
    ttf_path = out_dir / f"{stem}.ttf"
    woff2_path = out_dir / f"{stem}.woff2"
    fb.save(str(ttf_path))

    # Compile WOFF2 directly from saved TTF using fontTools + brotli
    woff_font = TTFont(str(ttf_path))
    woff_font.flavor = "woff2"
    woff_font.save(str(woff2_path))
    woff_font.close()
    return ttf_path


def _build_otf(sp: WeightSpec, glyphs: dict[str, list[Contour]], adv: dict[str, int], out_dir: Path) -> Path:
    glyph_order = [".notdef"] + sorted(k for k in glyphs if k != ".notdef")
    fb = FontBuilder(UPM, isTTF=False)
    fb.setupGlyphOrder(glyph_order)
    fb.setupCharacterMap(CMAP)

    charstrings = {}
    for name in glyph_order:
        pen = T2CharStringPen(adv[name], None)
        _draw_contours(pen, glyphs[name], reverse_for_cff=True)
        charstrings[name] = pen.getCharString()

    ps = f"GHNTDisplay-{sp.ps_suffix}"
    fb.setupCFF(
        psName=ps,
        fontInfo={"FullName": f"GHNT Display {sp.style}", "FamilyName": "GHNT Display", "Weight": sp.style},
        charStringsDict=charstrings,
        privateDict={"defaultWidthX": 0, "nominalWidthX": 0},
    )
    metrics = _metrics_for(glyphs, adv)
    fb.setupHorizontalMetrics(metrics)
    fb.setupHorizontalHeader(ascent=ASCENDER, descent=DESCENDER, lineGap=120)
    fb.setupNameTable(_name_strings(sp))
    fs_sel = (1 << 5) if sp.is_bold else (1 << 6)
    fs_sel |= 1 << 7
    fb.setupOS2(
        version=4,
        sTypoAscender=ASCENDER,
        sTypoDescender=DESCENDER,
        sTypoLineGap=120,
        usWinAscent=ASCENDER + 40,
        usWinDescent=abs(DESCENDER) + 20,
        usWeightClass=sp.weight_class,
        sxHeight=XH,
        sCapHeight=CAP,
        fsSelection=fs_sel,
        fsType=0,
        achVendID="GHNT",
    )
    fb.setupPost()
    fb.setupHead(
        unitsPerEm=UPM,
        lowestRecPPEM=8,
        macStyle=1 if sp.is_bold else 0,
        created=3881116800,
        modified=3881116800,
    )
    valid_kern = {pair: val for pair, val in KERNING.items() if pair[0] in glyphs and pair[1] in glyphs}
    _apply_kerning(fb.font, valid_kern)

    otf_path = out_dir / f"{ps}.otf"
    fb.save(str(otf_path))
    return otf_path


def main() -> None:
    out_dir = Path(__file__).resolve().parent.parent / "fonts"
    out_dir.mkdir(parents=True, exist_ok=True)
    for sp in (REGULAR, MEDIUM, BOLD):
        glyphs, adv = build_glyphs(sp)
        # Verify strict tabular figures
        fig_widths = {adv[n] for n in ("zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine")}
        assert len(fig_widths) == 1, f"Non-tabular digits in {sp.style}: {fig_widths}"
        ttf = _build_ttf(sp, glyphs, adv, out_dir)
        otf = _build_otf(sp, glyphs, adv, out_dir)
        woff2 = ttf.with_suffix(".woff2")
        print(
            f"Built GHNT Display {sp.style:6s}: {len(glyphs)} glyphs | tabular={sp.fig_adv} | "
            f"ttf={ttf.stat().st_size}B otf={otf.stat().st_size}B woff2={woff2.stat().st_size}B"
        )


if __name__ == "__main__":
    main()
