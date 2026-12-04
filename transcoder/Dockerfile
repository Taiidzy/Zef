# syntax=docker/dockerfile:1.7
# ---- Stage 1: build the standalone transcoder ----
FROM rust:1 AS builder
WORKDIR /app

COPY transcoder/Cargo.toml transcoder/Cargo.lock ./
COPY transcoder/src ./src
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/app/target,sharing=locked \
    cargo build --release --locked --bin zef-transcoder \
    && install -m0755 target/release/zef-transcoder /tmp/zef-transcoder

# ---- Stage 2: runtime with FFmpeg ----
FROM ubuntu:24.04
RUN apt-get update \
    && apt-get install -y --no-install-recommends ffmpeg ca-certificates \
    && rm -rf /var/lib/apt/lists/*

COPY --from=builder /tmp/zef-transcoder /usr/local/bin/zef-transcoder

ENV TRANSCODER_ADDR=0.0.0.0:4041 \
    TRANSCODER_WORK_DIR=/var/lib/zef-transcoder

VOLUME ["/var/lib/zef-transcoder"]
EXPOSE 4041
# The backend probes /healthz before creating a session; no in-image
# healthcheck tooling is required.
CMD ["zef-transcoder"]
