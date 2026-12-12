# Implicit invariants — prove them or find counterexamples (spike report)

## Current dispatcher checks

The [invariant runner](../../../tools/qa/check_invariants.py) requires all
four `InvariantDispatcherSlotsTest` cases. The original thread-slot
counterexample is now `Holds_I_life_dispatcher_threadslots`. It registers
more concurrent producers than the old fixed capacity and checks their
queues across dispatcher sweeps. The other cases exercise slot reuse,
replacement of a dispatcher at the same address and concurrent event IDs.
Every discovered invariant must pass.

The [catalog](invariants.tsv) now classifies 98 rows as enforced, 48 as
argued, 11 as checked and one as broken. The remaining open row concerns
SQL on dispatcher lanes. The original spike results below describe the
earlier implementation.

## Method

The enumeration is the first-phase recon inventory (`invariants.tsv` with 154
rows in the phase scratch space), carried into this spike's schema
(`invariants.tsv`, 158 rows, columns `id category statement location bucket
evidence patch`; ids were normalized from the recon `I-x-y` dashes to the
`I_x_y` underscore form used by test names; the last column names the commit
that fixed a row, or says why none does). Categories:
arithmetic, bounds, lifetime, ownership, ordering, single-writer, lua,
python, plus a new `cache` category for the spectator-cache rows that the
perf wave fixed mid-phase. The recon inventory itself came from an
archaeology sweep of 1,703 fix commits plus a targeted code sweep; how it was
built is documented in the recon notes, and I did not redo it.

What this run did with the carried rows:

- **19 rows are machine-checked in this run** by the 17 gtest cases in
  `tests/unit/invariants/` (executable `canary_invariants`): 11 `Holds_I_`
  regression tests of defects that are now fixed (the getNumber test covers
  two rows, `I_arith_lua_getnumber_truncate` and `I_lua_getnumber_upper`), 1
  `Holds_I_` contract test for the market reconcile loop (two rows:
  `I_life_reconcile_retry_until_answered` and `I_own_unresolved_offers`), 1
  original dispatcher counterexample and 4 `Holds`
  tests (the charm-helper test covers part of
  `I_arith_charm_chance_direct_index`).
