# Native bot progression integration test

`bot_progression_test.lua` runs inside the game Lua environment against the real
`Player:addExperience` API. It changes a disposable character from level 8 to
level 11. Never run it on a player's account or on the production database.

Build the server and `libbot_engine.so` from this branch using the repository's
CMake configuration (C++23). Custom validation libraries must use the same C++
standard and dependency versions as the executable, including its thread pool. The XP and level-up
guards were in `Player::addExperience` in the executable, so replacing only the
bot library does not enable progression in an old server binary.

In an isolated database, prepare a solo character with level 8, experience 4200,
a standard vocation, and no equipment, wheel or condition stat bonuses. Load it
as a native bot using the usual bot account and pause autonomous actions during
the assertions. A party and LLM provider are unnecessary. Invoke from a temporary
QA script in that server:

```lua
local result = dofile("tests/lua/bot_progression_test.lua")(Player("Fixture Name"))
assert(result.level == 11 and result.experience == 13000)
```

Run with knight, paladin, druid and sorcerer fixtures. Repeat with an ordinary
player as a control. The test checks zero XP, accumulating XP below a threshold,
an exact level threshold, multiple levels in one grant, vocation health/mana/
capacity increments, and health/mana restoration on advance. On the old server,
a native bot fails with `earned XP was discarded` after the 100-XP grant.

Also check the lifecycle through the game API, checking both immediate reconnection and a fresh database load after saves
finish:

```lua
local check = dofile("tests/lua/bot_progression_lifecycle_test.lua")
check("Fixture Name", "hibernate")
check("Fixture Name", "reconnect")
check("Fixture Name", "force")
check("Fixture Name", "named")
```

1. Hibernate the progressed bot using `Game.botHibernate(guid)`, then wake it
   using the administrative `wake` bot command. Verify level 11 and XP 13000.
2. Deactivate it using `Game.botDeactivate(guid)`, release the QA script's player
   reference, then activate it again. Verify the same level, XP and maximum stats
   after a fresh database load. Repeat with `Game.botForceDeactivate(guid)`.
   Deliberately hold the isolated database save queue and repeat immediate
   deactivation/activation: the pending Player must be reused without losing XP.
3. Restart the isolated server after the bot hibernates and verify progression
   after activation. Repeat an engine reload after earning XP, before hibernating.
4. Fail a progression save in the isolated database, then reconnect without
   awarding more XP. Restore the database, hibernate again and verify the same
   progress is retried and saved. Offline pending bots must also be retried by
   the regular server save.
5. Keep XP constant while training, consuming item charges and changing storage.
   Every lifecycle boundary requests a full character save, including unchanged XP.
   Repeated requests coalesce per GUID; only confirmed successful writes release
   pending state. Reducing these saves requires complete dirty revision coverage.
6. Resume a solo bot in a real hunt and confirm a monster kill increases its XP.
   In an eligible party, confirm shared XP reaches both native bots and humans;
   ordinary party eligibility and XP multipliers must still apply.

`bot_progression_combat_test.lua` also provides a deterministic combat-credit
fixture. With native bots on adjacent walkable tiles outside a protection zone,
invoke it first without a member, then with an eligible native member:

```lua
local check = dofile("tests/lua/bot_progression_combat_test.lua")(bot, member)
addEvent(check, 1000)
```

It kills an ordinary Wolf through the combat API and checks actual kill XP;
it never grants experience directly. The optional member checks native shared
XP. Forced placement on a wall is deliberately avoided because combat correctly
rejects attacks against such a fixture.

The lifecycle checkpoint uses the existing player save manager and player
columns. It retains a queued bot until saving finishes, including a true logout
that releases the last game reference. Reconnection reuses pending state, and a
failed save keeps that state available for a later lifecycle or server-save retry. No progression is minted by the virtual
hibernation simulator, and no additional model requests are needed. As with
ordinary asynchronous saves, a process crash before the queued save completes
can lose the most recent unsaved progress.


## Complete character checkpoints at constant XP (#11)

`bot_persistence_no_xp_test.lua` and `tools/bot_brain/lifecycle_qa.py` exercise a
labelled, private Docker stack with its own database and no published ports.
The adapter refuses any server name other than `Canary lifecycle QA`. Its command
file exists only in that test container; normal game deployments do not load it.
Provide a copied/read-only OTBM and a QA build container containing matching
`/build/bin/canary` and `libbot_engine.so`. The harness never reads provider keys
or starts a model worker.

```sh
python3 tools/bot_brain/lifecycle_qa.py --create --world /path/to/copied-world.otbm
python3 tools/bot_brain/lifecycle_qa.py --action load
python3 tools/bot_brain/lifecycle_qa.py --action mutate
python3 tools/bot_brain/lifecycle_qa.py --action train
# Allow the real exercise-training timer to run, then inspect and stop it.
python3 tools/bot_brain/lifecycle_qa.py --action stop
python3 tools/bot_brain/lifecycle_qa.py --action hibernate
python3 tools/bot_brain/lifecycle_qa.py --action shutdown
```

