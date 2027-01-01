# GHNT roadmap

GHNT is a single-binary observability and benchmarking dashboard for local and hybrid LLMs. It combines coding-agent token and cache tracking, Read/Think/Answer latency breakdowns (TTFT vs. TTFA), live multi-GPU and engine telemetry, standardized benchmarks, and single-file offline HTML exports.

## Design principles

1. Single Rust binary with bundled SQLite WAL and low memory overhead (<20 MiB RAM), distributed via Homebrew, `curl | sh`, `cargo binstall`, and Python binary wheels (`uvx ghnt` / `pip install ghnt` via `maturin`).
2. Metadata only: GHNT never logs, stores, or displays prompt or completion text, and opens log files strictly read-only.
3. Works out of the box: auto-discovers running local engines (Ollama, llama.cpp, vLLM/SGLang, LM Studio, Basalt/Strata, KoboldCpp, TabbyAPI), scans native coding-agent logs without requiring a proxy, and bundles offline cloud reference rates.
4. Dual delivery: one embedded web build serves both the live SSE dashboard (cached and gzipped over SSH/LAN/WSL2) and self-contained offline HTML reports (`ghnt export --out report.html`, opening over `file://`).
5. Explicit provenance: records measured TTFT, TTFA (first non-reasoning answer token), multi-GPU NVML wattage, and token counts directly, and marks every metric as measured or modeled.

## Architecture

```text
Ingest Sources                             Live Probes (async parallel)
├─ Hyper streaming OpenAI/Anthropic proxy  ├─ RuntimeAdapter (auto-discovered or configured)
│  └─ forward-first zero-copy Bytes tee,   │  ├─ Ollama (/api/ps)
│     chunked bodies, exact TTFT & TTFA    │  ├─ llama.cpp (/models, opt-in /slots)
├─ Read-only JSONL / Agent Log Scanners    │  ├─ vLLM / SGLang (Prometheus /metrics)
│  ├─ Strata / Gateway / LiteLLM JSONL     │  ├─ LM Studio / mlx_lm.server
│  └─ Native Claude Code / OpenCode /      │  └─ Basalt / Strata (/health, /metrics)
│     Codex / Mistral Vibe readers         └─ Multi-GPU HardwareProbe
└─ OTLP/HTTP GenAI receiver (Phase 3)         ├─ NVIDIA NVML (dlopen, ~2.8 ms/poll)
                                              ├─ Host CPU / RAM (sysinfo)
                                              └─ AMD amdgpu sysfs / Apple IOReport
                    │                                         │
                    ▼                                         ▼
     SQLite WAL (rusqlite bundled)                Lock-Free Live Bus
  ├─ 1 writer actor + O(1) counters        ├─ tokio::sync::watch (runtime coalescing)
  ├─ Concurrent RO WAL reader pool         └─ tokio::sync::broadcast (monotonic delta
  ├─ PRAGMA user_version = 4 migrations       + Lagged -> event: reset)
  ├─ requests + cursors + rollups_hour
  └─ hw_samples + bench_runs + bench_points + model_price_overrides
                    │                                         │
                    └──────────────────┬──────────────────────┘
                                       ▼
          Single Rust Binary (axum + tower-http gzip/CSP + rust-embed)
          ├─ Browser UI: Svelte 5 Runes + uPlot (cached /assets/*)
          ├─ Offline Export: `ghnt export` (vite-plugin-singlefile + embedded JSON)
          └─ Terminal Surfaces: `ghnt stats`, `ghnt statusline` (<20 ms), `ghnt top` (ratatui)
```

## Phase 1: v0.1 foundation (complete)

- [x] Standalone `ghnt` package, TOML config (`ghnt.toml`), XDG paths, auto-timezone, configurable currency.
- [x] Pluggable runtime adapters (Basalt/Strata, Ollama, llama.cpp, vLLM/SGLang) and decoupled hardware probe (`nvidia-smi`, `/proc`).
- [x] Read-only JSONL tailing (Strata, Gateway, LiteLLM, custom `field_map`) and transparent OpenAI-compatible proxy capturing `ttft_ms` and `ttfa_ms`.
- [x] Overflow-safe SSE queues (`reset` on lag), `/health` error diagnostics, CSP headers, and `ghnt demo`.

## Phase 2: v0.2 Rust single-binary core and UI (complete)

### 2A. Rust core (`crates/ghnt`)
- [x] Frozen SQLite and HTTP API contract ([`docs/v0.2-contract.md`](docs/v0.2-contract.md)).
- [x] Storage (`rusqlite` bundled WAL): dedicated writer with O(1) counters, concurrent RO reader pool, auto-migration from v1/v2 DBs, incremental `rollups_hour` and `hw_samples` tables, and streaming 64 KiB JSONL tailing.
- [x] Server-aggregated v0.2 API (`/api/summary`, `/api/timeseries`, `/api/breakdown`, paginated `/api/requests`) with backward compatibility on `/api/usage`, `/api/live`, `/events`, `/health`, and `ghnt export`, plus `tower-http` gzip compression.
- [x] Forward-first streaming proxy (`hyper` 1.x + `rustls`): pooled HTTP/1.1+H2 upstream connections, chunked request body streaming, `X-GHNT-Session`/`X-Session-Id` extraction, `ttft_ms` + `ttfa_ms`, and no prompt or reply storage.
- [x] Lock-free SSE fanout: `tokio::sync::watch` for runtime heartbeats and `tokio::sync::broadcast` for monotonic deltas (`Lagged` triggers `event: reset`).
- [x] Multi-GPU and cross-platform hardware probes plus async adapters: `nvml-wrapper` (`dlopen`, full `gpus[]` array), `sysinfo` (Linux/macOS/Windows CPU and RAM), parallel adapter polling, and local engine auto-discovery.
- [x] Bundled reference cloud pricing with fuzzy quant and tag matching, plus opt-in `ghnt prices sync`.
- [x] Terminal commands: `ghnt stats`, `<20 ms` `ghnt statusline`, and `ghnt top` (`ratatui` live TUI).

