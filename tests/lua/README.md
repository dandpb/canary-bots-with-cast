# Lua Regression Tests (`tests/lua`)

## Overview
Provides standalone Lua/LuaJIT tests for bot startup pacing and global saves, plus in-server tests for progression, combat and persistence.

## Interface
- `[bot_startup_test.lua]` / `[test_bot_startup.lua]` — Exercises the real `BotStartup` handler (`data/scripts/globalevents/bot_manager.lua`) against a mock dispatcher and DB, verifying 997-bot loading, adaptive `100..1000 ms` backoff/recovery, 3-attempt retries, 50-bot visibility batches, and finalization scheduling.
- `[bot_house_reclaim_test.lua]` / `[global_server_save_test.lua]` — Standalone regressions for house reclaim and server save hooks.
- `[bot_loadout_test.lua]` / `[bot_persistence_no_xp_test.lua]` / `[bot_population_persistence_test.lua]` / `[bot_progression_test.lua]` / `[bot_progression_combat_test.lua]` / `[bot_progression_lifecycle_test.lua]` — In-server tests for bot progression, combat, and persistence. Five scripts return the function that runs the assertions, so a standalone invocation only checks that they load. The no-XP persistence check requires the lifecycle harness.
- `npc_delayed_say_test.lua` exercises a queued private NPC reply for a connected player and a player who logged out. CI runs this with Lua 5.1 and LuaJIT.
- `property_*.lua` — property tests over the live datapacks (`data/`, `data-otservbr-global/`, `data-canary/`): each script asserts one invariant over the real registries, shops, quests, spells or storage keys and exits non-zero on a violation that is not on its explicit allow-list. They run under LuaJIT only, from the repository root, and CI runs them through the fixture suite (`tests/fixture/test_datapack_properties.py`).
- GameStore, Bank, Taskboard & NPC standalone regressions: `bank_transfer_outcome_test.lua`, `gamestore_coin_payment_test.lua`, `gamestore_configured_purchase_test.lua`, `gamestore_fulfillment_test.lua`, `gamestore_order_test.lua`, `gamestore_purchase_routing_test.lua`, `gamestore_transfer_test.lua`, `hireling_persistence_test.lua`, `test_advance_save_debounce.lua`, `test_bank_command_amounts.lua`, `test_encounter_auto_advance.lua`, `test_gamestore_bootstrap.lua`, `test_gamestore_consumable_deliveries.lua`, `test_gamestore_cosmetic_deliveries.lua`, `test_gamestore_furniture_deliveries.lua`, `test_gamestore_taskboard_expansion.lua`, `test_npc_messaging.lua`, `test_primal_pod_position.lua`, `test_soul_war_hatred_targets.lua`, `test_starter_spell_identities.lua`, `test_table_serialization.lua`, `test_taskboard_module.lua`, `test_taskboard_store_summary_wire.lua`, and `test_wyrdin_keywords.lua`. CI runs every standalone regression under `tests/lua/` through `python3 tools/qa/check.py lua`; a script missing from its per-interpreter lists and documented exceptions fails the job.
- `bench_table_serialization.lua` — timing benchmark for `table.unserialize()` against the old `loadstring()` baseline. It has no assertions, so it never runs as a CI gate; run it explicitly.
- `test_auto_loot_command.lua` — the `!autoloot` talk action against a stubbed config and player: each setting stores its feature value, and the confirmation names the `autoLootMinRarity` floor (clamped to 0..4).
- Acceptance notes & evidence: [`README.bot-progression.md`](./README.bot-progression.md), [`LIFECYCLE_ACCEPTANCE.md`](./LIFECYCLE_ACCEPTANCE.md), [`INTEGRATION_UPDATE_2026-11-05.md`](./INTEGRATION_UPDATE_2026-11-05.md), [`RELOAD_PROGRESS_ACCEPTANCE.md`](./RELOAD_PROGRESS_ACCEPTANCE.md), [`RELOAD_QUEST_ACCEPTANCE.md`](./RELOAD_QUEST_ACCEPTANCE.md), [evidence JSONs](../../docs/reviews/lua-acceptance/).

## Invariants
- The standalone tests use fake game services and run from the repository root with Lua or LuaJIT. The progression and persistence scripts use Canary's Lua runtime, including native `Player` objects.
- The property tests read the datapacks and never modify them. A real violation is listed by name in the test that found it, with the invariant it breaks; it fails the test once the datapack is fixed and the entry is still there.

## Side Effects
- The standalone tests exercise in-memory stubs. The in-server suites exercise player and database state in an isolated QA fixture.

## Verification

```sh
luajit tests/lua/bot_startup_test.lua
luajit tests/lua/global_server_save_test.lua
luajit tests/lua/npc_delayed_say_test.lua
luajit tools/bot_brain/test_startup_batches.lua
luajit tools/bot_brain/test_reload_failures.lua
luajit tests/lua/property_loot_tables.lua
python -m pytest tests/fixture/test_datapack_properties.py -q
```

Use [the progression guide](README.bot-progression.md) for the in-server suites.
`bot_persistence_no_xp_test.lua` is an adapter loaded by the lifecycle harness in
its isolated Canary server. It requires Canary's native Lua bindings.