Check fresh database rows, wait for process exit, start a new process and compare
skill tries, mana spent, storage and item charges via the Player APIs. Repeat with
normal/forced deactivation and reload. An existing backpack must survive activation;
bootstrap supplies apply to a missing bag. Native equipment selection for worn slots
is otherwise unchanged.

The conservative checkpoint saves the complete character at lifecycle boundaries,
not only when XP changes. A per-GUID serialized queue coalesces generations and
retains failed Players for reconnection and a later server-save retry. Four dedicated
workers use separate database connections, so long bot transactions do not monopolize
the dispatcher's connection or the general AI worker pool. `savePlayer` acknowledges
queueing only. Global/shutdown saves await captured completion results and report
failed characters instead of claiming a fully successful player save.

Global save captures and deduplicates online, engine-owned (including hibernated and
dying) and pending Players on the dispatcher. SQL workers receive strong references
and a position value; they never query an engine that can be unloaded. Position-only
virtual updates use the same per-GUID ordering as full saves. A hibernated character's
virtual login position must not be replaced with its stale physical tile. Storage
changes are acknowledged after COMMIT against the exact written delta; newer values
and failed writes remain dirty.

For failure/concurrency acceptance, install an UPDATE failure/delay trigger only in
the labelled disposable database, trigger two checkpoints with different storage and
charge values, verify immediate reactivation from the pending Player, remove the
trigger and run a global save. Compare a fresh database read and a new process.
Record save counts, capture/queue durations, dispatcher gaps and DB/CPU load for the
population being measured. A small fixture does not establish 997-bot overhead.
The full hot-reload Player handoff consumes this contract in #12/B.

### Inventory on first activation and restart

Load `local check = dofile("tests/lua/bot_loadout_test.lua")` in a disposable
server with native bots. Begin with a bot seed and a human character on a separate
account, each with zero `player_items` rows, plus a bot with just a saved store
inbox. Allow the normal first-boot migrations to save all three offline. Before
the native bots activate, call `check.offlineSeedMarker(guid, 0)` for the seed
and `check.offlineSeedMarker(guid, nil)` for the human and the inbox-only bot.
For a seed that started with zero rows in `player_items`, activate
it and run `check.seed(player)`. Save the string from `check.prepare(player)`
outside the process. After a normal shutdown, restart and restoration of the
same bot, run `check.restored(player, savedString)`. This compares equipped
slots, nested item paths, stack counts, exercise charges and the custom armor
description. It expects the equipped dwarven ring to be active after restoration.

For older inventories, seed only the store inbox in slot 11 and activate the
bot. Verify `check.legacy(player)`. Repeat with a 3355 helmet and no backpack
using `check.legacy(player, 3355)`. On two separate fresh knights from the
standard equipment catalog with space in the bag, run `check.upgrade(player, false)`
and `check.upgrade(player, true)`. Both cross the level-37 to level-38 weapon
change and repeat activation. The second case removes the old weapon's
provenance to exercise adoption of legacy catalog equipment.
Run `check.imbuedUpgrade(player, false)` and `check.imbuedUpgrade(player, true)`
on fresh knights to cover the level-55 giant sword and the level-58 upgrade.
The previous sword must remain in the bag with its imbuement and duration.
On another fresh knight, `check.fullBackpackUpgrade(player)` fills the main and
nested bags at level 37. At level 38 the old weapon stays equipped until the
fixture frees a slot, then the next activation completes the upgrade once.

## Integrated cast acceptance (#13)

`tools/bot_brain/test_cast_lifecycle.py` uses the labelled lifecycle stack and a
labelled `canary-lifecycle-qa-web` container on its private network, aliased `web`.
The web service must use only the disposable database and dummy credentials.
No host ports, provider keys or model workers are needed. `seed_human()` creates
an ordinary account/character (`Lifecycle Human`), separate from bot account 65000;
death/logout scripts intentionally treat the bot account differently.

The test-only bridge invokes real protocol login, Connection::close, release,
replacement/late release, Player broadcasting and viewer initialization. Connected
loopback sockets keep the genuine connection-loss guard active; a private test I/O
context controls their lifetime. Member access lives entirely in the fixture; no
product control API or authentication bypass is installed. The character-list probe
executes the native TCP serializer and reads its bytes over a loopback connection;
it does not replace a full client authentication/playtest.

```sh
python3 tools/bot_brain/test_cast_lifecycle.py
```

In the integrated Release build, all 30 selected native tests and 16 Lua startup
tests passed. Actual disconnect/release, late old release, viewer teardown, normal
logout, human death and recovery beyond the immediate retry limit converged in
the real HTTP login list. A delayed DELETE followed by a new start retained the
new publication. The shared-connection implementation blocked a dispatcher DB probe
for 2049 ms behind a 2000 ms DELETE; dedicated cast connections reduced the same
probe to about 200 ms, including the Docker/control round trip. This is a small
fixture measurement, not production throughput.

Additional #12 integration: initial missing library allowed normal human teleport,
speech, offline PM, administrative bot calls, native TCP cast listing/viewing and
actual XML/binary status requests with bot population reporting both off and on.
Restoring the matching library allowed explicit reload without process restart.
Selecting a hibernated bot's cast woke the same Player; a following reload retained
its runtime ID and connected viewer. These probes preserve production data.
