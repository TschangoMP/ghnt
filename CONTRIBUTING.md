# Contributing to GHNT

Contributions are welcome, especially new inference runtime adapters, hardware probes, coding-agent log scanners, bug fixes, and documentation fixes.

## Before opening a pull request

1. Open an issue before starting large features, schema changes, or new dependencies.
2. Keep each PR focused on one change. Avoid mixing formatting sweeps or unrelated refactors with functional changes.
3. Preserve GHNT's guarantees:
   - Metadata only: never log, store, or display prompt text, completion text, or OTLP message bodies.
   - Offline web UI: do not add external fonts, scripts, or CDN URLs to the web UI or `ghnt export`.
   - Loopback safety: any new HTTP mutation or ingest endpoint must enforce loopback checks, `Content-Type` validation, and bounded request sizes.

## Pull request rules

- Do not hand-edit `crates/ghnt/web-dist/`, commit binary executables, or vendor minified scripts. If you edit `web/src/`, rebuild with `cd web && npm run build`; CI checks that committed assets match a fresh build.
- Any PR touching `.github/workflows/`, `Cargo.toml`, `Cargo.lock`, `web/package*.json`, `Dockerfile`, or `scripts/` needs an explanation in the PR description and must pass `cargo-deny`, `zizmor`, and `dependency-review`.
- AI coding tools are fine as long as a human author understands, tests, and takes responsibility for every line. Note AI assistance in the PR checklist. Unreviewed bulk AI-generated PRs will be closed.

## Local checks

Run the CI checks locally before opening a PR:

```bash
# Frontend (if web/ changed)
cd web
npm ci --ignore-scripts
npm rebuild esbuild
npm test
npm run build
cd ..

# Rust core
cargo fmt --all -- --check
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
```

## Good places to help

- Local engine adapters in `crates/ghnt/src/adapters/` (for example TabbyAPI, Aphrodite, or TensorRT-LLM).
- Read-only coding-agent log scanners in `crates/ghnt/src/agents.rs`.
- Platform hardware telemetry (AMD ROCm, Intel Arc, Apple Silicon).
