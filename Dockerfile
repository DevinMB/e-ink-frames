# Stage 1: Build hardened FrameHub Rust binary (zero external OpenSSL / SQLite runtime deps)
FROM rust:1-bookworm AS builder

WORKDIR /build
COPY server-rs/Cargo.toml server-rs/Cargo.lock ./
# Pre-build dependencies for fast incremental Docker layer caching
RUN mkdir -p src && echo "fn main() {}" > src/main.rs && touch src/lib.rs \
    && cargo build --release \
    && rm -rf src

COPY server-rs/src ./src
RUN touch src/main.rs src/lib.rs \
    && cargo build --release \
    && cargo test --release

# Stage 2: Minimal non-root runtime image (no Python, no pip, no compilers, no curl)
FROM debian:bookworm-slim

RUN apt-get update \
    && apt-get upgrade -y --no-install-recommends \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd -g 1000 appuser \
    && useradd -u 1000 -g 1000 -m -s /usr/sbin/nologin appuser

ARG COMMIT=dev
ENV DATA_DIR=/data \
    STATIC_DIR=/app/static \
    FIRMWARE_DIR=/app/firmware_dist \
    PORT=8088 \
    APP_COMMIT=${COMMIT}

WORKDIR /app

COPY --from=builder /build/target/release/framehub /app/framehub
COPY server/app/static /app/static
COPY server/app/firmware_dist /app/firmware_dist

RUN mkdir -p /data/media && chown -R 1000:1000 /app /data

USER 1000:1000

EXPOSE 8088

HEALTHCHECK --interval=15s --timeout=5s --start-period=5s --retries=3 \
    CMD ["/app/framehub", "--healthcheck"]

CMD ["/app/framehub"]
