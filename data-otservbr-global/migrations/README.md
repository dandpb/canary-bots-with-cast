# Global datapack database migrations

The server applies numbered `*.lua` files in numeric order and records their
last successful version in `server_config.db_version`. Each file defines
`onUpdateDatabase()` and should use `return db.query(...)` or assert each
required query. A script error or an explicit `false` blocks startup and the
next numbered migration.

This directory tracks upstream. Put shared fork changes under
[`data/migrations/`](../../data/migrations/README.md). For a real database, follow
the [upgrade guide](../../deployment/README.md#upgrade-an-existing-installation).
