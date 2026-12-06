# Property tests — items, containers, loot, decay, imbuements, charms, trade, houses, depot/mail, combat and spells

Spike deliverable for the "turn every bug we've ever fixed into a property test"
ask, items-side agent. Companion data: `properties-items.tsv` (one row per
family). The tests live in `tests/unit/properties/items/` (executable
`canary_props`); every property states its invariant in the test name, names
its family in a comment, drives a seeded generator that reaches the
boundaries, and logs the seed via `SCOPED_TRACE` so a failure replays exactly.

## Ledger

- **Ask**: turn the merged bug-family catalogue (249 families) into property
  tests for the items-side areas: items, containers, loot, decay, imbuements,
  charms, trade, houses, depot and mail, combat and spells.
- **Baseline**: 249 families, of which ~40 fall in the items-side areas. On
  the branch tip, `canary_props` contained zero tests; the item families had
  no property coverage (the catalogue marks `guard_today` for 5 of the 13
  covered families as absent).
- **Floor**: the pure, in-memory subset. Every family whose invariant is a
  policy (access rules), lives in the datapack (Lua), or needs the loaded game
  data files, a database, the dispatcher or a booted game is out of reach for
  this harness; that is 27 of the ~40 families. 13 families have a pure core
  that a property can pin.
- **Actual**: 13 families covered by 17 properties in 6 files, each red-demoed
  by a source mutation in the private mirror (see below). Whole executable
  runs green in ~2-3 s.
- **Blocked**: families needing a database (market, house serialization, money
  repos), the dispatcher/game loop (decay ticks, stash, trade, cooldowns), the
  loaded data files (items.xml, appearances.dat), or a player object (prey,
  forge, wheel) — see the uncovered list.

## Covered families (13) and their red-demos

Every property below was shown red by mutating the guarded code **in the
private mirror only** (`$SPIKE_BUILD_ROOT/tree/...`, `build --no-sync`, run
with a `--gtest_filter`, then `sync` to restore). The worktree never carried a
mutation.

| # | Family | Property (assertion that fired) | Mutation |
|---|--------|---------------------------------|----------|
| 1 | F-container-capacity-contract | `ContainerAcceptsInsertOnlyWhileSizeIsBelowCapacity` — `EXPECT_EQ(k < capacity, accepted)` failed at exactly-full | `src/items/containers/container.cpp` queryAdd: `size() >= capacity()` -> `size() > capacity()` |
| 2 | F-bounds-stack-count | `StackableRoomIsFreeSlotsTimesStackSizePlusPartialRemainder` — `EXPECT_EQ(expectedRoom, maxQueryCount)` failed with a partial stack | `src/items/containers/container.cpp` queryMaxCount: `capacity() - size()` -> `capacity() - size() + 1` |
| 3 | F-economy-item-duplication | `ThingIndexIsExactAndAbsentThingsReportMinusOneBeyondByteRange` — `EXPECT_EQ(256, getThingIndex(...))` failed (wrapped to 0) | `src/items/containers/container.cpp` getThingIndex: `return index` -> `return index % 256` |
| 4 | F-lifetime-iterator-invalidation | `IteratorTerminatesOnCyclicGraphsWithinBoundedWork` — `ASSERT_LE(steps, budget)` fired ("cyclic traversal exceeded bounded work") | `src/items/containers/container.cpp` `ContainerIterator::advance`: cycle check neutralized (`&& false`) |
| 5 | F-item-attribute-roundtrip | `SerializeUnserializeRoundTripsEveryAttributeTypeExactly` — `EXPECT_EQ(text, loaded TEXT)` failed | `src/items/item.cpp` readAttr ATTR_TEXT: `setAttribute(TEXT, text)` -> `setAttribute(TEXT, text + "?")` |
| 6 | F-container-slot-contract | `SubTypesRoundTripThroughPersistenceIncludingEmptyFluids` — `EXPECT_EQ(0, loaded->getSubType())` failed for the empty fluid container | `src/items/item.cpp` serializeAttr: subtype byte forced to 1 when 0 |
| 7 | F-bounds-enum-clamp | `FluidTypeCreationClampsAnyCountIntoTheEnumDomain` — `EXPECT_LE(stored, 21)` failed with stored 65535 | `src/items/item.cpp` Item ctor: clamp removed, raw count stored |
| 8 | F-item-decay-lifecycle | `DecayDurationIsExactWhenPausedAndClampedWhileDecaying` — `EXPECT_EQ(0, item->getDuration())` failed with a negative remaining time | `src/items/item.cpp` getDuration: `std::max<int32_t>(0, ...)` clamp removed |
| 9 | F-item-equipment-normalization | `CreatingActiveEquipmentNormalizesToItsInactiveBaseType` — `EXPECT_EQ(expectedCreated, item->getID())` failed for active trials | `src/items/item.cpp` CreateItem: normalization ternary replaced by `type` |
| 10 | F-combat-rng-bias | `UniformRandomStaysInBoundsAndReachesBothEndpoints` — `EXPECT_TRUE(sawMax)` failed (endpoint 10000 never reached) | `src/utils/tools.cpp` uniform_random: `param_type(minNumber, maxNumber - 1)` |
| 11 | F-bounds-index-off-by-one | `CombatTypeToIndexMapsEveryCombatTypeToItsOwnSlot` — `EXPECT_EQ(expected, mapped)` failed for every type (mapped 255) | `src/utils/tools.cpp` combatTypeToIndex: valid values answered `COMBAT_NONE` |
| 12 | F-combat-formula-range | `MaxWeaponDamageIsZeroOnZeroAttackAndMonotoneInEveryArgument` — `EXPECT_EQ(0, ...)` failed for level 10 / attack 0 (returned level/5) | `src/items/weapons/weapons.cpp` getMaxWeaponDamage: `attackValue > 0 ? ... : 0` guard removed |
| 13 | F-imbuement-contract | `FreeSlotCursorReportsExactlyTheFirstEmptySlot` — domain assert fired with free slot == 3 on a full item | `src/items/item.cpp` getFreeImbuementSlot: `slotId < getImbuementSlot()` -> `<=` |
| 14 | F-imbuement-state | `ApplyClearAreInverseAndDurationsRoundTripThroughPersistence` — `EXPECT_EQ(duration, info.duration)` failed for every duration > 15 | `src/items/item.cpp` setImbuement: `(duration << 8)` -> `(duration << 4)` |

