# Property tests — map, spawns, monsters, dispatcher, player state, bot brain protocol

Spike deliverable for the "turn every bug we've ever fixed into a property
test" ask, creatures-side area. Companion data: `properties-creatures.tsv`
(one row per family, with generator, boundaries, mutation and the guard that
existed before). The tests live in `tests/unit/properties/creatures/`
(executable `canary_props`). The agent that wrote the area was stopped by a
runtime crash before writing this report or its list of uncovered families;
this report was written by the coordinator from the tests and the table.

## Ledger

- **Ask**: turn the merged bug-family catalogue (249 families) into property
  tests for the creatures-side areas: map and map cache, spawns and monsters,
  dispatcher, player state, and the C++ side of the bot brain protocol.
- **Baseline**: `canary_props` had no test for any of these families. Of the
  13 families covered here, 7 had no test of any kind in the tree, and the
  other 6 had example tests only (a handful of hand-written cases each).
- **Floor**: whatever has a pure core. Families whose invariant is a policy,
  lives in the datapack, or needs a booted game, a database or the dispatcher
  thread cannot be pinned by this harness; the catalogue classifies 15
  families as integration-only overall. Which creatures-side families fall on
  that side was never recorded by the stopped agent, so the uncovered list for
  this area is missing, not empty.
- **Actual**: 13 families covered by 26 tests in 8 files. 12 mutations were
  recorded; the coordinator replayed 10 of them and every one turned its
  property red. One recorded mutation could not be replayed (the target text
  occurs twice in `map.cpp`), one was not replayed (the `weak_ptr` member of
  `monster.hpp`, a wide rebuild). Whole executable: 43 of 43 with the items
  area.
- **Blocked**: the weak-target-list switching contract (`F-monster-targeting-contract`,
  last row of the table) needs live monsters with path state; the ranker core
  it feeds is covered.

## Covered families (13) and their red-demos

| # | Family | Tests | Mutation (source → change) | Coordinator replay |
|---|--------|-------|----------------------------|-------------------|
| 1 | F-map-loading-cache | `MapCacheProperty.TileCacheRoundTripPreservesContentForEveryFastPath`, `.FlagDifferenceIsNeverCollapsedByTheCache` | `mapcache.cpp` ground-id shift 16 → 12 (key fields overlap) | RED |
| 2 | F-map-coordinate-range | `MapCoordinatesProperty.GetTileIsTotalAndResolvesExactlyThePlacedTiles` | `map.cpp` getTile degenerate guard `(0,0,0)` → `z == 1` | not applicable: target text occurs twice |
| 3 | F-monster-targeting | `MonsterTargetingProperty.SuggestionAlwaysExistsAndOptimizesTheModeScore`, `.BoundariesEmptyAllEqualAndCancellationStayDefined`, `.DistinctScoresArePermutationInvariant` | `monster_targeting.cpp` `distance < minimumRange` → `>` (nearest becomes farthest) | RED |
| 4 | F-lifetime-iterator-invalidation | `SpawnLifetimeProperty.CleanupRemovesExactlyTheDeadEntriesAndTouchesOnlyTheirBlocks`, `.CleanupIsIdempotentAndSafeOnEmptySpawns` | `spawn_monster.cpp` `if (!monster \|\| monster->isRemoved())` → `if (!monster)` | RED |
| 5 | F-ownership-shared-cycle | `SpawnOwnershipProperty.SpawnLifetimeEndsWithItsOwnerEvenWhileMonstersReferenceIt` | `monster.hpp` `std::weak_ptr<SpawnMonster>` → `std::shared_ptr` | not replayed |
| 6 | F-dispatcher-backlog-warning | `DispatcherBacklogProperty.WarningOnlyAfterSustainedQualifyingWindowsAndRateLimited`, `.BoundaryWindowsNeverWarnEarlyOrWithoutBacklog` | `dispatcher_policy.hpp` drop `\|\| now < nextWarningAt` | RED |
| 7 | F-persistence-player-state | `PlayerStorageProperty` × 5 | `player_storage.cpp` acknowledge branch `==` → `!=` | RED |
| 8 | F-blessing-formula | `PlayerBlessingProperty.FormulaPathLossDecreasesForEveryProtectiveBlessing`, `.LowLevelLossAppliesTheDocumentedClampExactly` | `player.cpp` getLostPercent `maxBlessing = 8` → `6` | RED |
| 9 | F-blessing-client-count | `PlayerBlessingProperty.ConfigPathLossIsExactAndCoversAllProtectiveBlessings` | same mutation as row 8 | RED |
| 10 | F-brain-chat-encoding | `BotChatEncodingProperty.TranscodingIsDecodableAndSerializableForAnyText`, `BotChatRoutingProperty.RoutingReachesExactlyTheMatchedMembers` | `bot_brain_protocol.hpp` latin1ToUtf8 `if (validUtf8)` → `if (true)` | not replayed |
| 11 | F-bot-retreat-hiatus | `BotWireProtocolProperty.IntentValidationRejectsExactlyTheStaleContract`, `BotRetreatRouteProperty.SelectionIsEligiblePreferredAndPermutationStable` | validate `if (now > expiry)` → `if (false)`; `isPreferred` → `false` | RED (both) |
| 12 | F-bot-party-leadership | `BotPartyLeadershipProperty.ReadyRefusesOfflineHurtOffFloorOrFarMembers` | partyReady `> 6` → `>= 6` | RED |
| 13 | bot rollout cohort (no family id) | `BotRolloutProperty.CohortMembershipIsMonotoneAndEvenlySized`, `.PilotSelectionRespectsBothCapsAndIsDeterministic` | inAwakeRollout `< percent` → `<= percent` | RED |

Generators and boundaries are in the table; in short: seeded `mt19937` over
boundary-heavy pools (ids past 4096 that collide under narrow packing, z above
`MAP_MAX_LAYERS`, `UINT32_MAX`/`INT32_MIN` storage values, exact-threshold
windows and one microsecond below, health 59/60 and distance 6/7, empty and
all-equal candidate lists, pre-cancelled stop tokens, malformed JSON).

## Corrections the coordinator made to the stopped agent's tests

These were test bugs, found when the area was first built and run as a whole:

- **Blessing count.** The two blessing tests looped to eight protective
  blessings; blessings 2..8 are seven (index 1 is the PvP blessing, which
  never reduces experience loss). The eighth iteration repeated the seventh
  state and the monotonicity check failed on unmutated code. The tests now run
  0..7 and are named for the seven protective blessings.
- **Blank generated text.** The routing generator could draw whitespace-only
  text, which production routes to nobody; the test expected the matched
  members. A blank text now expects no recipients.
- **`OTSYSTIME` linkage.** `extern int64_t OTSYSTIME;` was declared inside an
  anonymous namespace, so it named a symbol nothing defines and the executable
  did not link. It is now at global scope.

## Observations that are not tests

- **Row 2's guard is unreachable from outside.** `Map::getTile` treats (0,0,0)
  as "no tile" so that a null tile position never resolves; the test places a
  tile there and asserts it is not returned. The mutation could not be
  replayed because the coordinator's replay tool refuses a target text that
  occurs more than once in the file.
- **Row 5 is a type-level invariant.** It holds because of one `weak_ptr`; the
  test is a lifetime observation, and its mutation is the type change itself.

## How to run

```sh
cmake --preset linux-debug && cmake --build --preset linux-debug
./build/linux-debug/tests/unit/properties/canary_props
./build/linux-debug/tests/unit/properties/canary_props --gtest_filter='PlayerBlessingProperty.*'
```
