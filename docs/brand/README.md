# GHNT brand assets

Typeface, color palette, glass CSS tokens, and SVG logos for GHNT.

## Contents

- [brand-book.html](brand-book.html): offline HTML preview with embedded `GHNT Display` WOFF2 fonts, sidebar preview, glass playground, font tester, WCAG contrast swatches, and SVG copy buttons.
- [fonts/](fonts/): `GHNT Display` in Regular (`400`), Medium (`500`), and Bold (`700`) as `.woff2`, `.ttf`, and `.otf` (137 glyphs, tabular digits).
- Design tokens and glass styling: [tokens.css](tokens.css), [tokens.json](tokens.json), [glass.css](glass.css), [glass.js](glass.js).
- Logos (`64x64` faceted crystal geometry):
  - Full emblems: [logos/](logos/) (`ghnt.svg`, `overview.svg`, `trends.svg`, `explore.svg`, `logs.svg`, `cache.svg`, `compare.svg`, `bench.svg`, `reliability.svg`, `ghnt-favicon.svg`, `ghnt-wordmark.svg`, `ghnt-wordmark-light.svg`)
  - Sidebar marks (transparent): [logos/sidebar/](logos/sidebar/)
  - Monochrome marks (`currentColor`): [logos/mono/](logos/mono/)

## Regenerating assets

```bash
python3 docs/brand/scripts/build_font.py        # requires fontTools + brotli
python3 docs/brand/scripts/build_logos.py       # stdlib only
python3 docs/brand/scripts/build_brand_book.py  # stdlib only
```

The app uses `fonts/GHNTDisplay-{Regular,Medium,Bold}.woff2` in `web/src/assets/fonts/`, `logos/ghnt-favicon.svg` in `crates/ghnt/assets/favicon.svg`, and the sidebar marks in `web/src/components/Sidebar.svelte`.