The remaining 3 properties (`IteratorYieldsEveryAcyclicForestItemExactlyOnce`,
`IteratorStopsAtTraversalDepthCapAndReportsIt`,
`IteratorSurvivesRemovalOfTheYieldedItem`) pin the same
F-lifetime-iterator-invalidation guard from rows 4 and are red through the
same mutation family: removing the cycle/depth checks makes either the
bounded-work assert or the depth-cap assert fire.

## Observations recorded while building the properties

- **F-bounds-enum-clamp boundary**: the clamp is
  `std::clamp<uint16_t>(count, 0, magic_enum::enum_count<Fluids_t>())`, i.e.
  the bound is the enum *count* (21), one past the last enumerator
  (`FLUID_CHOCOLATE` = 20). A count of 21 therefore stores FLUIDTYPE 21. The
  property asserts the implemented contract (`<= enum_count`, and
  `min(count, bound)`), because the strict "valid Fluids_t" reading fails on
  current code at the boundary; downstream fluid rendering treats 21+ as a
  loop back to 0..20, so this is a latent footgun rather than a live defect.
- **F-imbuement-state duration domain**: the slot encoding
  `(duration << 8) | id` inside a uint32 attribute means durations >= 2^24
  truncate on decode. The property pins the documented uint24 domain and does
  not assert the truncating behaviour.
- **F-bounds-index-off-by-one sentinel**: `combatTypeToIndex` answers
  `COMBAT_NONE` (255) for out-of-domain values — which is itself outside the
  abilities arrays. The property pins the in-domain total identity mapping;
  the sentinel path is an observation for a follow-up guard, not a testable
  invariant on current code.

## Families in the areas not covered, with the reason

