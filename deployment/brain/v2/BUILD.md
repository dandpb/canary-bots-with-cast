# Rust Brain pilot image

This is a Linux AMD64 candidate for the [isolated release pilot](../../wsl/release-pilot.md).
The worker, snapshot publisher and dashboard use one image. The base WSL
Compose files still launch Python. The optional overrides below are separate
from the pilot and require an authorized release.

## Build and check

Use a Linux checkout, Bash, Git and Docker Buildx with a local Linux daemon.
The build needs access to Docker Hub, Debian packages and crates.io. The two
base images are pinned by digest, the compiler is Rust 1.100.1 and Cargo uses
the checked-in lockfile. Debian updates can change the image ID between builds.
Keep the exact tested ID for subsequent rehearsals.

From the repository root run

```bash
image=$(deployment/brain/v2/build.sh) &&
deployment/brain/v2/smoke.sh "$image"
```

From `deployment/brain` the equivalent commands are

```bash
image=$(v2/build.sh) && v2/smoke.sh "$image"
```

The default build archives the required sources from HEAD, labels the image
with that commit and prints its full local ID. It ignores uncommitted changes.
For development only, pass `--worktree` to build the current files with the
revision label `worktree`. The build context is `deployment/brain`. Rust embeds
the sibling dashboard files and visual capture Lua script at compile time.
Building from `v2` alone will miss them. The image contains all Rust binaries,
bundled SQLite, rustls-based HTTP clients and FFmpeg for exports.

The smoke runs with a read-only root, private tmpfs, no network beyond its
own loopback and no mounted host files. It records a synthetic ledger entry,
checks duplicate rejection and rollback, creates a demo recording, encodes a
test frame and starts a fake worker in shadow mode. It checks the Unix socket,
operator console, separate state and budget snapshots, dashboard, replay list
and rejection of commands on the monitor. The container is removed on exit.
This test cannot measure model quality, prove native gameplay or validate
the compatibility of an existing database.

## Service mapping

Use the same full local image ID for `brain`, `monitor-snapshot` and `monitor`
in the private candidate images file. Keep the game, web and database IDs fixed
for a Brain-only comparison. The pilot uses these entry points.

| Role | Command | Pilot inputs |
| --- | --- | --- |
| brain | `canary-brain serve --config /etc/canary-brain/worker.json` (image default) | Private generated config, socket directory and writable Brain state. The fake provider needs no credentials. |
| monitor-snapshot | `canary-monitor snapshot SOURCE TARGET --sources MANIFEST --ledger LEDGER` | Private state volume with WAL access, read-only source mapping, separate writable snapshot tmpfs and no network. |
| monitor | `canary-monitor --host 0.0.0.0 --port 18092 --state STATE --ledger LEDGER …` | Read-only copies, demo replay, public config, game sources and writable path history. See the full argument list in [release_pilot.py](../../wsl/release_pilot.py). |

The pilot exposes supervision and monitoring on host loopback ports 18091
and 18092. It sets `CANARY_OPERATOR_REPLAY_PORT=18092`. The corresponding
WSL service ports are 8091 and 8092. Keep those bindings local. An image-only
substitution in the production manifests would leave Python entry points
and health checks in place. Any future rollout needs separate validation
of the gateway grant mount, private credentials, active provider routes,
native protocol, monitor data freshness and service health checks.

## Rehearse the switch and rollback

Follow the [release guide](../../wsl/release-pilot.md) to create a private
lab, restore a sanitized disposable database and start the known Python
configuration. Use the `pilot` shell function and image files from that guide.
The following example assumes both revisions support separate state and
ledger files. Preserve the original `--baseline` option on rollback if that
option was used for the older stack.

```bash
pilot stop
pilot prepare --images "$NEW_IMAGES" --rust-brain
pilot up
pilot status
python3 deployment/wsl/smoke.py --pilot-ports 18080 17171 17172 17173
```

Verify the actual role IDs, worker heartbeat, native actions and receipts,
snapshot freshness and balances, saved position, XP and level. Repeat after
a restart. Save the private evidence. Switch back with the same QA volumes.

```bash
pilot stop
pilot prepare --images "$OLD_IMAGES"
pilot up
pilot status
python3 deployment/wsl/smoke.py --pilot-ports 18080 17171 17172 17173
```

Compare the same signals, including outstanding reservations across months
and the ability of the earlier worker to reopen the state. A policy checkpoint
only restores learned preferences. Never replay an older ledger over newer
requests. If a save fails, preserve the lab for diagnosis. Otherwise finish
with `pilot clean` and check containers, networks and volumes by the exact
pilot label. No game or provider is required to build or smoke the image.

## Opt-in WSL Compose overlays

Keep the worker and monitor Compose invocations separate. In the worker file
Compose owns the network and Brain state volume. The monitor file attaches to
those resources as external dependencies. Mixing the two base files changes
that contract. The Python manifests and their normal build targets stay in
place for rollback.

For an authorized release, first verify the exact local image tested on the
pilot against the integrated source revision. Use a clean checkout of the
approved remote main revision. The checks below read local metadata only.

```bash
unset CANARY_RUST_BRAIN_IMAGE
[[ $image =~ ^sha256:[a-f0-9]{64}$ ]] &&
[[ $(docker image inspect -f '{{.Id}}' "$image") == "$image" ]] &&
[[ $(docker image inspect -f '{{index .Config.Labels "org.opencontainers.image.revision"}}' "$image") == "$(git rev-parse HEAD)" ]] &&
export CANARY_RUST_BRAIN_IMAGE="$image"
```

Stop on any failed check. Both overlays require the same variable, disable
builds and set the pull policy to never. Use Compose with support for
`!reset`. Append the appropriate override **last** after each service's
verified configuration files. The examples below validate the repository
defaults from `deployment/wsl` with the deployment's private environment.
They do not start services or print resolved credentials.

```bash
docker compose --profile ai -f compose.yaml -f brain-rust.compose.yaml config --quiet
docker compose -f monitor.compose.yaml -f monitor-rust.compose.yaml config --quiet
```

* [Worker](../../wsl/brain-rust.compose.yaml) retains the socket, state, grant
  and credential mounts. It checks the Unix socket and calls the operator
  state endpoint on port 8091 to exercise the worker loop. The response is
  discarded. Allow 90 seconds for in-flight requests and orderly shutdown.
* [Monitor and snapshots](../../wsl/monitor-rust.compose.yaml) retain the
  original arguments, read-only mounts and health intervals. The publisher
  must produce a state snapshot less than 30 seconds old. The monitor on
  port 8092 must report available usage from the configured budget source.

Before switching, save the original Compose file lists and exact IDs for
all three roles. Confirm the installed autostart and digest tools support
both runtimes. Stop all Brain writers before making a verified private
backup of state, ledger and any separate recordings. With WAL active,
use the SQLite backup API for each file. Copying only the main file can
lose recently committed data. Keep a single active worker on the socket
and preserve the canonical ledger and outstanding liabilities.

Follow the release procedure for a scoped recreation with
`--no-deps --no-build --pull never`. Check each actual image ID and health
in order, starting with the worker, then the snapshot publisher, then the
monitor. Check the native heartbeat, observations, persisted XP and ledger
balances independently. To reverse, restore the previous Compose file lists
without the Rust overrides and use the earlier verified IDs. Retain current
state and ledger data. Stop and investigate any compatibility or balance
failure before allowing further provider calls.
