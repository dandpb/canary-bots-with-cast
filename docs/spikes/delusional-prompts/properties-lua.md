# Lua datapack property tests — "turn every bug we've ever fixed into a property test"

Scope: the Lua datapacks (`data-otservbr-global/`, `data-canary/`, shared `data/`).
Inputs: `bug-families.tsv` (249 families, 65 bucketed `lua_standalone`) plus the
per-family notes in the archaeology slices. Everything here is offline: no
build, no server, no database; each property runs standalone under LuaJIT,
the interpreter the server embeds.

## What exists

15 property tests in `tests/lua/property_*.lua`, one invariant cluster each:

| test | guards |
|---|---|
| `property_bank_amounts.lua` | bank talkaction money gate (family F-money-input-validation) |
| `property_create_item_talkaction.lua` | /i charge+tier contracts, /getstorage + /setstorage parameter hygiene |
| `property_daily_reward_schedule.lua` | 7-day reward parity table, item choices, strike bonuses |
| `property_gamestore_offers.lua` | gamestore catalog loader contract + offer reference integrity |
| `property_item_registry.lua` | every numeric item reference resolves in the registry |
| `property_lever_table.lua` | LeverAction entries are wired (itemPos lists, z band) |
| `property_loot_tables.lua` | every live loot entry resolves with in-band chances |
| `property_monster_spawns.lua` | per-datapack MonsterType registries agree with world + raids |
| `property_npc_registry.lua` | per-datapack NpcType registry is unique + world spawns resolve |
| `property_npc_shops.lua` | static shop offers: ids resolve, prices monotone |
| `property_npc_word_boundary.lua` | MsgContains whole-word contract |
| `property_quest_catalog.lua` | quest catalog lattice (unique storages, typed missions, monotone windows) |
| `property_spell_scripts.lua` | spell scripts parse; ids/names/words unique per datapack |
| `property_storage_keys.lua` | Storage registry injective, integer, in range |
| `property_table_serialization.lua` | table.unserialize total + inert, exact round-trip |

Shared helper: `tests/fixture/appearances_registry.lua` — the appearances.dat
object-section walker (protobuf field 1 records; id = field 1, name = field 4),
exactly what `Items::loadFromProtobuf` (src/items/items.cpp:157) indexes. Five
tests use it. Do not resynchronize into the outfit/effect/missile sections;
the server's item registry never sees those names.

Pytest wrapper: `tests/fixture/test_datapack_properties.py` — runs every
`tests/lua/property_*.lua` under `luajit`, discovering the interpreter on
PATH (`shutil.which`) the way the other fixture tests invoke `luajit`; a
missing interpreter skips its slice. The agent that wrote the tests had
planned a `lua5.1` slice as well; the coordinator removed it: Lua 5.1 is not
installed on the WSL dev machines, so that slice could not be run once
before reaching CI. Part of the `python fixture` gate; the CI python job
already installs LuaJIT, so the wrapper needs no workflow change.

Allow-list mechanics (used by `property_lever_table`, `property_npc_registry`,
`property_quest_catalog`, `property_gamestore_offers`,
`property_spell_scripts`): known live counterexamples are listed explicitly at
the top of the test (file, name, invariant broken). The test prints
"N known violations" on success, fails on any violation NOT on the list, and
fails on a STALE entry once the datapack fixes it. Never weaken a property to
make a real violation pass; never edit a datapack file to make a test pass.

Run from the repository root:

```
lua tests/lua/property_bank_amounts.lua        # one file
python -m pytest tests/fixture/test_datapack_properties.py -q   # the whole gate
```

## Red-demos (mutation -> failing test, in the private mirror, then `sync` restored)

Every property was turned red by mutating the datapack copy in the agent's
private mirror (no worktree file was touched):

