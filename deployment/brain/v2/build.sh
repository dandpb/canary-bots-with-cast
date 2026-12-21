#!/usr/bin/env bash
# Print only the local image ID to stdout. Never tag or publish an image.
set -euo pipefail
cd "$(dirname "$0")/.."
iid=$(mktemp)
trap 'rm -f "$iid"' EXIT
build() {
    docker buildx build --load --platform linux/amd64 --iidfile "$iid" \
        --build-arg "SOURCE_REVISION=$revision" --file v2/Dockerfile "$1" >&2
}
case "${1:-}" in
    --worktree)
        revision=worktree
        build .
        ;;
    "")
        revision=$(git rev-parse --verify HEAD)
        git archive "$revision" v2/Dockerfile v2/Dockerfile.dockerignore \
            v2/Cargo.toml v2/Cargo.lock v2/src src/canary_brain/dashboard \
            src/canary_brain/visual_capture.lua | build -
        ;;
    *) echo 'Usage: build.sh [--worktree]' >&2; exit 2 ;;
esac
image=$(cat "$iid")
[[ $image =~ ^sha256:[a-f0-9]{64}$ ]]
[[ $(docker image inspect -f '{{index .Config.Labels "org.opencontainers.image.revision"}}' "$image") == "$revision" ]]
docker image inspect -f '{{.Id}}' "$image"
