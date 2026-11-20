# syntax=docker/dockerfile:1.7
# ---- Stage 1: build the Rust backend ----
FROM rust:1 AS builder
WORKDIR /app

# Keep dependency compilation separate from application sources. BuildKit
# mounts persist registry, git and target artefacts across image builds.
COPY backend/Cargo.toml backend/Cargo.lock ./
COPY backend/migrations ./migrations
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/app/target \
    mkdir -p src && printf 'fn main() {}\n' > src/main.rs \
    && cargo build --release --locked
COPY backend/src ./src
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/app/target \
    cargo build --release --locked \
    && cp target/release/zef /tmp/zef

# ---- Stage 2: runtime image ----
FROM ubuntu:24.04
RUN apt-get update \
    && apt-get install -y --no-install-recommends ffmpeg ca-certificates \
    && rm -rf /var/lib/apt/lists/*

COPY --from=builder /tmp/zef /usr/local/bin/zef

ENV ZEF_ADDR=0.0.0.0:4040 \
    DATA_DIR=/app/data

VOLUME ["/app/data"]
EXPOSE 4040
CMD ["zef"]
