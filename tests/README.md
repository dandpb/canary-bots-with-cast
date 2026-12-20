# test suites and QA fixtures

## Overview

C++ unit and integration tests use GoogleTest. Canary also has standalone Lua
regressions, in-server Lua acceptance tests and isolated Python/Docker fixtures.

### Lua script tests

Standalone Lua tests live in `tests/lua/` and need no build, server or database. Run them
from the repository root, e.g. `luajit tests/lua/test_bot_startup.lua` (or `lua5.4 ...`).
`test_bot_startup.lua` drives the real `BotStartup` handler with a fake dispatcher, clock
and DB: one pending load at a time, slicing and backoff on slow loads and late timers,
recovery, retries, quest access before hibernation, online visibility, the final
loaded/planned/failed count, stratified selection and end-of-load scheduling.

## Interface

- `[CMakeLists.txt]` enables the `canary_ut` and `canary_it` targets with
  `CANARY_BUILD_TESTS=ON` and registers GoogleTest cases with CTest.
- `unit/` covers C++ components such as player storage and the bot brain protocol.
- `unit/properties/` holds the C++ property tests (executable `canary_props`).
  Each states an invariant that must hold for every input and drives it with a
  seeded generator that reaches the boundaries.
- `unit/invariants/` holds the machine-checked invariant catalog (executable
  `canary_invariants`). Every discovered case must pass. The four required
  dispatcher cases cover concurrent producers, slot reuse after a producer
  exits, queue ownership when a dispatcher address is reused, and unique
  event IDs across threads.
- `bench/` holds rerunnable benchmarks for hot paths (executable `canary_bench`).
  They print their numbers and never assert on time.
- [C++ integration tests](integration/README.md) cover the database and game
  systems using a dedicated test database.
- [Lua regressions](lua/README.md) cover startup, progression and persistence.
- `lua/property_*.lua` holds the Lua datapack property tests: standalone
  scripts, each asserting one invariant over the live datapacks (registries,
  shops, quests, spells, storage keys). A violation fails the script unless
  it is on the script's explicit allow-list, and an allow-listed violation
  that gets fixed fails too until the entry is removed. They run under
  LuaJIT through the fixture suite (`fixture/test_datapack_properties.py`,
  which needs `luajit` on `PATH`).
- `deployment/brain/tests/test_property_*.py` holds the property tests of
  the Python worker, built on the seeded generators in
  `deployment/brain/tests/property_generators.py`. Every assertion carries
  its seed, so a failure replays exactly. They are part of the brain suite.
- [Isolated QA fixtures](fixture/README.md) cover qualification, party scenarios
  and offline evidence processing.
- [contracts/](contracts/README.md) holds the golden wire fixtures. The Wheel
  payload pins the 15.25 client bytes; `brain-wire.jsonl` pairs the C++
  builders in `bot_brain_protocol.hpp` with the worker's `protocol.py`, so a
  field renamed in one of those builders or in `protocol.py` fails both the
  `cpp` job and the `python` job.

## Running tests

From the repository root, configure and build a test-enabled preset. The
following example uses Linux. See `cmake --list-presets=all` for your platform.

```sh
cmake --preset linux-debug
cmake --build --preset linux-debug
ctest --test-dir build/linux-debug/tests/unit --output-on-failure
```

With a disposable database configured as described in the
[integration guide](integration/README.md), run the integration tests or the
complete CTest suite.

```sh
ctest --test-dir build/linux-debug/tests/integration --output-on-failure
ctest --preset linux-debug --output-on-failure
```

On Windows, the release test preset can also be used when validating the same build style used by the Windows release test configuration:

```powershell
cmake --preset windows-release-enabled-tests
cmake --build --preset windows-release-enabled-tests
.\build\windows-release-enabled-tests\tests\unit\canary_ut.exe
.\build\windows-release-enabled-tests\tests\integration\canary_it.exe
```

### Integration test database

Integration tests use the database configured by `tests/test.env` unless `TEST_ENV_FILE` points to another env file. The default database is `canary_test`, which is intended to be disposable.

When `TEST_DB_ALLOW_RESET=1`, the integration test executable checks schema sentinel columns before connecting. If a sentinel differs from the expected `schema.sql` shape, it drops and recreates the test database, then imports `schema.sql` using the `mysql` client. This reset is only allowed for database names that look like test databases.

Set `TEST_DB_SCHEMA` if the test executable cannot find `schema.sql` through the CMake-provided default path.

Persistent databases are updated through numbered Lua migrations under `data-otservbr-global/migrations`; the test reset path is only for disposable integration databases.

#### Direct executable access

You can also run test executables directly if needed:

```bash
./build/linux-debug/tests/unit/canary_ut
./build/linux-debug/tests/integration/canary_it
./build/linux-debug/tests/unit/properties/canary_props
./build/linux-debug/tests/unit/invariants/canary_invariants
CANARY_BENCH_BATCH=1024 ./build/linux-debug/tests/bench/canary_bench
```

`CANARY_BENCH_BATCH` raises the requests per batch of a benchmark for a precise
run. Pin the executable to one core (`taskset -c N`) and compare the minimum and
median of several runs, never a single one.

