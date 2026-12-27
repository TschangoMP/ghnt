# Third-Party Notices

GHNT is licensed under the MIT License (see [LICENSE](LICENSE)). Prebuilt binaries, committed `crates/ghnt/web-dist/` bundles, and standalone `ghnt export` HTML reports incorporate the following third-party open-source components under permissive licenses.

## Embedded Web UI Components

### uPlot (`uplot`)
- **License:** MIT
- **Copyright:** Copyright (c) 2025, Leon Sorokin
- **Repository:** https://github.com/leeoniya/uPlot

### Svelte (`svelte`)
- **License:** MIT
- **Copyright:** Copyright (c) 2016-2026 Svelte Contributors
- **Repository:** https://github.com/sveltejs/svelte

---

## Bundled Rust & Native Components

### SQLite (via `rusqlite` / `libsqlite3-sys`)
- **SQLite License:** Public Domain (https://sqlite.org/copyright.html)
- **`rusqlite` / `libsqlite3-sys` License:** MIT

### `ring`
- **License:** Apache-2.0 AND ISC (portions under OpenSSL/SSLeay / BoringSSL permissive licenses; see crate `LICENSE` for full notices)
- **Repository:** https://github.com/briansmith/ring

### `webpki-roots`
- **License:** CDLA-Permissive-2.0 (Mozilla Root Store CA certificate data)
- **Repository:** https://github.com/rustls/webpki-roots

### `icu_*` and `unicode-ident`
- **License:** Unicode-3.0 (and MIT OR Apache-2.0 for `unicode-ident`)
- **Reference:** https://www.unicode.org/license.txt

### `subtle` and `matchit`
- **License:** BSD-3-Clause

### `sync_wrapper`
- **License:** Apache-2.0

### `cfg_aliases`
- **License:** MIT (see upstream `NOTICES.md`)

### Core Rust Ecosystem Crates (MIT / Apache-2.0)
- `axum`, `hyper`, `hyper-util`, `hyper-rustls`, `rustls`, `tower-http`, `tokio`, `tokio-stream`, `reqwest`, `serde`, `serde_json`, `toml`, `clap`, `chrono`, `chrono-tz`, `ratatui`, `crossterm`, `flate2`, `nvml-wrapper`, `sysinfo`, `rust-embed`, `base64`, `bytes`, `futures-util`, `hex`, `http-body-util`, `memchr`, `sha2`, `tracing`, `tracing-subscriber`, `uuid`.

---

## Optional User-Local Pricing Catalogs (`ghnt prices sync`)

GHNT does not redistribute third-party pricing catalogs in its source tree or binary. When invoked explicitly by the user via `ghnt prices sync`, GHNT fetches directly into `~/.config/ghnt/prices.json`:
- **`models.dev`** (`anomalyco/models.dev`) — MIT License (default)
- **`litellm`** (`BerriAI/litellm`) — MIT License
- **`openrouter`** — opt-in user-local fetch from `openrouter.ai/api/v1/models`
