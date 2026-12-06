# Bug families: every fix commit 2021-2026, clustered by violated invariant

One row per bug family in `bug-families.tsv`, next to this file. Every commit
behind them is in `fix-commits.tsv`: one line per commit with its slice, family,
hash, date, author, subject, files changed, whether the fix shipped a test, the
guard's location and the confidence of the classification. The work was done in
five recon slices (`arch-1` .. `arch-5`), each classifying its period's fix
commits into families named `F-...` for the invariant the bugs violated; this
document merges them. The periods are disjoint:
arch-1 covers 2021-01..2023-06, arch-2 the second half of 2023, arch-3 2024,
arch-4 2025-01..2026-03, arch-5 2026-04..2026-12. The same family id can appear in
several slices; those were merged into one row with the commit counts summed.

A family is not a file or a subsystem: it is one broken promise that several
different commits broke in several different years. Example: `F-cooldown-timer-
contract` collects every fix where a cooldown/timer was refreshed or skipped when
it should not have been, in game.cpp, in Lua action scripts and in the spell
cooldowns; the property that pins the whole family is "a failed or repeated action
never advances its cooldown clock". Tests should be clustered by that promise,
which is why the table is keyed by family id and not by file.

- 249 families cover 1703 classified fix commits, 2021-04-28 to 2026-12-01.
- Confidence: `diff-read` means the recon agent read the patch; `subject-only` means
  subject and file stat only (1110 of 1703 commits). Families with a majority of
  subject-only commits carry a low-confidence note in the TSV.
- arch-5 verified 10 cherry-pick twin pairs (same patch-id committed twice); where a
  family contains both twins the row note says so, and its commit count double-counts
  that fix.
- Guards prefixed `fix-touched:` in arch-5 come from the commit's file stat, not from
  a verified read of today's tree; treat those guard locations as unconfirmed.
- Where a slice's notes say nothing for a field, the column says `unknown` (10
  families have no invariant sentence in any slice; 16 have no property sketch).

## Columns

- `areas` — from the files each commit touched: `src/`+`tests/` -> cpp,
  `data-otservbr-global/`/`data/`/`data-canary/`/`tools/bot_brain/*.lua` -> lua,
  `deployment/brain/` and other `deployment/**/*.py` (and `tools/bot_brain/*.py`) ->
  python, `.github/`/`cmake/`/`CMakeLists.txt` -> ci, everything else -> other.
  651 commits recorded only a file count in the slices; their real files were read
  with `git show --name-only` in this worktree, so areas come from the actual diff.
- `commits` — fix commits in the family, summed over slices (rows, not unique patches).
- `test_today` — `yes` only if a test file in the current tree references the guard's
  file or identifier (checked by searching every test file in the worktree), or the
  notes name an existing test that drives it; `partial` when the fix shipped a test or
  an adjacent behavioral test exists but nothing references this guard; `no` otherwise.
- `harness` — where a property test for the invariant could run: `canary_props` (the
  C++ property suite in `tests/unit/properties/`), `canary_ut` (existing C++ unit
  suite to extend), `lua_standalone` (`tests/lua/` under luajit), `brain_pytest`
  (`deployment/brain/tests/`, no hypothesis allowed), `integration_only` (needs a
  database, a booted server, the real map or the CI runner), `not_testable` (a policy
  or human process).
- `note` — merged slices, divergent invariant phrasings, guard disagreements, twin
  pairs, low confidence, harness ambiguity.

## Counts

Families per area (a family may span several; 158 span more than one):
- cpp: 208
- lua: 167
- python: 29
- ci: 11
- other: 27

Families per harness:
- canary_props: 142
- canary_ut: 10
- lua_standalone: 65
- brain_pytest: 15
- integration_only: 15
- not_testable: 2

Test coverage today: 52 yes, 93 partial, 104 no (of 249 families).
206 rows carry at least one note; 141 are majority subject-only.

## The thirty largest families

