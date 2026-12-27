# Changelog

All notable changes to GHNT are listed here.

## [0.3.0] (2026-12-27)

- Added an OTLP/HTTP GenAI receiver (`POST /v1/traces`, `POST /v1/logs`) supporting JSON and Protobuf with bounded gzip decompression for Claude Code OTel (`CLAUDE_CODE_ENABLE_TELEMETRY=1`), LiteLLM, LangChain, PydanticAI, and OpenLLMetry. Prompt, completion, and body attributes are dropped at parse time.
- Added multi-upstream proxy routing via `[[proxy.routes]]` or `--proxy-route`, supporting model wildcards, path prefixes, `X-GHNT-Upstream`, `/r/<route>/v1/...`, optional `strip_prefix`, per-route API key headers (`Authorization` or `x-api-key`), and parallel aggregated `GET /v1/models`.
- Added standardized benchmarking (`quick`, `standard`, `context-sweep` up to 128K, `agent-cache`), Best-Of leaderboards, `1200x630` PNG scorecards, Reddit/GitHub Markdown export, session capture (`ghnt bench capture`), `ghnt_bench_v1` and `llama-bench -o json` import (`ghnt bench import`), and CLI-only harness benchmarking (`ghnt bench harness`).
- Added a built-in MCP server (`ghnt mcp` and `POST /mcp`) with 8 tools, 4 resources, and 4 prompts over stdio and loopback Streamable HTTP (read-only by default, opt-in `--allow-bench`).
- Added LAN authentication (`GHNT_AUTH_TOKEN`, `GHNT_BASIC_AUTH`, `bearer_token_file`, constant-time SHA-256, fail-closed) and a rootless service installer (`ghnt service install|uninstall|status|print`) for Linux `systemd --user` and macOS `launchd`.
- Added release packaging and CI security checks: SHA-pinned GitHub Actions, SLSA build provenance attestations, `cargo-deny`, `zizmor`, glibc 2.28 Linux binaries (preserving NVML `dlopen`), macOS arm64/x64, Windows x64, `cargo binstall`, minimal glibc container image, `maturin` wheel config, and `ghnt export --demo`.
- Hardened shareable bench exports, offline HTML exports, proxy route/engine fallbacks, and live HTTP/MCP responses against leaking local file paths, upstream IPs, userinfo, or session keys.

## [0.2.0] (2026-12-26)

- Rewrote the core in Rust (`axum`, `hyper` 1.x + `rustls`, bundled SQLite WAL, `nvml-wrapper`, `ratatui` TUI) with an embedded Svelte 5 + `uPlot` web UI, single-file `ghnt export`, multi-GPU and multi-engine Overview, read-only coding-agent scanners (Claude Code, OpenCode, Codex CLI, Mistral Vibe), and offline reference cloud pricing (`ghnt prices sync`).