### 2B. Native coding-agent readers and storage maintenance
- [x] Read-only scanners (`ghnt scan` / `ghnt serve --scan-agents`) for Claude Code (`~/.claude/projects/**/*.jsonl`), OpenCode (`opencode.db` `session_message` and legacy `message`), Codex CLI (`~/.codex/sessions/**/*.jsonl`), and Mistral Vibe (`~/.vibe/logs/session/unified/`) with `session_key` populated.
- [x] LM Studio (`/api/v0/models` + `/v1/models`) and `mlx_lm.server` runtime adapters, plus AMD `amdgpu` sysfs and Apple Silicon hardware probes.
- [x] Retention and compaction (`retention_days`, `ghnt db compact`, `ghnt db stats`).

### 2C. Svelte 5 + `uPlot` web UI
- [x] Stopped 1Hz SVG gauge `innerHTML` teardown, defaulted to `All models` with an explicit "Follow live model" pill, persisted filters and tabs in the URL hash (`#range=7d&model=...`) and theme in `localStorage`, added live KV occupancy and `/health` degraded banners, and fixed sticky headers and mobile heatmaps.
- [x] Migrated the UI to Svelte 5 Runes + Vite + `uPlot` embedded via `rust-embed` (strict CSP without `'unsafe-inline'` in `script-src`, cached `/assets/*` with `ETag`/`304`, and `vite-plugin-singlefile` `export/index.html` for offline `ghnt export`).
- [x] Added Sessions view (multi-turn prompt growth and KV cache trajectories), Request Inspector drawer (Read/Think/Answer waterfall), Cache root-cause view, side-by-side Compare view, and Reliability view with silent failure breakdown and browser-local alerts.

## Phase 3: v0.3 benchmarks, interop, and distribution (complete)

- [x] Standardized benchmarks (Phases A through C): `quick`, `standard`, `context-sweep`, and `agent-cache` suites, Best-Of leaderboards, `1200x630` PNG scorecards, Reddit/GitHub Markdown export, session capture, community JSON and `llama-bench` import, and CLI-only harness benchmarking.
- [x] OTLP/HTTP GenAI receiver (`/v1/traces` and `/v1/logs`, JSON and Protobuf with bounded gzip, metadata-only allowlist) for Claude Code OTel, LiteLLM, LangChain, PydanticAI, and OpenLLMetry.
- [x] MCP server (`ghnt mcp` stdio and loopback `POST /mcp` Streamable HTTP) with 8 tools, 4 resources, and 4 tuning prompts (read-only by default, opt-in `--allow-bench`).
- [x] Multi-upstream proxy routing (`[[proxy.routes]]` / `--proxy-route`, model wildcards, path prefixes, `/r/<route>/...`, `X-GHNT-Upstream`, `strip_prefix`, per-route API key headers, parallel aggregated `GET /v1/models`).
- [x] LAN hardening (Bearer token and HTTP Basic Auth with constant-time SHA-256, optional `--public-health`) and rootless user service installer (`ghnt service install|uninstall|status|print` for Linux `systemd --user` and macOS `launchd`).
- [x] Multi-channel release pipeline (`dist-workspace.toml`, `.github/workflows/release.yml`, glibc 2.28 Linux binaries via `cargo-zigbuild`, macOS arm64/x64, Windows x64, `scripts/install.sh`, `scripts/render-homebrew-formula.sh`, `cargo binstall`, glibc `Dockerfile`, and `maturin` wheel config).

## Phase 4: v0.4 benchmark depth, engine breadth, and interactive pricing (complete)

- [x] Structured benchmark metadata & operating envelope: auto-probed compute backend/driver, multi-GPU summed `vram_parts` & offload stats, summed `power_limit_w`, SM clock, PCIe throughput, asymmetric KV (`type_k`/`type_v`), batch/parallelism overrides, model footprint & derived `bpw`, and post-warmup metadata backfill.
- [x] Multi-stream `concurrency` suite (`c=1/2/4/8`) with wall-clock aggregate throughput, `log2` context scaling, redesigned `1200x630` stat card, and Rust/JS parity multi-run comparison Markdown (`BenchComparePanel` + `ghnt bench compare`).
- [x] Additional engine adapters (`koboldcpp`, `tabbyapi` / ExLlamaV2/V3, `ktransformers`, `ik_llama.cpp`) and authenticated `llama-server` probing (`api_key_env` / `api_key_file`).
- [x] Interactive web UI reference pricing (**Prices** modal, `/api/prices/*` endpoints, SQLite `model_price_overrides` with live catalog alias refresh) and `Hide noise` dashboard filter.

## Out of scope

- Storing prompt or response content: GHNT logs metadata only.
- Acting as a full billing or auth gateway: the built-in proxy is a telemetry tap and lightweight router for local and hybrid upstreams.
- Native desktop GUI frameworks (Slint, egui, Tauri, WASM canvas): browser access over SSH/LAN and static `file://` HTML exports require standard HTML/CSS/Canvas.
- Multi-host fleet federation before v1.0: GHNT focuses on single-node operation first.