- `F-ci-build` — 149 commits, 2021-04-28..2026-11-21 — The project compiles and CI passes on all declared platforms/toolchains (windows/linux, vcpkg baseline, asio migration, PCH): build config errors are treated as defects.
- `F-null-optional-check` — 51 commits, 2021-05-07..2026-09-10 — For all creature/spectator/item lookups that can return null (dead creatures, logged-out players, missing tiles, corpse id 0), every dereference site checks nullity first: no crash regardless of what died or despawned concurrently.
- `F-protocol-packet-encode-decode` — 44 commits, 2021-09-19..2026-10-07 — every client-version branch reads/writes the same fields in the same order (pairing), and enum values cast to wire types fit.
- `F-combat-formula-range` — 29 commits, 2021-12-05..2025-03-20 — for all combat sources, damage type/range/blocking flags agree with the weapon/spell data — elemental imbuement only applies to physical primary damage; area runes do not block; paralyze strength comes from data; party exp split sums to the kill's exp.
- `F-store-offer-contract` — 29 commits, 2022-03-20..2026-11-02 — every store offer references an existing type (mount/outfit/item), and store-inbox items move only to legal destinations (house tile).
- `F-lua-content-item-identity` — 26 commits, 2024-01-22..2024-11-21 — every item id/attribute referenced by scripts and NPCs exists in items.xml with the expected semantics (garlic bread 8194, explosive present, yellow pillow, bolt ids, looktypes, message types).
- `F-lua-nil-guard` — 26 commits, 2021-05-31..2024-12-31 — for all Lua callbacks receiving optional C++ objects, nil is checked before method call — storage keys nil-rejected, guild war/bestiarary/destroy callbacks nil-safe.
- `F-lua-binding-userdata` — 23 commits, 2022-04-24..2025-09-03 — every Lua binding validates userdata type and lifetime; shared_ptr userdata survive GC until last use (no double __gc destruction); inheritance-derived class names resolve to the right metatable.
- `F-lua-content-misc` — 23 commits, 2024-01-23..2024-12-31 — assorted datapack behavior corrections (spell conditions, field display, wild growth, magic wall on invisible, modal window names, foods, world changes, offline training messages, achievements).
- `F-action-script-mechanics` — 21 commits, 2025-01-27..2026-01-26 — quest/item action scripts (levers, boss rooms, reward picking, wrap/unwrap ownership, special-tile messages) execute their intended state transition exactly once and only in the intended world state.
- `F-content-boss-mechanic` — 21 commits, 2023-07-12..2023-12-28 — boss/quest mechanics fire in scripted order (levers, transforms, timers, access, cooldowns).
- `F-content-item-attributes` — 21 commits, 2025-01-20..2026-02-19 — item definitions match design (ids, attributes, descriptions, loot tables, starting items, floor-change ramps, water bucket ids).
- `F-money-input-validation` — 21 commits, 2023-09-03..2026-11-02 — economic transactions conserve value — market fees charged correctly for any price, offer counts/tiers within limits, stash withdrawal bounded by stock, no path duplicates or creates items/coins (inbox/market clone, gamestore exploit, lootmonger remote trade, exp boost price/value checks).
- `F-quest-storage-contract` — 21 commits, 2025-01-09..2026-02-19 — for every quest, progress storages are read/written with the exact keys/values/stages declared by the quest design; a stage-N read implies stages <N completed; missing reward objects are nil-checked.
- `F-logic-copy-paste-variable` — 19 commits, 2023-07-10..2026-11-02 — sibling implementations of the same formula (spell bonuses, wheel augs, charm handlers, boss logs) use their own values/variables, not a neighbor's.
- `F-lua-content-quest-revision` — 19 commits, 2024-02-14..2024-12-31 — for every quest, storage keys referenced by its scripts exist in the central Storage table (renamed to Storage.Quest.U<version>_...) and quest logs count the right kill/storage.
- `F-combat-component-mismatch` — 18 commits, 2022-04-22..2026-11-02 — the combat pipeline applies a damage/effect to exactly the component the origin implies — single-target strikes hit only the target; area runes in no-pvp evaluate the whole stack; field (none) damage never maps to combatType 255; PvP-zone death follows loss rules; wall/field runes block consistently.
- `F-content-quest-npc` — 18 commits, 2023-08-21..2023-12-15 — npc/quest content (shops, exchanges, destinations, outfits) behaves per its table.
- `F-content-script-batch` — 17 commits, 2023-07-26..2023-12-17 — all datapack scripts parse and register without warnings.
- `F-lifetime-use-after-free` — 17 commits, 2023-01-17..2025-11-17 — For every raw pointer/reference to a Creature or Item, the pointee outlives the use: removal from target lists, loot containers, and reward maps happens without touching freed memory (reference counted or weak_ptr-locked first).
- `F-content-wrong-reference` — 16 commits, 2023-07-29..2023-12-17 — every datapack id/name/position reference points at the intended entity.
- `F-data-item-attributes` — 16 commits, 2022-03-09..2023-06-26 — Every equipment item declares the attribute set (slot, level, vocation, attack/defense) consistent with its class; unscripted equipment gets its move/equip behavior from data, not ad-hoc Lua.
- `F-lua-quest-data` — 16 commits, 2026-04-26..2026-10-17 — unknown.
- `F-persistence-schema-migration` — 16 commits, 2023-08-22..2026-11-29 — for every database created by any historical schema version, applying migrations in filename order converges to the current schema without duplicate column/key errors; idempotent re-run.
- `F-lifetime-deferred-callback` — 15 commits, 2023-07-17..2026-11-05 — for every callback scheduled via addEvent (C++ dispatcher or Lua), the captured this/player/client/zone reference must be validated-or-cancelled at execution time; no callback may dereference a freed or logged-out object.
- `F-lua-script-lifecycle` — 15 commits, 2022-04-22..2026-04-30 — reload resets all derived state (monster types, events, globals) or scripts re-register idempotently.
- `F-bestiary-accounting` — 13 commits, 2023-07-24..2023-12-11 — for every kill, bestiary/bosstiary counters increase by exactly the configured increment (never cumulatively, never for summons, never twice per party), and race/class ids map to the right monster.
- `F-imbuement-contract` — 13 commits, 2022-03-09..2023-12-30 — For every imbuement application, the target slot is empty (no duplicate imbuement), the timer starts immediately, decays in real time across sessions (not on unequip/backpack), prices come from theXML, and the item cannot be moved while the imbuement window is open.
- `F-bot-navigation-pathfinding` — 12 commits, 2026-06-12..2026-11-22 — for every accepted navigation objective, the planner reports truthfully — a bounded search that stopped on budget is "unfinished", not "unreachable"; a walk reported as in-progress has actually started (floor-change state machine armed); a planned leg ends only at its terminal waypoint; progress clocks re-arm while the bot approaches; hop depth is bounded (now 16) but cost always bounded by the settle budget and per-tick deadline.
- `F-data-item-id-conversion` — 12 commits, 2021-08-24..2023-06-30 — Every data-side reference uses clientIds consistently with serverId conversion (rope, vial, arrows, corpse ids, rune ids); no script increments or conflates server id with client id.

