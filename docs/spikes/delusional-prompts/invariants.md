# Implicit invariants — prove them or find counterexamples (spike report)

## Method

The enumeration is the first-phase recon inventory (`invariants.tsv` with 154
rows in the phase scratch space), carried into this spike's schema
(`invariants.tsv`, 157 rows, columns `id category statement location bucket
evidence patch`; ids were normalized from the recon `I-x-y` dashes to the
`I_x_y` underscore form used by test names and patch files). Categories:
arithmetic, bounds, lifetime, ownership, ordering, single-writer, lua,
python, plus a new `cache` category for the spectator-cache rows that the
perf wave fixed mid-phase. The recon inventory itself came from an
archaeology sweep of 1,703 fix commits plus a targeted code sweep; how it was
built is documented in the recon notes, and I did not redo it.

What this run did with the carried rows:

- **19 rows are machine-checked in this run** by the 17 gtest cases in
  `tests/unit/invariants/` (executable `canary_invariants`): 13 counterexample
  tests (two of them also close a second inventory row each:
  `I_lua_getnumber_upper` and `I_own_unresolved_offers`) and 4 `Holds` tests
  (the charm-helper test covers part of `I_arith_charm_chance_direct_index`).
- **2 rows were decided by reading the code** without a machine check
  (`I_py_count_positive` argued from `learning.py`/`store.py`;
  `I_arith_charm_chance_direct_index`'s 8 raw indexing sites argued from the
  setter shape, with the helper itself machine-checked).
- **3 rows are new** from the perf wave's spectator-cache fix
  (`I_cache_spectators_list_range` with its three regression tests, snapshot
  release, cache equivalence).
- **133 rows are carried from the recon phase unchanged** (statement,
  location, evidence); only their status was mapped to the spike buckets
  (`suspected` rows could not be carried unchanged — all 11 were re-decided:
  10 against the code/tests above, and `I_sw_sql_not_on_dispatcher` kept
  `broken` exactly as the recon phase had confirmed it).

Excluded: the OTClient repository, datapack content conventions (data shape
is cited as evidence where it is the only thing holding an invariant), and
anything under `deployment/wsl`.

Bucket counts (157 rows): **enforced 85, argued 47, broken 16, checked 9**.
`broken` = a checked counterexample exists (16 rows, 12 patch files, 2
unpatched); `enforced` = a check/type/construction makes violation impossible
here; `checked` = a passing test elsewhere asserts it; `argued` = reasoning
only (the evidence column says what reasoning).

## Counterexamples (13 tested, 16 broken rows)

| id | invariant (short) | smallest failing input | user-visible consequence | patch |
|---|---|---|---|---|
| I_arith_transform_sentinel_65535 | substituting a transform preserves subtype/count with default newCount=-1 | stackable 65100 (count 100) → transform to other-market-category 65101: count becomes 255; charged (20 charges) → 65535 | stackable count silently drops to 255; charged items gain bogus 65535 charges on decay/alias transforms across categories | yes |
| I_arith_getcharmtier_offbyone | charm tier ids index inside charmsArray | charmId 27 == charmsArray.size() (enum_count+1): setCharmTier(27,7) writes past the array, read-back gives 7 | out-of-bounds write/read next to a live Player object on malformed charm data | yes |
| I_life_mutecount_map_unbounded | mute-escalation entries are eventually erased | 1 player muted once, then destroyed (logout): entry stays | every muted player leaks an entry and an escalation counter for process lifetime | yes |
| I_arith_mute_time_overflow | mute condition duration stays non-negative | muteCount 700 → ticks = -1851962296 | repeat offender gets a negative-duration mute condition (instantly expired), not a long mute | yes |
| I_arith_imbuement_secondary_pairing | imbuement split never clobbers a computed secondary | primary PHYSICAL 100 + secondary EARTH 40 + energy imbuement 25% → secondary ENERGY 25 | pre-computed elemental damage component silently vanishes in combat | yes |
| I_arith_decay_narrow_int32 | decay event delay is clamped, not narrowed | DURATION 2592000000 ms (30 days) → event scheduled at 50 ms | self re-arming 20 Hz wake loop for weeks (CPU churn, log spam) | yes |
| I_life_reconcile_unbounded_retry | market reconciliation terminates | reconcileMarketOffer(id, always-false resolve): 1 Hz task forever | dispatcher churn and a leaked unresolvedMarketOffers_ entry forever | yes |
| I_own_unresolved_offers | unresolved offers end resolved or erased | same input as above (entry only erased on success) | same leak, one row because the ownership gate is the same defect | yes (same patch) |
| I_life_dispatcher_threadslots | threads[getThreadId()] stays in bounds | capacity+2 fresh threads: ids reach pool_count+5 >= threads.size() | SIGSEGV minutes into boot when a new thread family first enqueues (documented 2026-06-11 incident) | **no** — clamping the index would make two threads silently share a slot; growing the registry needs synchronization on the dispatcher-loop sweep that iterates the slots (dispatcher.cpp:1143,1171) and would dangle the refs getThreadTask() returns; needs a maintainer redesign |
| I_life_zones_static_registry | zone registry drained at shutdown | 1 zone with 1 position; g_game().shutdown() → zonesByPosition non-empty | zone objects freed during static destruction, after logger/dispatcher teardown | yes |
| I_life_decay_static_retention | decay registry drained at shutdown | 1 enrolled item; shutdown → decayMap non-empty | shared_ptr<Item> owners released during static destruction; a dtor touching services is UB | yes |
| I_arith_lua_getnumber_truncate | getNumber clamps to T's range | Lua::getNumber<uint16_t>(70000) → 4464 | bindings silently accept garbage (amount 70000 becomes 4464) | yes |
| I_lua_getnumber_upper | upper side of the same helper | same test as above | same | yes (same patch) |
| I_bounds_nm_skipbytes | skipBytes keeps the position in the buffer | skipBytes(32767) twice from offset 8 → 65542 in a 65500 buffer; skipBytes(-5) → 1 | protocol reads misparse or walk before the payload; desyncs a session | yes |
| I_lua_skipbytes_binding | Lua skipBytes stays inside the message | networkMessage:skipBytes(20000) on a 3-byte payload → position 20008 ahead | scripts silently misparse packets (reads stay bounds-checked: misalignment, not memory unsafety) | yes |
| I_sw_sql_not_on_dispatcher | SQL never runs on dispatcher lanes | carried broken from the recon phase, not re-verified here | bank/house-auction reconcile can stall all lanes on SQL latency | **no** — moving SQL off the dispatcher is a threading-architecture change, not a minimal patch |

