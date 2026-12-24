# Game Engine Core (`src/game`)

## Overview
Coordinates the authoritative world simulation (`Game`), managing the lifecycle of the server (`GameState_t`), map loading (`Map`), creature/player/monster/NPC placement and movement, combat damage resolution, item manipulation, player protocol actions, cyclopedia/highscore/house-auction systems, and bot market/engine integration.

## Interface
- `Game` / `g_game` (`[game.hpp:Game]`, `[game.hpp:g_game]`): Central world controller singleton managing game state (`start`, `setGameState`, `getGameState`, `finishNormalShutdown`, `awaitingFinalSave_`, `shutdown`, `dieSafely`, `bool saveMotdNum()`), entity registries (`getCreatureByID`, `getPlayerByID`, `getPlayerByGUID`, `placeCreature`, `removeCreature`, `addPlayer`, `removePlayer`), movement & items (`internalMoveCreature`, `internalMoveItem`, `internalAddItem`, `internalRemoveItem`, `internalTeleport`, `transformItem`, `queuePlayerAutoWalk`, `addMoney`), combat (`combatBlockHit`, `combatChangeHealth`, `combatChangeMana`), player actions (`playerMove*`, `playerUse*`, `playerSay`, `playerSetFightModes`, `playerQuickLoot`, `playerQuickLootCorpse` with `bool notify = true` and an optional `autoLootOnly` id set, `playerLootAllCorpses`, `playerLootNearby`, `playerLootNearbyCorpses`, `playerCreateMarketOffer`, `playerAcceptMarketOffer`, `playerCancelMarketOffer`, `processBankAuction`), highscore/appearance helpers (`calculateHighscorePages`, `resolveRandomMountClientId`, `outfitAppearanceSupportsMount`), the AutoLoot rarity filter (`autoLootRareItemIds`), and bot integration (`restartBotTickLoop`, `botCreateMarketOffer`, `botAcceptMarketOffer`, `botCancelMarketOffer`, `reconcileMarketOffer`, `unresolvedMarketOffers_`).
- `PlayerStats`, `StackPosType_t`, `WorldType_t`, `GameState_t`, `QuickLootFilter_t`, `Faction_t`, `LightState_t`, `CyclopediaCharacterInfoType_t`, `CyclopediaCharacterInfo_RecentKillStatus_t`, `HighscoreCategories_t`, `HighscoreType_t`, `Webhook_Colors_t` (`[game.hpp:PlayerStats]`, `[game_definitions.hpp:GameState_t]`, `[game_definitions.hpp:WorldType_t]`, `[game_definitions.hpp:HighscoreCategories_t]`): Core game stats and enumerations.
- `QueryHighscoreCacheEntry`, `HighscoreCacheEntry` (`[game.hpp:QueryHighscoreCacheEntry]`, `[game.hpp:HighscoreCacheEntry]`): Highscore query and result cache structures.
- [CameraCatalog](./camera_catalog.hpp) publishes an optional WSL camera directory when `CANARY_CAMERA_CATALOG` points to the shared file. The dispatcher samples active cameras and the effective `allowPlayerCast` every two seconds. A single background writer replaces the JSON file atomically on the dedicated volume. Version 1 carries a Unix timestamp in seconds and character IDs for bots, cast and livestream. The read-only web mount rejects future or expired snapshots (over 15 seconds). The game always checks eligibility, passwords and capacity at admission.
- Child Subsystems:
  - [bank](./bank/README.md): Player and guild bank balance and transfer abstractions (`Bank`, `Bankable`).
  - [functions](./functions/README.md): Runtime hot-reload coordinator (`GameReload`).
  - [modal_window](./modal_window/README.md): Client modal dialog data structure (`ModalWindow`).
  - [movement](./movement/README.md): 3D coordinates (`Position`), directions (`Direction`), and `Teleport` items.
  - [scheduling](./scheduling/README.md): Asynchronous event loop (`Dispatcher`, `Task`), calendar rates (`EventsScheduler`), and persistence (`SaveManager`, `SerialSaveQueue`).
  - [zones](./zones/README.md): Spatial map zones (`Zone`, `Area`) and entity caches.

