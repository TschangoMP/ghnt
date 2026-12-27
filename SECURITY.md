# Security policy

## Reporting a vulnerability

Do not open a public GitHub issue for security bugs. Report them privately through GitHub Private Vulnerability Reporting:

1. Open the Security tab on `TschangoMP/ghnt`.
2. Select "Report a vulnerability".
3. Include affected versions, reproduction steps, and impact.

We aim to acknowledge reports within 72 hours and share a fix timeline once triaged.

## Supported versions

| Version | Supported |
| :--- | :---: |
| `0.3.x` (latest) | Yes |
| `< 0.3.0` | No |

## Security model

GHNT is built for single-node local and homelab LLM setups:

- Prompts, completions, message bodies, and OTLP content attributes are dropped at parse time and never stored in SQLite, logs, or HTML exports.
- By default, the dashboard (`:8963`), proxy (`:8964`), `/mcp`, `/v1/{traces,logs}`, and benchmark mutation endpoints bind to loopback and reject non-loopback `Host` headers (DNS rebinding) and cross-site browser requests (`Origin` and `Sec-Fetch-Site`).
- When binding to a non-loopback interface (`--host 0.0.0.0`), enable authentication (`GHNT_AUTH_TOKEN`, `GHNT_BASIC_AUTH`, or `bearer_token_file`, checked with constant-time SHA-256) and terminate TLS with a reverse proxy such as Caddy, nginx, or Tailscale Serve. Benchmark mutations, `/mcp`, and OTLP remain disabled on non-loopback binds unless explicitly opted in.
- `ghnt bench harness` runs only from the CLI and is never exposed over HTTP or MCP.
- Official GitHub Release archives include `SHA256SUMS.txt` and SLSA build provenance attestations:
  ```bash
  gh attestation verify ghnt-*.tar.xz --repo TschangoMP/ghnt
  ```
