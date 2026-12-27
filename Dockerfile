# syntax=docker/dockerfile:1.7

# Stage 1: Clean reproducible Svelte 5 + uPlot web asset build (lifecycle scripts disabled)
FROM --platform=$BUILDPLATFORM node:22-slim@sha256:c88745c2d38bc82ba20d2bdfdb18423b1d2b8968dbcfc6dbae140044ed14b31e AS web-builder
WORKDIR /src/web
COPY web/package.json web/package-lock.json web/.npmrc ./
RUN npm ci --ignore-scripts --no-audit --no-fund && npm rebuild esbuild
COPY web/ ./
RUN rm -rf /src/crates/ghnt/web-dist && npm run build

# Stage 2: Build single Rust binary (glibc dynamic linking preserves NVML dlopen)
FROM rust:1-bookworm@sha256:ee8a3230f0354f37138a93947f3e75893448215e160623e125340aa2da114b1d AS rust-builder
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY README.md LICENSE THIRD_PARTY_NOTICES.md ./
RUN rm -rf /src/crates/ghnt/web-dist
COPY --from=web-builder /src/crates/ghnt/web-dist ./crates/ghnt/web-dist
RUN cargo build --release --workspace --locked

# Stage 3: Minimal glibc runtime image (~30 MiB compressed, NVIDIA Container Toolkit compatible)
FROM debian:bookworm-slim@sha256:8fc23199a66929a35c183c2592c022cd5a99f07fd512fc0e1b9cee4b7329fe2c AS runtime
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 --create-home --home-dir /data ghnt \
    && mkdir -p /data /config \
    && chown -R ghnt:ghnt /data /config

COPY --from=rust-builder /src/target/release/ghnt /usr/local/bin/ghnt
COPY LICENSE THIRD_PARTY_NOTICES.md /usr/share/doc/ghnt/

USER ghnt
WORKDIR /data

ENV GHNT_DB=/data/ghnt.db \
    GHNT_CONFIG=/config/ghnt.toml \
    GHNT_HOST=0.0.0.0 \
    GHNT_PORT=8963

EXPOSE 8963 8964
VOLUME ["/data", "/config"]

HEALTHCHECK --interval=30s --timeout=5s --start-period=5s --retries=3 \
    CMD ["ghnt", "db", "stats", "--json"]

ENTRYPOINT ["ghnt"]
CMD ["serve", "--host", "0.0.0.0"]