## Invariants
- Once `Game::setGameState(GAME_STATE_SHUTDOWN)` is entered, `gameState` cannot leave `GAME_STATE_SHUTDOWN`; re-entering with `GAME_STATE_SHUTDOWN` while `awaitingFinalSave_` is true re-runs `Game::finishNormalShutdown()` (up to 3 attempts of `saveMotdNum() && g_saveManager().saveFinal()`, aborting retries on `finalCommitUncertain()` and logging `SHUTDOWN_SAVE_FAILED` without shutting down). Once final save succeeds, `Game::shutdown()` halts `g_dispatcher()` before clearing map spawns so scheduled callbacks cannot dereference destroyed spawn objects (`[game.cpp:Game::setGameState]`, `[game.cpp:Game::finishNormalShutdown]`, `[scheduling/dispatcher.hpp:Dispatcher::shutdown]`). In the same `Game::shutdown()`, after the spawns are cleared, the decay registry is drained through `Decay::drainForShutdown()`, and after the Lua garbage collection `Zone::clearZones()` releases the zones created by scripts; both run while the map, the items and the logger still live (`[game.cpp:Game::shutdown]`).
- `Game::playerQuickLoot` handles `autoLoot == true` by scanning tiles within `QUICKLOOT_NEARBY_RADIUS = 5` (up to `50` eligible corpses) via `Game::playerLootNearbyCorpses`, skipping corpses with `UNIQUEID`/`ACTIONID` or unauthorized owners (`[game.cpp:Game::playerQuickLoot]`, `[game.cpp:Game::playerLootNearbyCorpses]`).
- AutoLoot under a rarity floor: `Creature::dropCorpse` takes `Game::autoLootRareItemIds(autoLootMinRarity, lootItems)`, where an item id qualifies only when its most common loot entry reaches the class (`IOBestiary::calculateDifficult`; the floor is clamped to 0..4 and 0 keeps every id). The set is captured by value in the deferred event, an empty set schedules nothing, and it reaches `Game::playerQuickLootCorpse` as `autoLootOnly`: every other item stays on the corpse and is not reported as missed, so a manual quick loot (no `autoLootOnly`) still collects the whole corpse (`[creature.cpp:Creature::dropCorpse]`, `[game.cpp:Game::autoLootRareItemIds]`, `[game.cpp:Game::playerQuickLootCorpse]`).
- `Game::restartBotTickLoop` cancels any previously active `botTickEventId` via `g_dispatcher().stopEvent` before scheduling a new 100ms `BotEngine::tick` cycle event, ensuring at most one bot tick loop runs at a time (`[game.cpp:Game::restartBotTickLoop]`).
- `Game::botCreateMarketOffer`, `Game::botAcceptMarketOffer`, and `Game::botCancelMarketOffer` validate marketable items (`it.id != 0 && it.wareId != 0`), clamp item tiers to `FORGE_MAX_ITEM_TIER` (or `0` if `upgradeClassification == 0`), forbid self-accept (`offer.playerId == bot->getGUID()`), compute fees via `IOMarket::feeFor`, track uncertain fills in `unresolvedMarketOffers_` / `PendingSettlements::hold`, and reconcile them via `Game::reconcileMarketOffer`, which retries every second while the database cannot answer and releases the offer at the first answer. The loop has no retry cap on purpose: only a definite database answer releases that operation for the players involved, and while it is set the save manager refuses to save them (`[game_bot_market.cpp:Game::botCreateMarketOffer]`, `[game_bot_market.cpp:Game::botAcceptMarketOffer]`, `[game_bot_market.cpp:Game::botCancelMarketOffer]`, `[game_bot_market.cpp:Game::reconcileMarketOffer]`).
- `Game::loadCustomMaps` loads at most 50 custom `.otbm` maps, skips filenames prefixed with `#` or matching the main `MAP_NAME`, and loads house info only after all maps finish loading (`[game.cpp:Game::loadCustomMaps]`).

## Side Effects
- Registers network protocols (`ProtocolGame`, `ProtocolLogin`, `ProtocolStatus`) on `ServiceManager`, dynamically loads `./libbot_engine.so` via `BotEngineLoader::getInstance()`, and schedules recurring world maintenance tasks on `g_dispatcher()` (`createFiendishMonsters`, `createInfluencedMonsters`, `updateForgeableMonsters`, `checkLight`, `checkCreatures`, `collectGarbage`, `loadItemsPrice`, `updatePlayersOnline`, `BotEngine::tick`) (`[game.cpp:Game::start]`, `[game.cpp:Game::restartBotTickLoop]`).
- Mutates world map tiles, creature positions, health/mana/conditions, player inventories, containers, houses, and market offers, stops any active `VisualReplay` encoder on `Game::removeCreature`, and broadcasts network packets to spectators (`[game.cpp:Game::setGameState]`, `[game.cpp:Game::removeCreature]`, `[game_bot_market.cpp:Game::botAcceptMarketOffer]`).
- Executes synchronous and asynchronous database queries via `Database`, `IOMarket`, `IOLoginData`, `IOWheel`, `g_botDatabaseTasks()`, and `g_saveManager()` (`[game.cpp:Game::loadBoostedCreature]`, `[game.cpp:Game::loadItemsPrice]`, `[game_bot_market.cpp:Game::botCreateMarketOffer]`, `[game_bot_market.cpp:Game::botAcceptMarketOffer]`).

## Verification
- See the [C++ build and test guide](../../tests/README.md#running-tests).

## Forge maintenance

Every ten seconds the dispatcher invalidates the ordered candidate IDs and checks both
sets of classified monsters for dead IDs. A full quota needs no world scan. The first
vacancy rebuilds the list from the live monster vector, even if the request comes
from Lua or a timer between ticks. Both classifications share that snapshot until
the next invalidation. An empty scan is final for the interval. An explicit refresh
still builds the list before clearing any fiendish status.

The list stores IDs alone. Selection rechecks the monster, its tile and the no-logout
flag before promotion. Uniform and normal draws keep their original order. Erasure
preserves the relative ordering of the remaining candidates.

Compare the duration_us field of [ForgeMaintenance] with the dispatcher cycle log.
The scanned flag counts a rebuild inside that tick only. A vacancy outside the tick
can still pay for one scan. Check both quotas and the no-progress warnings before
interpreting a short tick as a gain. The standalone regression suite runs with
`python3 -m pytest -q tests/fixture/test_forge_patrol.py` from the repository root.
