# syntax=docker/dockerfile:1.7
# ---- Stage 1: build the Rust backend ----
FROM rust:1 AS builder
WORKDIR /app

# The backend depends on the shared `zef-media` crate (probe + HLS pipeline)
# through a relative path (`../crates/zef-media`), so the build context keeps
# the repository layout: the package lives in /app/backend and the shared
# crate in /app/crates/zef-media.
COPY backend/Cargo.toml backend/Cargo.lock ./backend/
COPY backend/migrations ./backend/migrations
COPY crates/zef-media ./crates/zef-media

# Step 1 — Warm the dependency cache with a placeholder binary.
# BuildKit cache mounts persist registry, git and target artifacts across
# builds, so third-party crates (and zef-media) are compiled only once. The
# placeholder binary is only used to produce those cached artifacts; it must
# never reach the final image.
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/app/backend/target,sharing=locked \
    mkdir -p backend/src && printf 'fn main() {}\n' > backend/src/main.rs \
    && cd backend \
    && cargo build --release --locked --bin zef \
    # The placeholder has the same package name as the real application.
    # Ask Cargo to remove *all* artifacts for that package (fingerprints,
    # dep-info and incremental state included) while preserving every compiled
    # third-party dependency in the BuildKit target cache.
    && cargo clean --release -p zef

# Step 2 — Build the real backend from the actual sources.
# Cargo's package-scoped clean above forces this to compile backend/src rather
# than reuse the stub binary. Dependencies remain in the BuildKit cache.
COPY backend/src ./backend/src
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/app/backend/target,sharing=locked \
    cd backend \
    && cargo build --release --locked --bin zef \
    && install -m0755 target/release/zef /tmp/zef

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
