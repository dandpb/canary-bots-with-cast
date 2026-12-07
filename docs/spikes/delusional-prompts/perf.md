# perf — "make this 100x faster"

Spike deliverable for the first ask. Everything below was measured on the
spike machine (WSL, 16 hardware threads) with a 350-bot server built from
the spike branch; the numbers are thread-CPU times from `/proc`, `perf`
samples of the dispatcher thread, and the benchmarks in `tests/bench`. The
recon notes it was built on (`baseline-profiles.md`, `gates-baseline.md`)
stayed with the spike branch `spike/delusional-prompts`.

**What this branch carries.** Wave 2a, the spectator cache correctness fix,
is here with its regression tests and both benchmarks. Wave 1, the
navigation snapshot optimisation, is only on the spike branch: it was
measured on the spike tree and was not re-validated for this one, so the
navigation benchmark here measures the unoptimised capture. Wave 2b was not
taken on either branch.

## Ledger

- **Ask**: "make this 100x faster".
- **Baseline**: the server under three load regimes, dispatcher share of one
  core (median of 120 s windows):

  | regime | whole server | dispatcher thread |
  |---|---|---|
  | 350 bots, all hibernated | 0.6% | — |
  | light (mostly hibernated, real hibernation monitor on) | 3.4% | 3.0% |
  | heavy (monitor off in the rig's private copy, all 350 awake) | dispatcher + 3 points | 49–57% quiet machine, up to 72% under compile load |

  Dispatcher profile, self time, light regime: `Monster::updateTargetList`
  13.0%, `unordered_map::operator[]` from `BotEngine::virtualTick` 6.4%,
  `Spells::getInstantSpell` 4.9%, `Game::updateForgeableMonsters` 3.8%.
  Heavy regime (18,049 samples): `Spectators::getSpectators` 7.0% (+ `find`
  0.6%), `Monster::updateTargetList` 5.0–5.6%, `botJitterPath` 4.1–5.0% (+
  A* node tables 3.3%), `MapCache::getOrCreateTileFromCache` 4.1–4.6%,
  `Tile::queryAdd` 3.9–4.7%, `shared_ptr` release 3.5–7.2%, Lua GC 1.5%.
- **Floor**: the profile is flat. The largest item is 7% of the thread, so
  deleting it outright buys at most 1.08x on that thread and 1.08x on the
  server's 0.75 cores; 100x would mean removing 99% of everything. The
  server's wall-clock behaviour is bounded by its tick (bot tick 100 ms,
  creature think 1 s), not by CPU. The honest deliverable is the speedup of
  each hot path, its share, and what that arithmetic allows.
- **Actual**: wave 1 (navigation snapshot) 8.3–11.9x on its benchmark,
  3.06% → 1.28% of the dispatcher under real load. Wave 2a (spectator cache,
  correctness): three defects fixed. Wave 2b (spectator cache, per-area
  invalidation): 2.5–3.1x per cached find on its benchmark under light
  churn, and on the real rig it cost about half again the dispatcher CPU.
  It is not on the branch.
- **Blocked / not done**: the per-step tile work and the bot path jitter
  (below); the light-regime targets were never revisited after the heavy
  regime became the reference.

## Wave 1 — navigation snapshot refresh (`df016e289`, spike branch only)

- **Algorithmic**: any occupancy change in a sector made the next reader
  rescan all 32×32 cells of that sector. The sector now records changed
  cells in a bitset under the same mutex as the revision bump, and the
  refresh reads back only those cells.
- **Benchmark** (`tests/bench/navigation`): 8.3–11.9x on the refresh.
- **Real load**: `Map::getOrBuildNavigationSector` fell from 3.06% to 1.28%
  of the dispatcher (back-to-back 60 s profiles, 350 awake bots);
  `markNavigationOccupancyChanged` 0.02% in both.
- **Whole thread**: A-B-A of the dispatcher gave 54.08 / 53.35 / 48.75% of a
  core. The arms differ by more than the effect (about 2 points), so the
  thread-level gain is not resolvable by that method.
- **Soak**: no errors over ~20 min per arm; `NAV_WEDGED` counts comparable
  (80 / 57 / 83).
- **Mutations**: 4 of 5 killed by the property tests; switching the
  optimisation off is an equivalent mutant that only the benchmark sees.

## Wave 2 — the spectator cache

One cache entry per query center, each holding up to eight lists (four
creature types × floor / multifloor). Before: any creature entering or
leaving a tile wiped the whole cache.

### 2a. Three ways to be served the wrong creatures (`97fcbf667` on this branch)

Found while reading the cache before changing it; all three predate the
spike and each was red before its fix:

1. a wider request grew the entry's range, but only the requested type was
   rescanned — the other types kept narrower lists and served them to later
   wider requests;
2. with the entry already wide, a narrow request that first scanned its type
   stored a narrow list, served to the later wide request of that type;
3. an all-creatures request skipped the distance filter altogether
   (`|| (!onlyPlayers && !onlyMonsters && !onlyNpcs)` in `checkCache`) and
   was handed the whole list.

Under the global wipe the stale window lasted until the next step anywhere
on the map; per-area invalidation would have widened it. The fix: a list is
stored only when it spans the entry's whole range, lists are dropped when
the range grows, every serve filters by distance.

