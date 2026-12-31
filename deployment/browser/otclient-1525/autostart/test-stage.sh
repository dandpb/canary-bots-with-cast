#!/usr/bin/env bash
# Rehearse packaging with tiny fixtures and no access to the live Compose stack.
set -euo pipefail
cd -- "$(dirname -- "$0")"
lab=$(mktemp -d)
trap 'rm -rf -- "$lab"' EXIT
mkdir "$lab/src"
unset GIT_WORK_TREE GIT_DIR GIT_INDEX_FILE
git -C "$(git rev-parse --show-toplevel)" archive HEAD:deployment/browser/otclient-1525 | tar -x -C "$lab/src"
cd "$lab/src"
test -f autostart/stage.sh
git init -q
git add .
git -c user.name=Test -c user.email=test@example.invalid commit -qm fixture
mkdir -p runtime/local
printf 'Welcome to Canary' > runtime/local/otclient.html
printf 'ws://127.0.0.1:18726/world' > runtime/local/otclient.js
printf 'wasm' > runtime/local/otclient.wasm
printf 'data' > runtime/local/otclient.data
printf 'excluded' > runtime/local/extra.json
if bash autostart/stage.sh "$lab/out"; then exit 1; fi
test ! -e "$lab/out"
printf 'ws://127.0.0.1:18725/world' > runtime/local/otclient.js
bash autostart/stage.sh "$lab/out"
if bash autostart/stage.sh "$lab/out"; then exit 1; fi
test ! -e "$lab/out/public/extra.json"
cd "$lab/out"
sha256sum -c SHA256SUMS
docker compose config --format json | python3 -c '
import sys, json
config = json.load(sys.stdin)
assert config["name"] == "canary-bots-wsl"
assert list(config["services"]) == ["otclient-web"]
web = config["services"]["otclient-web"]
assert web["restart"] == "unless-stopped" and web["read_only"]
assert len(web["ports"]) == 1
port = web["ports"][0]
assert port["host_ip"] == "127.0.0.1" and str(port["published"]) == "18725"
assert len(web["volumes"]) == 1 and web["volumes"][0]["read_only"]
assert config["networks"]["default"]["external"]
print("Compose isolation verified")
'
