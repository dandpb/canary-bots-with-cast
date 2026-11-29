# EGM drift report — 2026-11-29

Code reviewed at Canary `acef6df20` and OTClient `7a515bd5f`. The review used the Canary deployment and design guides, the OTClient build and asset guides, and the workspace instructions. The relative filesystem link scan covered 720 tracked Canary Markdown files and 24 tracked OTClient Markdown files. Behavioral findings below point to the owning code or configuration.

## Canary `README.md` and `deployment/README.md`

- The supported protocol is already 15.25 on `main`. The entry points still lead primarily to upstream OTClient and omit the fork release instructions that describe the patched desktop client. The deployment index lacks pointers to the current WSL operations paths for the Observatório and optional telemetry.
- The upgrade sequence links to generic compatibility SQL. The active engine writes `bot_state_persistence.saved_at`, so a database created before that column needs `database/bots/24_bot_state_persistence_saved_at.sql` before startup.

## Canary `deployment/wsl/README.md`

- The digest contract says any stopped or unhealthy service is RED. `ops-digest.py` skips Lens and ClickHouse when both are stopped and treats unhealthy optional telemetry as AMBER when one is still active. It considers a restart a warning only within the configured window when uptime is known.
- The setup command conflates a fresh 997-bot seed with the Compose fallback of 500. The entrypoint accepts `BOT_POPULATION_REFERENCE_BOTS` to retain specific pilots with a smaller population.
- `monitor.compose.yaml` has an installation-specific bind, replay filename and shared volume names. The instructions use `$HOME` without tying it to the configured bind path and service unit.
- `Dockerfile.release.arm64` pins a vcpkg revision that differs from the current manifest. Its source mounting and outputs differ from the validated AMD64 path.

## Canary `deployment/DEPLOYMENT_STATUS.md` and `deployment/browser/README.md`

- The historical VPS receipt describes the old fixed 35-second batch startup and calls its nine-case verification current. The current implementation yields after each load at an adaptive 100–1000 ms interval.
- The browser packager is a protocol-1500 profile, but its configuration pointer leads to desktop 1525 guidance without identifying that boundary.

## Canary `deployment/brain/README.md`, `deployment/brain/SETUP.pt-BR.md` and `deployment/brain/LENS.md`

- The main guide describes fixed pilots and human-led companions but omits the optional rotating pool, cohort percentage, fallback and model interval. `runtime.py` also excludes the pool from benchmark recording and supervision.
- Setup navigation lacks the Observatório and tracing profiles. Observatório reads the Brain snapshot and existing archives while the live control panel uses its own port. Lens and ClickHouse remain optional.

## Canary `deployment/brain/src/canary_brain/README.md` and `dashboard/README.md`

- The package and frontend maps omit `canary-monitor`, snapshot creation, trajectory storage, learning evidence and `/api/monitor` endpoints. The frontend map lists only the operator and replay assets.

## Canary `database/bots/README.md` and `tests/lua/README.md`

- The database guide omits the `saved_at` upgrade prerequisite. The Lua test guide omits `npc_delayed_say_test.lua`, which CI runs with Lua 5.1 and LuaJIT.

## Canary `deployment/client/README.md`

- The client guide describes applying the 4.2 patch by hand. The fork `main` already includes the OpenAL fallback and uses the WSL 1525 preset. The guide also needs to distinguish the upstream-style 8088 login from the WSL 8080 login.

## Canary `docs/design/bot-guia-de-thais.md`

- No drift detected. The route remains a playtest draft. The proposed `/party guia` integration is absent from the runtime and labelled as a proposal in the design.

## Canary `docs/design/fixture-persistence-witness.md`

- The frozen source citations predate the final-save retry flow in `Game::finishNormalShutdown` and `SaveManager::beginFinalSave`. The document needs a clear handoff to the current sources.

## Canary `docs/design/native-admission-stage.md` and `docs/design/native-admission-validation.md`

- The stage claims and test counts describe their pinned revisions. The current fixture and worker code has additional capture and qualification paths. The documents need a pointer that distinguishes current verification from the pinned evidence.

## Canary `docs/design/native-supervised-harness-interface.md`

- No drift detected in the pinned handoff. `Admission`, the durable `native_admission` record and the `telemetry_fence` validation remain in the current worker sources.

## OTClient `README.md`, `AGENTS.md` and `docs/building/windows-(cmake).md`

- The Windows clone command targets upstream. The fork's 1525 preset and OpenAL fallback have no README pointer or reproducible smoke steps for the default and unavailable-device cases.
- The executable check needs the exact CMake build directory and configuration when using a configured multi-configuration release test tree.

## Workspace `AGENTS.md` and `RELEASE_VALIDATION.md`

- The workspace guide points to deployed files and receipts but lacks an entry for a code-to-document drift review. The current receipt needs the source and change links once the fork branches are published.