### 2b. Per-area invalidation instead of the global wipe

- **Algorithmic**: a creature step invalidated every cached snapshot on the
  map. Now each entry registers itself in a 32×32-tile region-block index
  under every block its coverage reaches (viewport ± margin, with the
  multifloor parallax shift), and a tile change walks one block's
  registrations. An invalidated entry keeps its registration and drops its
  lists — which releases the creatures it owned, as the wipe did — and is
  rescanned in place by the next query at its center. A still-invalid entry
  met again by a tile change is pruned, so busy tiles do not accumulate
  shells; registrations carry the entry's serial, so a stale one is dropped
  on sight. Two earlier shapes were measured and discarded: erasing entries
  eagerly (each miss then paid ~6 index writes: 2.28x / 1.61x / 0.93x at
  1 / 4 / 16 steps per round) and marking dirty without pruning (shells
  accumulate).
- **Benchmark** (`tests/bench/hotpaths`, `SpectatorsBench.FindUnderChurn`;
  144 creatures on 96×96 tiles, 16 query centers, 48 finds per round, median
  of 9 batches × 5 alternating old/new runs, thread-CPU ns per find):

  | steps between rounds | old (global wipe) | new | speedup |
  |---|---|---|---|
  | 0 | 73 | 76 | 0.97x |
  | 1 | 305 | 123 | 2.47x |
  | 4 | 332 | 203 | 1.63x |
  | 16 | 377 | 376 | 1.00x |

  The ceiling is the scan-to-hit ratio (about 4.6x here) and the hit rate:
  one step invalidates the 16.5% of entries whose 39×39 coverage holds that
  tile, so after 16 random steps 95% are stale and the index walk is paid
  for nothing. A single later run of the final shape, under compile load,
  read 3.10x / 1.54x / 0.88x. The benchmark keeps 16 fixed centers that are
  queried over and over; the server does not.
- **Real rig** (350 awake bots, both binaries in one session):
  - Dispatcher CPU, medians of 120 s windows: 71.5% of one core against
    47.0% for the binary without the change on a quiet machine, and
    83–86% against 56–66% under compile load. Machine load inflates the
    thread's CPU time by up to 40%, so only windows under the same load
    compare; the profiles below do not depend on it.
  - Dispatcher profile, self time: spectator code went from 3.75% of the
    thread (`getSpectators` alone) to 25.5% — `entryCoversTile` 15.4%,
    `invalidateTile` 6.1%, `getSpectators` 4.0%. The hottest function of
    the whole dispatcher became the coverage test.
  - Why: in a hunting area hundreds of cached entries cover the same tile,
    so every creature step tests all of them, and the population steps
    constantly. The scans it was meant to save were worth 4–7% of the
    thread at most; the walk cost 21%.
  - Health was the same in both arms (`NAV_WEDGED` 81 vs 109,
    `PROCBOT_SLOW` 3675 vs 3876); the per-area arm logged 3 errors in 20
    minutes whose text was not kept, the other none.
- **Tests**: `tests/unit/game/spectators_cache_test.cpp`, six cases: the
  equivalence test (cached result equals a fresh scan after every mutation
  of a seeded sequence, nine type/range/floor combinations per center), the
  three regression cases of 2a, the lifetime case (a creature that leaves
  its tile is not kept alive by the cache) and range growth. They hold on
  the branch with the global wipe and were the acceptance tests of the
  per-area code while it existed.
- **Decision**: not kept. On the rig the change cost far more than it
  saved, for a reason the benchmark could not show. The implementation is
  kept as `patches/perf-spectators-per-area.patch` (237 lines against
  `1919729c1`, applies cleanly) next to the benchmark that measured it, so
  the result can be reproduced. Its own mutations were not replayed: it was
  dropped after the rig measurement.

## What was not done

- **Per-step tile work** (`getOrCreateTileFromCache` 4%, `Tile::queryAdd`
  4%): constant-factor territory (locks, `shared_ptr` traffic);
  `MovementTilesBench.StepTileWork` exists to measure a change, none was
  made.
- **`Monster::updateTargetList`** (5%), **`botJitterPath`** (4–5%) and the
  A* node tables (3%): each is several percent of the thread at best.
- **Light-regime targets** (`getInstantSpell`, `updateForgeableMonsters`):
  under 0.5% in the heavy regime; untouched.

## Whole-server arithmetic

- Navigation snapshot: 1.8 points of the dispatcher thread, measured.
- Spectator scans: 3.75–7.0% of the thread depending on what the bots are
  doing. That is the ceiling for any cache work there; the one design tried
  spent 21 points to collect part of it. A design that could collect it has
  to cost nothing per creature step (a per-block change counter checked on
  serve, not an index walked on every step); it was not built, because the
  prize is at most 1.07x on one thread.
- Everything else in the profile is 6% or less per function and is the
  game itself: path finding, tile queries, `shared_ptr` traffic.
- Sum of both waves on the dispatcher thread: about 2 points of 50. The
  thread-level A/B cannot see it. Per hot path: 8–12x and 2.5–3x on the
  benchmarks. "100x": the server is not CPU-bound (0.75 of 16 cores) and
  its behaviour is tick-bound; the largest single function is 7% of one
  thread.
