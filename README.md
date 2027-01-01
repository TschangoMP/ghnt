<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/brand/logos/ghnt-wordmark.svg" />
    <source media="(prefers-color-scheme: light)" srcset="docs/brand/logos/ghnt-wordmark-light.svg" />
    <img alt="GHNT" src="docs/brand/logos/ghnt-wordmark.svg" width="240" />
  </picture>

  <p><strong>Observability and benchmarking dashboard for local and hybrid LLMs.</strong></p>
  <p>Tracks multi-GPU telemetry, token and cache usage, thinking vs. answer latency, coding-agent sessions, and standardized benchmarks in a single Rust binary.</p>

  <p>
    <a href="https://github.com/TschangoMP/ghnt/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/TschangoMP/ghnt/actions/workflows/ci.yml/badge.svg" /></a>
    <a href="LICENSE"><img alt="MIT License" src="https://img.shields.io/badge/license-MIT-389eff" /></a>
    <a href="https://tschangomp.github.io/ghnt/"><img alt="Demo" src="https://img.shields.io/badge/demo-live%20snapshot-1358be" /></a>
    <img alt="Platforms" src="https://img.shields.io/badge/platforms-Linux%20%7C%20macOS%20%7C%20Windows-243347" />
  </p>

  <p>
    <a href="#quickstart">Quickstart</a> |
    <a href="https://tschangomp.github.io/ghnt/">Live demo</a> |
    <a href="#views">Views</a> |
    <a href="#benchmarks">Benchmarks</a> |
    <a href="#architecture">Architecture</a> |
    <a href="#connecting-your-stack">Proxy, OTLP, and MCP</a>
  </p>

  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/overview-dark.png" />
    <source media="(prefers-color-scheme: light)" srcset="docs/assets/overview-light.png" />
    <img alt="GHNT Overview showing multi-GPU telemetry, active models, Read/Think/Answer throughput, and usage charts" src="docs/assets/overview-dark.png" width="100%" />
  </picture>
</div>

## Quickstart

