#!/usr/bin/env bash
# Stage one revision alongside the existing WSL deployment, without starting services.
set -euo pipefail
cd -- "$(dirname -- "$0")"
target="${1:-$HOME/canary-bots-wsl/deployment/browser/otclient-1525}"
if [[ -e "$target" || -L "$target" ]]; then
    echo "Destination already exists. Use a new directory to stage an update." >&2
    exit 1
fi
revision="$(git rev-parse --verify HEAD)"
git diff --quiet HEAD -- .. || { echo "Commit the browser changes before staging." >&2; exit 1; }
files=(../runtime/local/otclient.{html,js,wasm,data})
for file in "${files[@]}"; do
    [[ -s "$file" && ! -L "$file" ]] || { echo "Missing local bundle file: $file" >&2; exit 1; }
done
grep -q 'Welcome to Canary' "${files[0]}" || { echo "Expected the local Play/Watch page." >&2; exit 1; }
grep -qF 'ws://127.0.0.1:18725/world' "${files[1]}" || { echo "Expected the local WebSocket endpoint." >&2; exit 1; }

mkdir -p -- "$(dirname -- "$target")"
mkdir -- "$target"
install -d -m 755 "$target/image" "$target/public"
install -m 644 image/Dockerfile image/.dockerignore ../{servidor.py,perfil.py,requirements.txt} "$target/image/"
install -m 644 "${files[@]}" "$target/public/"
install -m 644 compose.yaml start-otclient-web.ps1 "$target/"
cd -- "$target"
printf 'OTCLIENT_WEB_REVISION=%s\n' "$revision" > .env
printf '%s\n' "$revision" > REVISION
sha256sum public/* image/* image/.dockerignore compose.yaml start-otclient-web.ps1 .env REVISION > SHA256SUMS
docker compose config --quiet
printf 'Staged %s in %s\n' "$revision" "$PWD"
