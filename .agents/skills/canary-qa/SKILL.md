---
name: canary-qa
description: "Use when selecting offline Canary regression checks for Lua, datapacks, WSL tooling, the Brain worker or C++. Do not use for live service checks, database access or deployment."
---

# Validate a Canary change offline

Identify the behavior at risk from the requested change and its tests. Run the
matching checks below from the Canary root in Linux or Ubuntu WSL. See the
[test guide](../../../tests/README.md#quality-checks) for prerequisites.

| Changed behavior | Check |
| --- | --- |
| Lua startup, save, NPC, bank or store payments | `python3 tools/qa/check.py lua` |
| WSL release guards, rehearsal or camera catalog | `python3 tools/qa/check.py wsl` |
| Both groups or a general smoke test | `python3 tools/qa/check.py quick` |
| Copilot hooks and the general smoke test | `npm test` |
| Thais geometry and navigation | `npm run test:voxel` after the [explorer setup](../../../deployment/web/voxel-explorer/README.md) |
| Datapack invariants | `python3 -m pytest -q tests/fixture/test_datapack_properties.py` |
| Brain worker | `(cd deployment/brain && python3 -m pytest -q tests)` using the worker environment from [CI](../../../.github/workflows/ci.yml) |
| Market price or balance arithmetic | `python3 tests/formal/market_contract.py` with the [solver dependencies](../../../tests/formal/README.md) |
| C++ units, properties or invariants | `python3 tools/qa/check.py native --build-dir <build-directory>` only with test binaries built from the current changes |

Check that the selected suite exercises the affected path. For example, a
store catalog change also needs the relevant [delivery tests](../../../tests/lua/README.md).
Some Lua lifecycle scripts only return a function when run standalone.
Report these as requiring the isolated game harness.

Leave running services untouched. Skip checks that start or connect to a
game server or database. If a rebuild is needed, follow the
[local build guide](../../../docs/building/local-validation.md) for authorized builds.
Report commands, actual test or assertion counts, failures and remaining gaps.
Identify the first failing case or missing prerequisite so the check can be repeated.