You can open the [live demo snapshot](https://tschangomp.github.io/ghnt/) in a browser (exported with `ghnt export --demo`), or install the binary from GitHub:

```bash
# Linux (glibc 2.28+, preserves NVIDIA NVML dlopen) and macOS, SHA-256 verified
curl --proto '=https' --tlsv1.2 -LsSf \
  https://github.com/TschangoMP/ghnt/releases/latest/download/install.sh | sh

# Start a local demo with simulated GPU, agent, and benchmark data
ghnt demo
```

You can also install GHNT with Cargo or run the container image:

```bash
# Prebuilt binary via cargo-binstall from GitHub Releases
cargo binstall --git https://github.com/TschangoMP/ghnt ghnt

# Build from GitHub source (web assets are prebuilt inside the crate, so Node.js is not needed)
cargo install --git https://github.com/TschangoMP/ghnt ghnt

# Container image bound to loopback (pass -e GHNT_AUTH_TOKEN=... for LAN access)
docker run --rm -p 127.0.0.1:8963:8963 -v ghnt-data:/data ghcr.io/tschangomp/ghnt:latest
```

<details>
<summary>Other install methods (Windows .zip, SLSA verification, Homebrew formula, local source)</summary>

- Windows (x64) and manual archives: download `ghnt-x86_64-pc-windows-msvc.zip` (or `.tar.xz` on Linux and macOS) along with `SHA256SUMS.txt` from [GitHub Releases](https://github.com/TschangoMP/ghnt/releases).
- Verify SLSA build provenance with the GitHub CLI:
  ```bash
  gh attestation verify ghnt-x86_64-unknown-linux-gnu.tar.xz --repo TschangoMP/ghnt
  ```
- Homebrew formula: each release attaches a rendered `ghnt.rb` file with matching SHA-256 checksums on the [Releases](https://github.com/TschangoMP/ghnt/releases) page.
- Local clone: `git clone https://github.com/TschangoMP/ghnt && cd ghnt && cargo install --path crates/ghnt`
- Terminal UI and static HTML export:
  ```bash
  ghnt top --demo                          # ratatui TUI over SSH or tmux
  ghnt export --demo --out ghnt-demo.html  # single-file HTML that opens over file://
  ```

</details>

## Views

GHNT ships 8 web views, a `ratatui` terminal UI (`ghnt top`), a fast statusline (`ghnt statusline`), and single-file offline HTML exports (`ghnt export`) inside one binary.

| View | What it shows |
| :--- | :--- |
| Overview | Multi-GPU VRAM, temperature, and power gauges, active models and inference engines, live KV occupancy, rolling 5-minute burn, KPI sparklines, stacked usage charts, `Hide noise` toggle, and a models-by-harness matrix. |
| Trends | Stacked model and harness volume over time with period-over-period movers and sparklines. |
| Explore | Pivot builder (`metric by dimension [then subgroup]`) with interval rollups, top-N tailing, and CSV export. |
| Logs and Sessions | Searchable request log, volume histogram, multi-turn Sessions view showing per-turn prompt growth and KV cache drops, and a Request Inspector showing Read, Thinking, and Answer phases. |
| Cache | Prompt length vs. TTFT and decode scatter plot colored by cache hit rate, context-depth band table, and worst prefix-cache misses. |
| Compare | Side-by-side view of up to 3 `(model, engine)` stacks across Read/Think/Answer bars, scorecards, and decode-vs-context curves. |
| Benchmarks | Built-in `quick`, `standard`, `context-sweep`, `agent-cache`, and `concurrency` (`c=1/2/4/8`) suites, `log2` context scaling, Best-Of leaderboards, multi-run curve overlays, `ghnt_bench_v1` and `llama-bench` JSON import, and 1-click Reddit/comparison Markdown or `1200x630` PNG cards. |
| Reliability | HTTP errors and silent HTTP-200 failures (`finish=length`, disconnects, zero-output turns), plus browser-local thermal, cache, budget, and truncation alerts. |

<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/benchmarks-dark.png" />
    <source media="(prefers-color-scheme: light)" srcset="docs/assets/benchmarks-light.png" />
    <img alt="GHNT Benchmarks view comparing standardized decode curves across models and engines with Best-Of leaderboard" src="docs/assets/benchmarks-dark.png" width="100%" />
  </picture>
  <p><em>Benchmarks view with Best-Of leaderboard, multi-run decode/prefill/TTFT comparison curves, and JSON or <code>llama-bench</code> import.</em></p>
</div>

<details>
<summary>More screenshots: Request Inspector and Compare</summary>

<br />

<div align="center">
  <img alt="GHNT Request Inspector showing Read, Thinking, and Answer latency breakdown and cache hit rate" src="docs/assets/waterfall-dark.png" width="100%" />
  <p><em>Request Inspector showing Read, Thinking, and Answer timing (TTFT vs. first answer token), cache hit rate, and copyable session and trace IDs.</em></p>
  <br />
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/compare-dark.png" />
    <source media="(prefers-color-scheme: light)" srcset="docs/assets/compare-light.png" />
    <img alt="GHNT Compare view showing side-by-side Read/Thinking/Answer bars, scorecards, and decode speed by prompt length" src="docs/assets/compare-dark.png" width="100%" />
  </picture>
  <p><em>Compare view showing side-by-side <code>(model, engine)</code> latency breakdowns and decode speed across context lengths.</em></p>
</div>

</details>

## Benchmarks

Run reproducible local LLM benchmarks from the web UI or CLI, track hardware operating envelope (power cap, SM clock, PCIe), compute backend/driver, offload and VRAM breakdown, quantization, asymmetric KV cache (`type_k`/`type_v`), and model footprint (`params`/`bpw`), rank setups on the Best-Of leaderboard, compare against imported JSON or `llama-bench -o json` runs, and export single-run or multi-run comparison Markdown and `1200x630` PNG scorecards:

```bash
# Run a benchmark against a discovered or explicit local engine
ghnt bench run --suite quick --target ollama --markdown
ghnt bench run --suite standard --target http://127.0.0.1:8081 --quant MXFP4 --kv-quant fp8
ghnt bench run --suite context-sweep --max-depth 65536 --no-think
ghnt bench run --suite agent-cache
ghnt bench run --suite concurrency --n-batch 2048 --n-ubatch 512

# Rank local and imported runs, or export a multi-run Markdown comparison table
ghnt bench best --suite standard --metric tg_tps --include-imported
ghnt bench compare <run_id_1> <run_id_2>
ghnt bench import community-run.json            # accepts ghnt_bench_v1 JSON or llama-bench -o json

# Promote a real timed coding-agent session or run a CLI-only isolated harness benchmark
ghnt bench capture <session_key>
ghnt bench harness --cmd vibe --upstream http://127.0.0.1:8081 --dry-run
```

Optional run metadata flags (`--backend`, `--driver-version`, `--kv-quant-v`, `--split-mode`, `--tensor-parallel`, `--pipeline-parallel`, `--n-batch`, `--n-ubatch`) complement automatic hardware and runtime probing. Exported runs record how timing was collected (`engine native timing`, `proxy SSE timing`, `client SSE timing`, or `simulated demo run`) and strip local paths, hostnames, and private IPs before sharing.

## Architecture

<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/architecture-dark.svg" />
    <source media="(prefers-color-scheme: light)" srcset="docs/assets/architecture-light.svg" />
    <img alt="GHNT architecture: hybrid proxy, OTLP receiver, agent scanners, and multi-GPU probes feeding one Rust SQLite WAL binary and web, TUI, and MCP surfaces" src="docs/assets/architecture-dark.svg" width="100%" />
  </picture>
</div>

GHNT stores request metadata only. Prompt text, completions, message arrays, and OTLP log bodies are dropped at parse time and never written to SQLite, logs, or HTML exports.

On startup, GHNT checks for running Ollama, llama.cpp, vLLM/SGLang, LM Studio, mlx_lm.server, Basalt/Strata, KoboldCpp, and TabbyAPI (ExLlamaV2/V3) servers (with explicit config support for `ik_llama.cpp`, `ktransformers`, and bearer-authenticated `llama-server` routers) alongside NVIDIA NVML (`dlopen`), AMD `amdgpu` sysfs, and Apple Silicon probes. It ships bundled cloud reference rates with fuzzy quant and tag matching, and you can refresh catalogs or map custom model overrides from the CLI (`ghnt prices sync`) or interactively in the web UI (**Prices** modal, backed by SQLite).

## Connecting your stack

### Engine discovery and coding-agent logs

```bash
# Discover local engines and scan Claude Code, OpenCode, Codex CLI, and Mistral Vibe logs read-only
ghnt scan
ghnt serve --scan-agents

# Terminal summaries, statusline, pricing sync, and DB compaction
ghnt stats --range 7d
ghnt statusline --range 24h
ghnt prices sync
ghnt db compact --retention-days 90
```

### Transparent and multi-upstream proxy

The proxy forwards chunked request bodies without buffering large multimodal payloads while recording `ttft_ms`, `ttfa_ms` (first non-reasoning answer token), decode speed, and token and cache counts:

```bash
# Single local upstream (proxy on :8964/v1, dashboard on :8963)
ghnt serve \
  --upstream http://127.0.0.1:11434 \
  --proxy-port 8964 \
  --runtime ollama=http://127.0.0.1:11434

# Multi-upstream proxy (route local and cloud models on one port with aggregated /v1/models)
ghnt serve \
  --proxy-port 8964 \
  --proxy-route 'local@mistral-*,qwen*=http://127.0.0.1:8081' \
  --proxy-route 'anthropic@claude-*=https://api.anthropic.com' \
  --upstream http://127.0.0.1:11434
```

Use `[[proxy.routes]]` in [`ghnt.example.toml`](ghnt.example.toml) for `strip_prefix`, per-route `api_key_env`, custom `api_key_header = "x-api-key"`, and path routing. Clients can target a named route explicitly with `X-GHNT-Upstream: <route>` or `http://127.0.0.1:8964/r/<route>/v1`.

### OTLP/HTTP GenAI receiver (`/v1/traces` and `/v1/logs`)

While `ghnt serve` runs, point any OpenTelemetry GenAI exporter (JSON or Protobuf, plain or gzip) at GHNT. This works with Claude Code OTel, LiteLLM, LangChain, PydanticAI, and OpenLLMetry:

```bash
CLAUDE_CODE_ENABLE_TELEMETRY=1 \
OTEL_LOGS_EXPORTER=otlp \
OTEL_EXPORTER_OTLP_PROTOCOL=http/json \
OTEL_EXPORTER_OTLP_ENDPOINT=http://127.0.0.1:8963 \
claude
```

### MCP server (`ghnt mcp` and `POST /mcp`)

Claude Code, Cursor, OpenCode, or Codex can query live GPU/VRAM headroom, Read/Think/Answer latency waterfalls, prefix-cache misses, silent failures, and benchmarks over MCP. It runs read-only by default; pass `--allow-bench` or `--mcp-allow-bench` to enable benchmark execution.

```bash
ghnt mcp --print-config              # snippets for Claude Code, Cursor, OpenCode, Codex, and HTTP
ghnt mcp                             # stdio MCP server (read-only)
ghnt mcp --demo --allow-bench        # test against simulated telemetry
```

<details>
<summary>MCP tools, resources, and prompts</summary>

- Tools: `ghnt_live_status`, `ghnt_usage_summary`, `ghnt_diagnose_performance`, `ghnt_inspect_sessions`, `ghnt_query_requests`, `ghnt_compare_stacks`, `ghnt_bench_query`, and `ghnt_bench_action` (opt-in via `--allow-bench` or `--mcp-allow-bench`).
- Resources: `ghnt://live`, `ghnt://summary/24h`, `ghnt://diagnostics/24h`, `ghnt://bench/leaderboard`.
- Prompts: `diagnose-performance`, `compare-models`, `audit-session`, `tune-engine`.

</details>

## Configuration and deployment

<details>
<summary>LAN hardening and user-level background service (systemd / launchd)</summary>

```bash
# Protect a non-loopback bind with HTTP Basic Auth (browser) and Bearer token (API/OTLP/MCP/proxy)
GHNT_BASIC_AUTH="admin:changeme" \
GHNT_AUTH_TOKEN="$(openssl rand -hex 24)" \
ghnt serve --host 0.0.0.0 --public-health --allow-lan-otlp

# Read a Bearer token from a chmod-600 file
ghnt serve --host 0.0.0.0 --auth-token-file ~/.config/ghnt/token

# Install as a rootless user service (Linux systemd --user or macOS launchd LaunchAgent)
ghnt service install --scan-agents
ghnt service install --host 0.0.0.0 --env-file ~/.config/ghnt/ghnt.env --force
ghnt service status
ghnt service print --target launchd
ghnt service uninstall
```

When exposing GHNT on a LAN, put TLS in front of it with Caddy, nginx, or Tailscale Serve. On macOS `launchd`, set `[auth] bearer_token_file` in `ghnt.toml` (`chmod 600`) instead of `--env-file`.

</details>

<details>
<summary>Config file (ghnt.toml), attribution headers, and custom local icons</summary>

- Run `ghnt init` to generate `~/.config/ghnt/ghnt.toml` (see [`ghnt.example.toml`](ghnt.example.toml)).
- Harness attribution headers: `X-GHNT-Client`, `X-Client`, `X-Harness`, `X-OpenCode-Client` (falls back to `User-Agent`).
- Session grouping headers: `X-GHNT-Session`, `X-Session-Id`, `X-Conversation-Id`, or JSON body `prompt_cache_key`.
- Custom local icons (`~/.config/ghnt/icons/`): GHNT ships original geometric emblems under MIT. To use custom logos locally, drop `.svg`, `.png`, or `.webp` files (`<=64 KiB`; scripted SVGs are rejected) into `~/.config/ghnt/icons/{models,harnesses,engines}/`.

</details>

<details>
<summary>Development, testing, and builds</summary>

```bash
# Svelte 5 + uPlot web UI (writes into crates/ghnt/web-dist/ with lifecycle scripts disabled)
cd web
npm ci --ignore-scripts
npm rebuild esbuild
npm test
npm run build
cd ..

# Rust core (embeds crates/ghnt/web-dist/)
cargo fmt --all -- --check
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo package --list --allow-dirty -p ghnt
cargo build --release --workspace --locked
```

</details>

## License and docs

- Docs: [`ROADMAP.md`](ROADMAP.md), [`CHANGELOG.md`](CHANGELOG.md), [`docs/v0.2-contract.md`](docs/v0.2-contract.md)
- Project policies: [`SECURITY.md`](SECURITY.md), [`CONTRIBUTING.md`](CONTRIBUTING.md), [`CODE_OF_CONDUCT.md`](CODE_OF_CONDUCT.md)
- Third-party names (including OpenRouter, OpenAI, Anthropic, Claude, Mistral, NVIDIA, AMD, Apple, Google, Meta, Ollama, vLLM, and LM Studio) are trademarks of their respective owners and are used for compatibility and identification only. GHNT is an independent project. See [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md).
- Licensed under the MIT License. See [`LICENSE`](LICENSE).