Patch status: 12 patch files at `docs/spikes/delusional-prompts/patches/`,
each independently applicable to the unpatched worktree (`git apply --check`
re-verified for all 12 after the final regeneration: all pass). Each was
verified in the private mirror: source fix + test rename applied, rebuilt, and
the renamed `Holds_` test observed passing with no other test changing status
(5 pass / 12 fail per single-patch run). With all 12 applied together in the
mirror, rebuilt and run once: `canary_ut` **412/412 passing** and
`canary_invariants` **16/17 passing**, the single failure being the
deliberately unpatched `KnownBroken_I_life_dispatcher_threadslots`. Patch
sizes: transform 39, getcharmtier 44, mutecount 34, mute_time 39, imbuement
35, decay_narrow 72, reconcile 98, zones 33, decay_retention 76, getnumber
53, skipbytes-core 88, skipbytes-binding 59 lines. None of the patches
changes a published interface: all fixes are inside method bodies except the
reconcile retry counter (a defaulted parameter on a private Game method) and
the new `Decay::drainForShutdown()` method (server-internal class); no
datapack, config key, protocol field or schema changes.

## Red-demos for the Holds tests

Each `Holds_` test was shown red by mutating the guard it guards in the
private mirror, rebuilding with `--no-sync`, and running the executable; the
mirror was restored by `sync` after each.

| test | mutation (before → after) | failing assertion |
|---|---|---|
| Holds_I_lua_money_gate_production | `data/libs/functions/functions.lua:307`: `money < 4294967296` → `money < 42949672960` | "production gate must reject money >= 2^32 (isValidMoney(4294967296) returned truthy)" |
| Holds_I_arith_charm_chance_helper_bounds | `src/io/iobestiary.hpp:39`: `if (tier < chance.size()) {` → `if (true) {` | "getChance must return 0.0 beyond the vector..." + "absurd tiers must also be rejected" (both EXPECT_DOUBLE_EQ fail) |
| Holds_I_lua_getnumber_negative_unsigned_zero | `lua_functions_loader.hpp:224`: `if (number < 0)` → `if (false)` | "negative input to an unsigned binding must yield 0, got 65531" and "got 4294967291" |
| Holds_I_lua_getnumber_default_missing | `lua_functions_loader.hpp:242`: `return defaultValue;` → `return getNumber<T>(L, arg);` | "missing optional argument must return the default, got 0" |

The harness of `Holds_I_lua_money_gate_production` was unfinished when this
run started (it always reported 0). Root cause: the production gate returns a
Lua **boolean** (`isNumber(money) and money > 0 and money < 2^32`), and the
helper read every return through `lua_isnumber` — false for booleans — so any
boolean collapsed to 0.0. The helper now reads the result by Lua type
(boolean → 1.0/0.0, number → passthrough); the file still loads in a plain
`luaL_newstate` + `luaL_openlibs` state with stub server globals, and the
test now passes against the real `functions.lua`.

The 12 renamed `Holds_` tests (formerly `KnownBroken_`) have an inherent red
demo: each one failed against the unpatched worktree (that is exactly the
`KnownBroken` state the coordinator's CI expects to fail), and passes only
with its patch applied. No additional mutation of fixed code was performed
for them.

## What is NOT covered

- The 8 raw `chance[tier]` indexing sites in game.cpp/monster.cpp are argued,
  not machine-checked: exercising them needs a booted combat fixture. Only
  the bounds-checked `Charm::getChance` helper has a test.
- `I_life_dispatcher_threadslots` is only observed indirectly (the id
  counter), by design: the test never performs the out-of-bounds
  `threads[id]` access itself.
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
