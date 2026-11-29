# Fork database migrations

These numbered migrations run once per database after the 15.25 baseline and
before any later official migrations. They advance `bot_schema_version`.

- `1.lua` repairs the schema and preserves existing wider text and online-time
  columns. It adds the foreign key for valid livestream rows.
- `2.lua` ensures the durable Game Store table exists and resets the legacy
  fork markers 62–64. It leaves later `db_version` values in place.
- `3.lua` records the regular coins debited from Game Store purchases that
  can use both balances, so refunds can restore each balance. Pending orders
  from earlier versions are refunded to the single balance they used.

SQL schema changes can persist before a failed migration completes. All steps
can be retried. Take a backup and test the upgrade with a restored database.
See the [database guide](../../database/bots/README.md#schema-and-migration-versions).
