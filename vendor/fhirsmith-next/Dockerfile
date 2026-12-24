# syntax=docker/dockerfile:1

# --- Builder stage ------------------------------------------------------------
# Rust 2024 edition with system SQLite >= 3.38 (Debian Bookworm ships 3.40.1)
# and .cargo/config.toml jemalloc tuning.
FROM rust:1-bookworm AS builder

RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        libsqlite3-dev \
        pkg-config \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /build

# Copy workspace manifests, lockfile, and jemalloc Cargo config first.
COPY Cargo.toml Cargo.lock ./
COPY .cargo ./.cargo
COPY crates ./crates
COPY data ./data
COPY src ./src

# Build both the server binary and the tx-import edition/sync CLI in release mode.
RUN cargo build --release --locked \
        -p fhirsmith-next --bin fhirsmith-next \
        -p tx-import --bin tx-import \
    && strip target/release/fhirsmith-next target/release/tx-import

# --- Runtime stage ------------------------------------------------------------
FROM debian:bookworm-slim AS runtime

RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        ca-certificates \
        curl \
        libsqlite3-0 \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd --system --gid 10001 fhirsmith \
    && useradd --system --uid 10001 --gid fhirsmith \
        --home-dir /var/lib/fhirsmith --shell /usr/sbin/nologin fhirsmith \
    && mkdir -p /etc/fhirsmith /var/lib/fhirsmith /usr/share/fhirsmith \
    && chown -R fhirsmith:fhirsmith /var/lib/fhirsmith

COPY --from=builder /build/target/release/fhirsmith-next /usr/local/bin/fhirsmith-next
COPY --from=builder /build/target/release/tx-import /usr/local/bin/tx-import

# Minimal default manifest so the image boots and passes /healthz out of the box;
# production deployments mount their own /etc/fhirsmith/manifest.json read-only.
RUN printf '{\n  "listen": "0.0.0.0:19730",\n  "session_db": "/var/lib/fhirsmith/sessions.sqlite",\n  "resources": []\n}\n' \
        > /etc/fhirsmith/manifest.json \
    && chmod 0644 /etc/fhirsmith/manifest.json

ENV FHIRSMITH_HEALTH_URL=http://127.0.0.1:19730/healthz

USER fhirsmith:fhirsmith
WORKDIR /var/lib/fhirsmith

EXPOSE 19730
STOPSIGNAL SIGTERM

HEALTHCHECK --interval=30s --timeout=5s --start-period=15s --retries=3 \
    CMD curl -fsS "${FHIRSMITH_HEALTH_URL}" || exit 1

ENTRYPOINT ["/usr/local/bin/fhirsmith-next"]
CMD ["--manifest", "/etc/fhirsmith/manifest.json"]
