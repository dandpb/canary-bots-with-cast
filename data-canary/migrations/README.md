# Canary datapack database migrations

This directory is reserved for numbered migrations specific to `data-canary`.
The server applies them using `server_config.db_version`. Shared fork
migrations, including durable store orders formerly in `64.lua`, run from
[`data/migrations/`](../../data/migrations/README.md) for both datapacks.