| mutation | failing assertion |
|---|---|
| `data/scripts/talkactions/player/bank.lua`: deposit's `all` branch forwards 1 | `!deposit("all") forwarded amount 1, expected 1234` |
| `data/scripts/talkactions/god/create_item.lua`: charge clamp removed | `/i "2293, -1" created -1 charges, outside [0, 50]` |
| `data/modules/scripts/daily_reward/daily_reward.lua`: day 1 `premiumAccount = 1` | `premium reward 1 is smaller than the free reward 5` |
| `data/modules/scripts/gamestore/catalog/premium_time.lua`: `price = -250` | `offer 1 (30 Days of Premium Time) price is -250` |
| `data-otservbr-global/monster/mammals/bat.lua`: loot `{ id = 99999 }` injected | `dangling item id 99999 ...` (item_registry) and `dangling loot id 99999` (loot_tables) |
| `data-otservbr-global/monster/mammals/bat.lua`: loot `{ name = "totally bogus loot" }` injected (name-only re-demo) | `loot name 'totally bogus loot' ... resolves to no items.xml name` |
| `data-otservbr-global/startup/tables/lever.lua`: `[4001]` z 9 -> 16 | `LeverAction[4001] itemPos[1] z=16 outside the map z band [0, 15]` |
| `data-otservbr-global/raids/darashia/undead_darashia.xml`: `demon skeleton` -> `void wraith` | `raid ... references monster 'void wraith' but no ... file registers that MonsterType` |
| `data-otservbr-global/npc/a_bearded_woman.lua`: renamed to "A Beautiful Girl" | `duplicate NpcType registration 'A Beautiful Girl' ... already registered by .../a_beautiful_girl.lua` |
| `data-otservbr-global/npc/ahmet.lua`: basket offer gains `sell = 100` | `arbitrage offer: sell 100 > buy 6` |
| `data/npclib/npc.lua`: boundary find replaced with plain find | `MsgContains("deposito", "deposit") = true, expected false` |
| `data-otservbr-global/lib/core/quests/catalog/001_the_queen_of_the_banshees.lua`: `endValue = 0` | `mission 1 ... stage window is inverted: startValue 1 > endValue 0` |
| `data/scripts/spells/attack/buzz.lua`: `spell:id(177)` -> `174` | `duplicate spell id 174 declared by ... (allow-listed pair was ...)` |
| `data-otservbr-global/lib/core/storages.lua`: `Storage.RedDemoOverflow = 2^40` appended | `Storage leaf ... = 1099511627776 outside the reserved registry range` |
| `data/libs/functions/tables.lua`: `maxDepth = 64` -> `1` | `unserialize refused a table.serialize payload` on a nested generated table |

15/15 properties red under mutation; all 15 green on the unmutated tree.

The coordinator replayed three of these on the unmodified tree after the
agent finished (bank deposit-all, lever z band, keyword boundary): each
turned its property red with the recorded message, and the mirror's datapack
was byte-identical to the worktree again afterwards. The other twelve are the
agent's records.

## Counterexamples found in the live datapack (allow-listed, machine-checked)

1. **NpcType "Harlow" registered by two files.**
   `data-otservbr-global/npc/harlow.lua` and
   `data-otservbr-global/npc/harlow_trade.lua` both call
   `Game.createNpcType("Harlow")`. `Npcs::getNpcType(name, create)` returns the
   EXISTING type on a duplicate key (src/creatures/npcs/npcs.cpp:148), so
   `harlow_trade.lua` (loaded later, alphabetically) silently re-configures the
   NpcType `harlow.lua` registered — last write wins per field — while both
   scripts' handlers stay wired to the same type: the spawned Harlow is a
   hybrid of two conflicting definitions. Smallest fix: delete
   `harlow_trade.lua` (or register it under its own name and spawn that).
   Allow-list: `knownDuplicates` in `property_npc_registry.lua`.

2. **Gamestore parent category lists a subclass no catalog declares.**
   `data/modules/scripts/gamestore/catalog/parent_categories.lua` (house)
   lists subclass `"Hirelings Dresses"`, but the catalog module declares its
   name as `"Hireling Dresses"` (`house_hireling_dresses.lua`), so that
   subclass entry names no catalog. Smallest fix: rename the subclass string
   to `"Hireling Dresses"`. Allow-list: `knownSubclassMismatches` in
   `property_gamestore_offers.lua`.

3. **Quest mission storageId is a Storage GROUP, not a numeric key.**
   `data-otservbr-global/lib/core/quests/catalog/031_tibia_tales.lua`
   mission 14 ("To Outfox a Fox") sets `mission.storageId =
   Storage.Quest.U8_1.ToOutfoxAFoxQuest`, which storages.lua declares as a
   group table (storages.lua:962), while the engine compares mission
   storageId against numeric storage keys — that mission can never track
   progress. Smallest fix: point `storageId` at a numeric leaf under that
   group. Allow-list: `allowlistedMissionStorage` in
   `property_quest_catalog.lua`.

## Benign findings that turned out to be test-side (documented, not allow-listed)

These surfaced while triaging the inherited failures; the live datapack is
RIGHT in each case and the test was corrected:

- `bakragore.lua` "figurine of bakragore" loot: a commented-out entry; the
  walker now strips Lua comments before scanning (dead code is not loot).
- Raid `"demon skeleton"` vs registration `"Demon Skeleton"`: the engine's
  MonsterType map is keyed by `asLowerCaseString`
  (src/creatures/monsters/monsters.cpp:363, 391) — resolution is
  case-insensitive; likewise the NpcType map (npcs.cpp:141). The tests
  compare lowercased.