## The floor: what no automated test can pin

The honest deliverable of "turn every fixed bug into a property test" is bounded by
four kinds of family in the table:

1. Policies and human processes (2 families marked `not_testable`). These fixes
   changed how people decide things — release validation steps, QA evidence rules,
   bug-report etiquette, operational runbooks. A machine cannot hold the invariant
   because there is no code whose behavior could violate it; at best a linter can
   check a document's shape.
2. Environment-bound behavior (15 families marked `integration_only`). These need a
   real MySQL/ClickHouse, a booted server, the real map or a GitHub runner. A property
   suite could state the invariant, but it cannot run in the fast in-repo gate; it
   becomes an integration test that runs rarely, which is a different (weaker) kind of
   guard. CI/build fixes additionally depend on toolchains this repo does not control.
3. Unsynchronized concurrent interleavings (25 `canary_props`/`canary_ut` families
   whose invariant is about thread interleaving or object lifetime). A deterministic
   seeded test can model specific schedules, but proving "no interleaving breaks
   this" needs TSAN/ASAN oracle runs, which are not part of the repo's green gate.
4. Statistical and subject-only families. RNG-behavior properties (proc rates, loot
   factors) hold only in expectation; a fixed-seed test pins the generator, not the
   bias it guards against. And the 141 majority-subject-only families were never
   diff-read: their guard locations are unverified guesses from commit subjects, so a
   test written from this table could easily pin the wrong thing.

Everything else — the pure-function invariants of arithmetic, bounds, contracts,
parsing, movement rules, Lua datapack behavior and Python worker logic — is testable
in the fast suites, and the `property` column states the property that would pin it.
The catalog is recon-grade: every `test_today: no` row is an opportunity, every
`yes` row still deserves a red-demo against the pre-fix revision before it counts as
a property test.

## What to distrust in this table

1. The subject-only rows. 1110 of 1703 commits were never diff-read; for arch-5 the
   guard column even marks those guesses with `fix-touched:`. A guard written from a
   commit subject can point at a file the fix merely touched, not the place the
   invariant lives today. 141 families are majority subject-only.
2. `test_today: yes`. It means a test file in the tree mentions the guard's file or
   a function named in the guard — not that the test states this family's invariant.
   `partial` can also hide real coverage phrased unusually. Treat both columns as
   leads, and read the named test before trusting either.
3. The big grab-bag families. `F-ci-build` (149), `F-null-optional-check` (51),
   `F-protocol-packet-encode-decode` (44) and their kin each merge dozens of distinct
   defects under one umbrella invariant; the property column necessarily blurs. When
   slices phrased the same id differently (for example `F-arith-overflow-underflow`
   means id-space collisions in 2023 and slot/packet arithmetic in 2025), the note
   column flags it — read the note before writing a test for a merged row.
4. Twin-inflated counts. arch-5 cherry-picked its own fixes between branches; 8
   rows double-count a fix because both patch-id twins are rows. The note marks them.
5. Near-duplicate ids kept separate. 39 ids look like a split of another id
   (`F-npc-dialog-state` vs `F-npc-dialogue-state`, `F-reentrancy` vs
   `F-reentrancy-loop` vs `F-reentrancy-teleport-loop`, `F-concurrency-race` across
   slices...). The brief said do not invent merges, so they stay separate; the note
   names the twins so you can test them together or confirm they truly differ.