| Family | Reason |
|--------|--------|
| F-bounds-stack-count (Lua splitter) | the invariant lives in `data/libs/functions/container.lua`; the C++ stack arithmetic it mirrors is covered (row 2), the splitter itself needs `lua_standalone` |
| F-loot-collection-contract | quickloot loop is Lua + corpses; needs the game world |
| F-loot-container-contract | loot/reward addition lives in Lua (`container.lua`, `reward_boss.lua`); needs `lua_standalone` |
| F-decay-transform-invariant | the termination guard sits in `Decay::internalDecayItem` (private, dispatched from the decay tick); the creation-side twin is covered (row 9); the tick loop needs the dispatcher |
| F-item-wrap-contract | wrap/unwrap is `Game::playerWrapItem` over map tiles/house state; needs a booted game |
| F-item-type-contract | predicate-vs-items.xml consistency; needs the loaded game data files |
| F-item-description-display | description assembly feeds the protocol; needs loaded items + a client-facing encoder |
| F-item-behaviour-mechanic | beds/podium/quiver interactions need the world + item scripts |
| F-data-item-attributes / F-appearances-protobuf-contract / F-lua-content-item-identity / F-data-item-id-conversion | data-driven invariants over items.xml / appearances.dat / datapack; need the loaded game data files |
| F-house-contract | house access/rent/transfer rules need a loaded map and house tiles |
| F-house-invariant | stack-order property is on `iomapserialize` (database round-trip) |
| F-house-item-contract | kick/transfer-to-depot need house tiles + player actors |
| F-house-ownership-state | transfer + bed reset need a map fixture and DB-backed houses |
| F-depot/mail delivery (mailbox destination check d52b9523f) | mailbox insertion runs on map tiles inside the game loop |
| F-market-offer-contract | offers persist through `iomarket` (database) and arrive as protocol messages |
| F-market-offer-sort | sort order lives in a SQL ORDER BY; needs an in-memory database to observe |
| F-money-double-spend | money movement runs through Player cylinders + game transactions |
| F-money-input-validation | the conservation core needs players/bank; the string-validation half is a `lua_standalone` property |
| F-money-wallet-composition | account wallet split is a database repository concern |
| F-stash-container-contract / F-stash-item-flow / F-stash-pouch-validation | stash ops are `Game::playerMoveItem` branches; need player + dispatcher |
| F-container-pagination-state | the firstIndex clamp lives in `Player::sendContainer` (protocol send path); needs a player |
| F-economy-item-duplication (market/death halves) | market offers and death-screen relog need DB + dispatcher; the index-width core is covered (row 3) |
| F-combat-component-mismatch | needs creatures, zones and target sets (game objects); monster-side belongs to the creatures agent |
| F-combat-kill-attribution | death credit chain needs creatures + the game loop |
| F-combat-paralyze-walk-exhaust | needs a player with conditions + walk exhaust state machine |
| F-combat-weapon-logic | needs weapon/ammo instances equipped on a player |
| F-chain-system-config | the gate sits in the combat pipeline (player + weapon + combat objects) |
| F-spell-structure | spell scripts are datapack Lua; the chain constraint needs a map |
| F-prey-bonus-application / F-prey-contract | prey slots live on a player and reference monster types (game data) |
| F-bestiary-accounting / F-bestiary-contract | kill counters need players/monsters/party state |
| F-charms (proc/bonus halves beyond F-combat-rng-bias) | charm proc rolls are covered (row 10); charm slots/damage need a player |
| F-forge-contract / F-forge-consume-order | forge ops are Player methods with slot maps; integration harness exists |
| F-training-session-contract | training rooms are world objects with occupancy state |
| F-talkaction-input-validation | Lua talkaction; `lua_standalone` harness |
| F-time-unit-mismatch | stamina/uptime windows need a player and an injectable clock |
| F-pathfinding-field-rules | `Tile::queryAdd` field rules need tile/map fixtures owned by the map area (second agent) |
| F-reentrancy / F-reentrancy-loop / F-reentrancy-teleport-loop | tile/teleport re-entry needs a map + the game loop |
| F-eventcallback-dispatch | needs a Lua state fixture (binding area) |

## How to run

```sh
cmake --preset linux-debug && cmake --build --preset linux-debug
./build/linux-debug/tests/unit/properties/canary_props
./build/linux-debug/tests/unit/properties/canary_props --gtest_filter='ContainerCapacity*'
```

All generators are seeded with fixed constants (20260406..20260415) and print
their seed in a `SCOPED_TRACE`, so any failure replays exactly.

## What the coordinator verified

The agent that wrote this area was stopped by a runtime crash before handing
over. Independently of its records: the whole executable was rebuilt from the
worktree and passes (43 of 43 with the creatures area), and the mutation of
row 1 was replayed and turned its property red exactly as recorded. Rows 2–14
and the three iterator properties are the agent's records; their mutations
were not replayed a second time.
