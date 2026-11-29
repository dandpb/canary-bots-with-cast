# Docker Runtime Bootstrap & Test Data (`docker/data`)

## Overview
Provides the Canary startup entrypoint (`start.sh`), the Compose database hook (`init-test-accounts.sh`), and test account and character seed files.

## Interface
- `start.sh` reads `CANARY_DB_*`, `CANARY_SERVER_*`, the protocol ports, `CANARY_DATA_PACK`, and `CANARY_MAP_URL`. `CANARY_BOT_PLAYERS_ONLINE` overrides `botPlayersOnline` when set.
- `init-test-accounts.sh` is sourced by the official MariaDB entrypoint on a fresh Compose volume, after the schema and bot data. It imports the two SQL files when `CANARY_TEST_ACCOUNTS=true`.
- `[01-test_account.sql:accounts]` — Inserts test accounts `100` (`dawn`) and `101..115` (`test1..test15`) into `accounts`.
- `[02-test_account_players.sql:players]` — Inserts level 1, 8, and 500 test characters (`Rook Noob *`, `Sorcerer *`, `Druid *`, `Paladin *`, `Knight *`) for accounts `101..115` into `players`.

## Invariants
- `start.sh` waits for MariaDB to answer `SELECT 1` and keeps the password out of the logs and command-line arguments.
- When starting against a database without `server_config`, `start.sh` imports `schema.sql`, the bot data, and the optional test accounts. Compose imports these before Canary starts.

## Side Effects
- `start.sh` downloads the map via `curl` if the selected OTServBR Global map is missing. It backs up an existing Canary database at `/data/<database>.sql`.
- With `CANARY_SERVER_IP=auto`, `start.sh` queries `ifconfig.me` for the advertised address.
- The script writes the effective Lua settings, updates `/data/server/` if that directory exists, and executes `./canary`.

## Verification
- From the repository root, run `bash -n docker/data/start.sh` and `bash -n docker/data/init-test-accounts.sh`. See the [Docker guide](../DOCKER.md#validate-the-compose-file) for Compose validation.
