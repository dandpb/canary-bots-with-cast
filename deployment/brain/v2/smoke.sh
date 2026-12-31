#!/usr/bin/env bash
# Isolated, disposable smoke of the exact local image. No host mounts or ports.
set -euo pipefail
if [[ $# != 1 || ! $1 =~ ^sha256:[a-f0-9]{64}$ ]]; then
    echo 'Usage: smoke.sh sha256:<full local image ID>' >&2
    exit 2
fi
label=canary.qa.brain-smoke=$(cat /proc/sys/kernel/random/uuid)
trap 'remaining=$(docker ps -a -q --filter "label=$label") && [[ -z $remaining ]] || {
    echo "Check smoke cleanup for $label" >&2
    exit 1
}' EXIT
docker run -i --rm --pull never --network none --read-only --cap-drop ALL \
    --security-opt no-new-privileges --label "$label" --tmpfs /tmp:size=96m,mode=0700 \
    --entrypoint timeout "$1" -k 5 75 bash -seuo pipefail <<'SMOKE'
umask 077
cd /tmp
command -v canary-observe >/dev/null
mkdir state snapshot ipc
cat >worker.json <<'JSON'
{"provider":"fake","mode":"shadow","bots":[65001],"socket_directory":"/tmp/ipc",
 "state_file":"/tmp/state/state.sqlite3","budget_file":"/tmp/state/ledger.sqlite3",
 "operator_host":"127.0.0.1","operator_port":18091}
JSON
cat >sources.json <<'JSON'
{"version":1,"state_file":"state.sqlite3","budget_file":"ledger.sqlite3"}
JSON
state=/tmp/state/state.sqlite3
ledger=/tmp/state/ledger.sqlite3
snapshot=/tmp/snapshot/state.sqlite3
charges=/tmp/snapshot/ledger.sqlite3
replay=/tmp/state/replay-qa.sqlite3
canary-brain checkpoint --state "$ledger" --name before
cost=(record-cost --state "$ledger" --month "$(TZ=America/Sao_Paulo date +%Y-%m)" --id synthetic --nanousd 1)
canary-brain "${cost[@]}"
if canary-brain "${cost[@]}" 2>/dev/null; then
    echo 'Duplicate historical charge accepted' >&2
    exit 1
fi
canary-brain rollback --state "$ledger" --name before
canary-brain status --state "$ledger" | jq -e '.budget_nanousd.spent == 1' >/dev/null
brain-campaign demo --recording "$replay"
ffmpeg -nostdin -loglevel error -f lavfi -i color=size=64x64 -frames:v 1 -c:v libx264 test.mp4
test -s test.mp4
get() { curl --max-time 8 -fsS "http://127.0.0.1:$1$2"; }
wait_http() {
    for i in {1..50}; do
        kill -0 "$1"
        if get "$2" "$3" >/dev/null 2>&1; then return; fi
        sleep .1
    done
    echo "Dashboard unavailable on $2" >&2
    exit 1
}
canary-brain serve --config /tmp/worker.json &
worker=$!
wait_http "$worker" 18091 /
test -S ipc/worker.sock
get 18091 /api/state | jq -e '.token | length > 0' >/dev/null
# Simulate a host restart where the monitor wins the race with its publisher.
test ! -e "$snapshot"
canary-monitor --host 127.0.0.1 --port 18092 --state "$snapshot" --ledger "$charges" \
    --snapshot-max-age 30 --history /tmp/history.sqlite3 --replay "$replay" \
    --supervision-url http://127.0.0.1:18091/ &
monitor=$!
sleep .4
kill -0 "$monitor"
canary-monitor snapshot "$state" "$snapshot" --sources /tmp/sources.json --ledger "$charges" &
publisher=$!
for i in {1..100}; do
    kill -0 "$publisher"
    if [[ -s $snapshot && -s $charges ]]; then break; fi
    sleep .1
done
test -s "$snapshot"
test -s "$charges"
wait_http "$monitor" 18092 /monitor
get 18092 /api/monitor/live >/dev/null
get 18092 /api/monitor | jq -e '.data | has("configuration") and .usage.available == true' >/dev/null
get 18092 /api/replays | jq -e '.data | length > 0' >/dev/null
status() { curl --max-time 4 -sS -o /dev/null -w '%{http_code}' -X "$1" "http://127.0.0.1:18092$2"; }
[[ $(status GET /api/state) == 404 && $(status POST /api/command) == 405 ]]
kill "$monitor" "$publisher" "$worker"
wait "$worker"
test ! -e ipc/worker.sock
echo 'Rust Brain image smoke passed'
SMOKE