Use `ctest --preset linux-debug -N` to list discovered tests after building.
`ctest -R` filters by test name. For a manual build configured with `cmake -B build`,
use `ctest --test-dir build --output-on-failure` after enabling and building tests.

## Adding C++ tests

Place the file under the corresponding component in `tests/unit/` or
`tests/integration/` and add it to that directory's `CMakeLists.txt`. Use
GoogleTest's `TEST` or `TEST_F`. For existing examples, see
[bot brain protocol tests](unit/players/bot_brain_protocol_test.cpp) and
[database transaction tests](integration/database_transaction_it.cpp).

### GoogleTest

Tests are written using GoogleTest. Add new unit test files under `tests/unit` and register them in the nearest `CMakeLists.txt` with `target_sources`.

Basic test example:

```cpp
TEST(FooTest, DoesBar) {
	EXPECT_TRUE(true);
}
```

## Quality checks

Run from the repository root on Linux or Ubuntu WSL. The quick check needs
Python 3.12, pytest from the [development lock](../deployment/brain/requirements-dev.lock),
Lua 5.1, LuaJIT and Docker Compose v2 for offline configuration validation.
The native and integration commands require a test-enabled build of this checkout.

| Command | Checks |
| --- | --- |
| `python3 tools/qa/check.py quick` | Standalone Lua tests, WSL release checks, rehearsal, guard and camera catalog. No game, E2E lab or database is started. |
| `python3 tools/qa/check.py native` | Unit tests including the [Wheel wire contract](contracts/README.md), properties and invariants. |
| `python3 tools/qa/check.py integration` | Entire `canary_it` suite against a fresh, in-memory MariaDB 11.4. |
| `python3 tools/qa/check.py all --build-dir build/linux-debug` | All three groups using the specified build tree. The default is `build/linux-release-enabled-tests`. |
| `python3 tools/qa/check_mutations.py` | Check that deliberate level and XP regressions are detected in temporary source copies. |
| `python3 tests/formal/market_contract.py` | [Model the Market's arithmetic](formal/README.md) using the comparison operators in the candidate C++. |

Build the native targets with a configured test preset. For example,
`cmake --build --preset linux-debug --target bot_engine canary_ut canary_props canary_invariants canary_it`.
The commands exercise the binaries in that directory. Rebuild after editing C++.
CI builds these targets in the same job as their execution.

The integration command needs local Docker and a MariaDB command-line client.
It allocates a loopback port, fresh credentials, a tmpfs database, and a private
Linux directory for mutable test fixtures. Only that database gets reset. The
runner ignores the operator's `tests/test.env` and `config.lua`, removes its
own container and checks removal even on test failure. Running the binary
directly uses the [manual database settings](#integration-test-database) instead.

## Continuous integration

[CI](../.github/workflows/ci.yml) runs on pull requests, merge groups, pushes
to `main` and manual dispatch. The stable **Canary quality** job requires all
three jobs below to succeed for the triggering revision.
The [branch ruleset](../.github/rulesets/main-quality.json) is a template
for GitHub. Checking in this file does not enable branch protection.

- `lua` runs 27 [standalone regressions](lua/README.md) under both Lua 5.1
  and LuaJIT, plus four suites that load datapacks written with LuaJIT syntax
  (the `\z` escape and `continue`) under LuaJIT only. Each script must execute
  assertions and print a completion
  message. A `tests/lua/` script that is in neither list nor in the documented
  exceptions in `tools/qa/check.py` fails the job.
- `python` installs `deployment/brain/requirements-dev.lock` plus the tracing
  extra, runs the brain suite from `deployment/brain` (including its property
  tests), the offline fixture
  suite with the Lua datapack property tests (the ARM64-only persistence
  contract is skipped on AMD64 runners, see
  [isolated QA fixtures](fixture/README.md)), `ruff check`,
  `ruff format --check` and strict `mypy`. The source-metadata and wire-contract
  probes require CMake, Ninja, a C++ compiler and nlohmann-json. The workflow
  installs the headers and the runners provide the other tools. This job also
  runs the WSL portion of the quick check, the Market arithmetic model and the
  production secondary-reflection block that [the standalone test](standalone/test_secondary_reflection.py)
  compiles from `src/game/game.cpp`.
- `cpp` builds `canary`, `bot_engine`, `canary_ut`, `canary_props`,
  `canary_invariants`, `canary_it` and `canary_bench` with the
  `linux-release-enabled-tests` preset on Ubuntu 22.04/GCC 13 (vcpkg binary
  cache + ccache). It runs the native and integration commands. The
  [invariant runner](../tools/qa/check_invariants.py) checks discovery against
  its required catalog, then verifies that the full discovered set ran once
  and passed. Missing, disabled, skipped, duplicate or failing cases block
  the job. Benchmark times are informational.

The [release mutation workflow](../.github/workflows/mutations.yml) runs separately
on Mondays at 06:23 UTC or by manual dispatch. The in-server Lua lifecycle
acceptance scenarios still require the [isolated game harness](lua/README.md).