- **3 rows were decided by reading the code** without a machine check of
  their own (`I_py_count_positive` argued from `learning.py`/`store.py`;
  `I_arith_charm_chance_direct_index`'s 8 raw indexing sites argued from the
  setter shape, with the helper itself machine-checked;
  `I_life_reconcile_unbounded_retry` re-decided as "not a defect", with the
  loop's real contract machine-checked under a new row).
- **4 rows are new**: 3 from the perf wave's spectator-cache fix
  (`I_cache_spectators_list_range` with its three regression tests, snapshot
  release, cache equivalence), and 1 from the review of this branch
  (`I_life_reconcile_retry_until_answered`).
- **133 rows are carried from the recon phase unchanged** (statement,
  location, evidence); only their status was mapped to the spike buckets
  (`suspected` rows could not be carried unchanged — all 11 were re-decided:
  10 against the code/tests above, and `I_sw_sql_not_on_dispatcher` kept
  `broken` exactly as the recon phase had confirmed it).

Excluded: the OTClient repository, datapack content conventions (data shape
is cited as evidence where it is the only thing holding an invariant), and
anything under `deployment/wsl`.

The original 158 rows included **97 enforced, 48 argued, 2 broken and 11 checked**.
The two broken rows at the time were `I_life_dispatcher_threadslots`
and `I_sw_sql_not_on_dispatcher`.
An `enforced` row has a guard in code or in the type system. A `checked` row
has a passing test elsewhere. An `argued` row records the reasoning in the
evidence column.

## Counterexamples (13 tested) and how each was resolved

| id | invariant (short) | smallest failing input | user-visible consequence | resolution |
|---|---|---|---|---|
| I_arith_transform_sentinel_65535 | substituting a transform preserves subtype/count with default newCount=-1 | stackable 65100 (count 100) → transform to other-market-category 65101: count becomes 255; charged (20 charges) → 65535 | stackable count silently drops to 255; charged items gain bogus 65535 charges on decay/alias transforms across categories | fixed, 725771e0e |
| I_arith_getcharmtier_offbyone | charm tier ids index inside charmsArray | charmId 27 == charmsArray.size() (enum_count+1): setCharmTier(27,7) writes past the array, read-back gives 7 | out-of-bounds write/read next to a live Player object on malformed charm data | fixed, 1a796f845 |
| I_life_mutecount_map_unbounded | mute-escalation entries are eventually erased | 1 player muted once, then destroyed (logout): entry stays | every muted player leaks an entry and an escalation counter for process lifetime | fixed, 5c1650c94 (behaviour change: the escalation restarts after a relog) |
| I_arith_mute_time_overflow | mute condition duration stays non-negative | muteCount 700 → ticks = -1851962296 | repeat offender gets a negative-duration mute condition (instantly expired), not a long mute | fixed, c31fdd09c |
| I_arith_imbuement_secondary_pairing | imbuement split never clobbers a computed secondary | primary PHYSICAL 100 + secondary EARTH 40 + energy imbuement 25% → secondary ENERGY 25 | pre-computed elemental damage component silently vanishes in combat | fixed, 778ae9ab5 (the weapon's own element stands; the imbuement is skipped) |
| I_arith_decay_narrow_int32 | decay event delay is clamped, not narrowed | DURATION 2592000000 ms (30 days) → event scheduled at 50 ms | self re-arming 20 Hz wake loop for weeks (CPU churn, log spam) | fixed, 55962c91b |
| I_life_reconcile_unbounded_retry | market reconciliation terminates (bounded retries) | reconcileMarketOffer(id, always-false resolve): 1 Hz task forever | dispatcher churn and a leaked unresolvedMarketOffers_ entry forever | **rejected as a defect**: see below |
| I_own_unresolved_offers | unresolved offers end resolved or erased | same input as above (entry only erased on success) | same leak, one row because the ownership gate is the same defect | re-decided with the row above; contract test 8c6c10d4e |
| I_life_dispatcher_threadslots | each live producer has a stable queue | more producers than the former pool size plus four | the first enqueue from a new thread could access an invalid slot | fixed by registering producers against stable queue addresses and reusing slots after producer exit |
| I_life_zones_static_registry | zone registry drained at shutdown | 1 zone with 1 position; g_game().shutdown() → zonesByPosition non-empty | zone objects freed during static destruction, after logger/dispatcher teardown | fixed, 149d73ca5 (script-created zones; map zones stay owned by the map) |
| I_life_decay_static_retention | decay registry drained at shutdown | 1 enrolled item; shutdown → decayMap non-empty | shared_ptr<Item> owners released during static destruction; a dtor touching services is UB | fixed, 8df3a43d4 |
| I_arith_lua_getnumber_truncate | getNumber clamps to T's range | Lua::getNumber<uint16_t>(70000) → 4464 | bindings silently accept garbage (amount 70000 becomes 4464) | fixed, c13f537e4 |
| I_lua_getnumber_upper | upper side of the same helper | same test as above | same | fixed by the same commit |
| I_bounds_nm_skipbytes | skipBytes keeps the position in the buffer | skipBytes(32767) twice from offset 8 → 65542 in a 65500 buffer; skipBytes(-5) → 1 | protocol reads misparse or walk before the payload; desyncs a session | fixed, cbf27b9a4 |
| I_lua_skipbytes_binding | Lua skipBytes stays inside the message | networkMessage:skipBytes(20000) on a 3-byte payload → position 20008 ahead | scripts silently misparse packets (reads stay bounds-checked: misalignment, not memory unsafety) | fixed, 2a6d92cad |
| I_sw_sql_not_on_dispatcher | SQL never runs on dispatcher lanes | carried broken from the recon phase, not re-verified here | bank/house-auction reconcile can stall all lanes on SQL latency | **no** — moving SQL off the dispatcher is a threading-architecture change, not a minimal patch |

## Resolution on this branch

Eleven of the twelve fixes are one commit each, and the test of each was red
before its fix. None changes a published interface except the new
`Decay::drainForShutdown()` method (server-internal class); there are no
datapack, config key, protocol field or schema changes. Four differ from the
patches the spike wrote:

- **The retry cap for the market reconcile loop was rejected.** A resolve
  reports false only while the database cannot answer. The players of an
  uncertain fill are flagged pending, that flag is cleared only by a
  successful resolve, and while it is set the save manager refuses to save
  them. A loop that gives up after five attempts would leave those players
  unsavable until a restart, which is the expected outcome of a database
  outage longer than five seconds. The loop stays as it was; commit
  8c6c10d4e pins the contract instead (the offer stays unresolved while the
  database cannot answer, the first answer releases it).
- **The mute duration is computed in 64 bits end to end**, where the patch
  only clamped the milliseconds; the seconds themselves wrapped in uint32 at
  muteCount 29308. The message reports the duration that is applied.
- **The Lua `skipBytes` binding sets the position directly** and limits a
  forward skip to the unread bytes. The patch routed its result back through
  `skipBytes(int16_t)`, which narrows a large rewind again.
- **`Lua::getNumber` also reads NaN as the type's zero.** Converting NaN to
  an integer is undefined, the same defect family as the truncation.

The tests were also corrected where they relied on the order of the run:
three of them build a `Player`, and building one reads `Item::items` for an
id the bare test process does not hold, which is defined only because an
earlier fixture had grown the list. Each fix commit was then applied on top
of the previous one in the mirror, rebuilt, and its test run on its own:
all twelve passed. The original run recorded 16 of 17 invariant tests
passing and 410 unit tests passing. The dispatcher failure from that run
is covered by the current required checks above.

The patch files the spike left under `patches/` are removed with the fixes
they carried; the one that remains is the performance experiment that was
not taken (see `perf.md`).

## Red-demos for the Holds tests

Each `Holds_` test was shown red by mutating the guard it guards in the
private mirror, rebuilding with `--no-sync`, and running the executable; the
mirror was restored by `sync` after each.

| test | mutation (before → after) | failing assertion |
|---|---|---|
| Holds_I_lua_money_gate_production | `data/libs/functions/functions.lua:307`: `money < 4294967296` → `money < 42949672960` | "production gate must reject money >= 2^32 (isValidMoney(4294967296) returned truthy)" |
| Holds_I_arith_charm_chance_helper_bounds | `src/io/iobestiary.hpp:39`: `if (tier < chance.size()) {` → `if (true) {` | "getChance must return 0.0 beyond the vector..." + "absurd tiers must also be rejected" (both EXPECT_DOUBLE_EQ fail) |
| Holds_I_lua_getnumber_negative_unsigned_zero | `lua_functions_loader.hpp:235`: `if (number < 0)` → `if (false)` | "negative input to an unsigned binding must yield 0, got 65531" and "got 4294967291" |
| Holds_I_lua_getnumber_default_missing | `lua_functions_loader.hpp:266`: `return defaultValue;` → `return getNumber<T>(L, arg);` | "missing optional argument must return the default, got 0" |

The harness of `Holds_I_lua_money_gate_production` was unfinished when this
run started (it always reported 0). Root cause: the production gate returns a
Lua **boolean** (`isNumber(money) and money > 0 and money < 2^32`), and the
helper read every return through `lua_isnumber` — false for booleans — so any
boolean collapsed to 0.0. The helper now reads the result by Lua type
(boolean → 1.0/0.0, number → passthrough); the file still loads in a plain
`luaL_newstate` + `luaL_openlibs` state with stub server globals, and the
test now passes against the real `functions.lua`.

The 11 renamed `Holds_I_` tests (formerly `KnownBroken_`) have an inherent red
demo: each one failed against the unfixed worktree, which is exactly the
`KnownBroken` state, and passes only with its fix applied. No additional
mutation of fixed code was performed for them. The contract test
`Holds_I_life_reconcile_retry_until_answered` guards a loop that this branch
did not change, so it has no red demo of its own.

## What is NOT covered

- The 8 raw `chance[tier]` indexing sites in game.cpp/monster.cpp are argued,
  not machine-checked: exercising them needs a booted combat fixture. Only
  the bounds-checked `Charm::getChance` helper has a test.
- A sibling of the transform sentinel is left as it is: the deplete branch of
  `Game::transformItem` still hands `Item::transform` its default count when
  a charged item turns into its decay target. No item of the shipped catalog
  (`data/items/items.xml`: 126 items with charges, 48 with a decay target,
  none with both) reaches it.
- The original dispatcher probe observed only the thread ID counter.
  Its replacement exercises real enqueue and sweep operations.
- The 133 carried rows are as they were in the recon phase; their `argued`/
  `enforced`/`checked` statuses were not re-verified line-by-line in this
  run. In particular `I_sw_sql_not_on_dispatcher` stays a recon-phase
  counterexample without new evidence.
- Python rows are carried from the recon phase; only `I_py_count_positive`
  was re-decided (by code reading — `deployment/brain` belongs to the
  brain-properties spike).
- Nothing outside `src/`, `data/libs/functions/functions.lua` (red-demo
  only, in the mirror) and the owned test/doc paths was touched.

## On "prove"

Nothing in this report is machine-checked proof; "proved" is not used for
anything here. Counterexamples are checked (a test fails on the current
code), and the patched side is checked the same way — but a passing test is
not a proof. One group here genuinely could be proved: the pure integer
money/market arithmetic guards — `I_arith_mkt_price_ceiling`,
`I_arith_mkt_accept_overflow_guard`, `I_arith_mkt_seller_balance_guard`,
`I_arith_mkt_coins_guard`, `I_arith_addcoins_chunking`,
`I_arith_addmoney_decomposition` — are small integer functions over uint64
where the property "no overflow, exact decomposition" is decidable for all
inputs. A bounded model checker (CBMC on the extracted functions) or an SMT
encoding (Z3) would settle them mechanically; neither tool is wired into
this repo's gates today. The production Lua money gate is likewise a pure
function over a partition small enough to test exhaustively
(negative / non-numeric / 0 / 1 / 2^32-1 / 2^32 / float dust), which the
production-file test now samples but does not exhaust.
