# Canary release validation

[The compatibility file](compatibility.json) pins the desktop client commit and
map digest. It records the two deployment profiles and their login endpoints.
`manifest.py` reads the server protocol and both database versions from the
source tree. With a build and map, it checks the engine revision and matching
ABI tag, then records SHA-256 digests of the server and engine.

The [CI workflow](../../.github/workflows/ci.yml) builds `canary_it` and runs
it against a disposable MariaDB. It packages the same server and engine into
the Compose test image and uploads the resulting release manifest, logs, and
validation results. The Compose tests use fresh volumes and a separate restore
of the 15.00 database schema at the legacy migration marker 64. Both check the
ordinary HTTP login, the native game handshake, HTTP cast discovery, the ten
bot names in MariaDB, the hot reload, and the checkpoint across a normal
stop and restart. In-game movement and cast rendering require an OTClient.

For local validation, build the [bots Compose image](../README.md#local-docker-stack).
Use Docker Compose 2.24.4 or later and Python 3.11 or later. The upgrade
scenario also needs Lua 5.1 and the pinned legacy commit in the Git object
store. Run from the repository root with a copy of the manifest's map.

```sh
python3 deployment/release-validation/validate_stack.py --scenario fresh \
  --image canary-bots:local --map /path/to/otservbr.otbm --output /tmp/canary-qa
python3 deployment/release-validation/validate_stack.py --scenario upgrade \
  --image canary-bots:local --map /path/to/otservbr.otbm --output /tmp/canary-qa
```

The test uses disposable data and publishes only on loopback. Keep ports
18080, 18088, and 17172 free. For the upgrade, the pinned commit is
`de1d06f4bef0e65982cd8e49f0127ad3bc743c22`. The script uses a new Compose
project for every run and removes that project's test volumes when finished.

## Load comparison

Run the workflow manually with `run_load` selected or push a release QA
branch named `qa/release-*`. To compare performance locally:

```sh
python3 deployment/release-validation/validate_stack.py --scenario load \
  --image canary-bots:local --map /path/to/otservbr.otbm --output /tmp/canary-load
```

The default stages are 10, 50, and 500 bots. Override the stages with
`--populations` and the length of the observation window with `--seconds`.
Each stage has a fresh database and records native tick histograms, awake
and hibernating bots, login response time, reload command round trip, and
save time. Compare the tick and latency percentiles on the same hardware.
The HTTP latency measures the login service.

For player latency, run the [OTClient harness](../../tools/bottest/README.md)
against the test stack on the same host and pass `--client-trace` with the
harness's live `cli-p1.ndjson` file. Use protocol 1525, `@test1` and Rook Noob 1.
Connect via `http://127.0.0.1:18088/login` and play through each observation
window. The script waits for the player at each stage and measures the
OTClient's reported ping separately. It also waits for logout before the
save and restart. The generated JSON reports a null in-game ping when no
client trace is supplied.
