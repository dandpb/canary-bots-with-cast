# Build with deployment/brain as the context. See BUILD.md.
FROM rust:1.100.1-slim-bookworm@sha256:47145dcd375f5f2a29b245a79009b5a341c6001cf42e9bff5f5e5ab9f4abf16a AS dependencies
WORKDIR /build/v2
COPY v2/Cargo.toml v2/Cargo.lock ./
# Cache only dependencies. Remove the temporary target before compiling real sources.
RUN mkdir src && echo 'fn main() {}' > src/main.rs && \
    cargo build --release --locked -j 2 && \
    cargo clean --release --package brain-v2 && rm src/main.rs

FROM dependencies AS build
COPY v2/src ./src
COPY src/canary_brain/dashboard ../src/canary_brain/dashboard
COPY src/canary_brain/visual_capture.lua ../src/canary_brain/
RUN --network=none cargo build --frozen --release --bins -j 2 && \
    install -D target/release/brain-v2 /out/brain-v2 && \
    for file in src/bin/*.rs src/bin/*/main.rs; do \
        [ -f "$file" ] || continue; \
        case "$file" in \
            */main.rs) name=$(basename "$(dirname "$file")") ;; \
            *) name=$(basename "$file" .rs) ;; \
        esac; \
        install "target/release/$name" /out/ || exit 1; \
    done

FROM debian:bookworm-slim@sha256:8fc23199a66929a35c183c2592c022cd5a99f07fd512fc0e1b9cee4b7329fe2c AS runtime
RUN apt-get update && \
    apt-get install -y --no-install-recommends ca-certificates curl ffmpeg jq tzdata && \
    rm -rf /var/lib/apt/lists/*

FROM runtime AS pilot
COPY --from=build /out/ /usr/local/bin/
ARG SOURCE_REVISION=worktree
LABEL org.opencontainers.image.revision=$SOURCE_REVISION
ENTRYPOINT ["canary-brain", "serve", "--config", "/etc/canary-brain/worker.json"]