- `test_server.lua` builds shop offers at runtime by parsing items.xml
  (`clientId = tonumber(itemId)`): a static walker only checks literal
  clientIds; computed ones are counted out of static scope.
- `npc/hireling.lua` is a runtime factory (`createHirelingType(name)` called
  with hireling names from `data/libs/systems/hireling.lua`): bare-identifier
  `createNpcType` arguments are factories, counted but not name-checked.
- `data-canary/` vs `data-otservbr-global/`: two ALTERNATIVE datapacks, each
  loaded by its own server with its own registry; per-datapack uniqueness is
  the invariant, cross-datapack overlap (67 monster files) is by design.
- Loot names resolve against appearances.dat names PLUS items.xml overrides
  (Items::loadFromProtobuf inserts protobuf names; parseItemNode overrides),
  not items.xml alone.
- `data-otservbr-global/npc/....lua` registers the `"..."` NpcType spawned by
  otservbr-npc.xml line 2678 — the inherited draft allow-list for it was
  stale and has been removed.

## Families not covered (41 of the 65 `lua_standalone` families)

**Needs a booted server** (script callbacks bind native engine objects; a
standalone Lua run has no Creature/Item/Tile metatables):

- F-action-script-mechanics — script replay over engine state (the static
  lever-config slice IS covered by `property_lever_table`)
- F-content-boss-mechanic
- F-content-script-batch — the load-entire-datapack smoke needs the full
  native global set
- F-lua-nil-guard
- F-quest-script-contract
- F-reward-contract
- F-training-session-contract
- F-house-item-contract — house objects live engine-side
- F-analyzer-telemetry — combat attribution is the engine pipeline

**Needs the real map** (tile/position truth lives in OTBM + house files):

- F-lua-content-position — a static map dump walker is possible but out of
  scope for this pass
- F-teleport-destination-contract
- F-quest-teleport-entrance

**Needs the database or native bindings** (not standalone Lua):

- F-lua-db-handle-lifecycle
- F-bot-state-init-storages — bot lifecycle runs through the native harness
- F-persistence-save-interval
- F-bug-report-contract — engine talkaction + filesystem report builder
- F-encounter-stage-tick, F-hazard-pod-crowded — bot-engine modules already
  guarded "yes" by in-tree harness tests; a property rewrite needs the same
  native harness

**Invariant lives in C++** (engine code; belongs in `canary_props`, several
flagged gtest-ready in the catalogue):

- F-bounds-stack-count — engine stack splitting
- F-loot-collection-contract, F-loot-container-contract — engine container
  pipeline
- F-logic-wrong-operator — catalogue: "both gtest-ready"
- F-logic-infinite-loop — already guarded in-tree
- F-offline-training, F-prey-contract, F-skill-progression-contract
- F-time-unit-mismatch — needs an injected clock behind a C++ seam
- F-uninitialized-read
- F-boss-mechanics-contract — engine AI vs spec table
- F-config-key-contract — config_definitions.hpp vs config.lua.dist: a
  cross-check of engine config, not of the datapack
- F-logic-deterministic-order — engine listing commands

**Invariant not stated in the catalogue** (`invariant` = `unknown` — no
property can be written from the catalogue alone; several already have
in-tree guards):

- F-bot-command-permissions (guarded "yes"), F-bot-config-reporting,
  F-npc-heal-condition, F-tile-cleanup-scope, F-persistence-save-interval,
  F-content-item-attributes, F-data-item-attributes (XML-side attributes, no
  Lua surface), F-lua-quest-data (property column exists; its storage slice
  is covered by `property_quest_catalog`)

**Policy or one-off per the catalogue itself:**

- F-lua-content-misc — "mostly one-offs; only worth properties if a shared
  helper is extracted"
- F-lua-spell-name-mapping — a real datapack cross-reference (learnable spell
  names in NPC shops vs registered spells), doable standalone, left as
  follow-up work; the spell registry half is covered by
  `property_spell_scripts.lua`

## Gate status

- `spike.sh lua`: all standalone Lua tests pass under LuaJIT (the one
  expected failure, `bot_persistence_no_xp_test.lua`, needs native bindings
  and is tolerated by the gate script).
- `python fixture`: 171 existing tests + 15 new parametrized cases
  (15 files under LuaJIT) = 186 passed, none skipped, when `luajit` is on
  `PATH`. Without it the 15 cases skip: the driver used for this spike puts
  the unpacked vcpkg LuaJIT on `PATH` for that reason.
- `git status` in the mirror shows only worktree files (all mutations
  restored by `sync`).
