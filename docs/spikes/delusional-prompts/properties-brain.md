# properties-brain — every fixed Brain bug family as a property test

Ask: "turn every bug we've ever fixed into a property test", for the Python
worker (`deployment/brain/`). Input: the fix commits under
`deployment/brain/` (`fix-commits.tsv` in this folder) and the merged
catalogue `bug-families.tsv` next to it.

## Ledger

- **Ask**: one property suite over the Brain, every arch-5 family either
  covered by a red-proven property or explicitly accounted for.
- **Baseline**: branch tip before this spike — brain pytest 1057 passed,
  fixture pytest 171 passed, ruff + format + strict mypy clean.
- **Floor**: every pure invariant the slice records can be red-proven with a
  seeded generator (no `hypothesis`); async fault-injection families
  (cancellation at arbitrary await points, Docker interleavings) cannot be
  proven by pure-function properties — they are bounded by the existing
  example-based suites and are listed as not covered.
- **Actual**: 11 property files + 1 generator helper, 44 property tests, all
  red-proven by 25 distinct source mutations in the private mirror; full
  property sweep runs in ~9 s; brain 1101 passed, fixture 171 passed, lint
  clean, and the mirror overlay shows only this agent's files.
- **Blocked**: nothing blocking; the uncovered families are recorded below
  with reasons.

## What the coordinator verified

The agent that wrote this area was stopped by a runtime crash before handing
over. Independently of its records: the whole brain suite on the rebuilt
tree gave 1100 passed and 1 failed, and the failure is outside the property
files: `test_benchmark_worker.py::test_benchmark_does_not_complete_with_an_unconfirmed_tail[pending_tail]`,
a timing test that failed twice when its run began under a heavy compile
load and passed in 28 s on a quiet machine, on this branch and on an
untouched checkout of `main`. Ruff check, ruff format and strict mypy are
clean. Two of the 25 mutations were replayed (hiatus cap, retreat distance):
both turned their property red as recorded. The other 23 are the agent's
records.

## Method

`tests/property_generators.py` is the only helper: a `SeededCase` carrying a
seed, its `random.Random` and `fail()`/`check()` which embed `[seed=N]` in
every assertion message, plus boundary-biased draws (zero, one, max, one past
max, negative, empty, duplicates, shuffled order). Shrinking is not needed —
a failing message replays exactly via its seed. Each red-demo applied one
mutation to `$SPIKE_BUILD_ROOT/tree/deployment/brain/src/...` (never the
worktree), re-ran the target file, and restored with `sync`.

## Families covered

### F-bot-retreat-hiatus (4 commits: e02fe7730/fb86bcce0, 059a73a21, 13b6aefec, b151f78dd paren fix)

- `test_property_bandit.py` — arm statistics: counts increase exactly one per
  learned reward and means stay in [0,1] for any reward sequence including
  rejected edges (−1, 1.5, ±inf, NaN) (`learn_bound`); a learned-bad arm is
  still sampled and no four consecutive proposals repeat despite confirms
  (`grind_guard`); selection probability stays in (0,1] and a lone candidate
  gets probability exactly 1 (`probability_epsilon`).
- `test_property_reward_hiatus.py` — hiatus duration doubles and caps at 7200
  s (`hiatus_cap`); only sustained, sufficiently sampled, solo, autonomous,
  terminal hunts are excluded (`hiatus_mean_gate`); recovery clears the
  offense; the hiatus only removes candidates and expires by itself.
- `test_property_retreat_guard.py` — `retreat_unavailable` truth table at
  every boundary (same world/floor, Chebyshev ≤ 3, health ≥ 80) with explicit
  anchors at distance 3/4, floor 8 and health 79 (`retreat_distance`); a
  blocked route is not re-offered until retried, the bot moves away, or is
  hurt (`offers_retreat`); a failed `return_route_unavailable` outcome blocks
  only that shape.
- `test_property_strategy_cooldown.py` — strategy calls fire at most once per
  (world, actionable set, terminal episode) key per cooldown window with
  600/600-boundary/601/3600 boundary timelines (`cooldown_const`).

### F-brain-cost-ledger (store-level core; cd021c806, 6cd050566, 4c5bb9bf4, 29db1ef18)

- `test_property_store.py` — put → get is the identity over edge values
  (empty, unicode, nesting, ±2^62, huge floats; NaN rejected); the ledger
  matches a row-level model exactly and the cap fails closed including the
  `used + amount == cap` boundary (`cap_boundary`); reservations from past
  months stay liable until settled (`month_liability`); settlement is
  idempotent and rejects contradictions (`settle_contradiction`); failed
  atomic scopes leave no partial writes. The provider-side claim-once /
  unpriced-cache-write invariants remain covered by the existing suites
  (`test_m5_recovery_budget.py`, `test_unknown_cache_write_pricing.py`);
  they are async provider attempts rather than pure properties.

### F-brain-deadline-classification (5e0be6ce8, 7606fa9f3)

- `test_property_deadline.py` — recorded class equals the true cause over
  seeded (sleep, timeout) pairs: TimeoutError iff the outer deadline genuinely
  expired, timely answers settle their spend (`deadline_class`); external
  cancellations never masquerade as timeouts and keep their unsettled
  liability; only genuine misses open the endpoint backoff.

### F-brain-telemetry (2530775e2, 7a47951ed, cceab3e2b, e1168f24d)

- `test_property_tracing_payload.py` — payload output ≤ 262144 chars for any
  input and lens-trace identifiers are redacted (`payload_redact`,
  `payload_bound`); capture faults of any Exception type never change the
  application outcome; fault isolation swallows only Exception, never
  BaseException (`optional_base`).
- `test_property_protocol.py::telemetry counters` — TelemetryStatus is
  accepted exactly when its delivery counters are internally consistent
  (`telemetry_fence`). Mutation note: dropping the `accepted > issued`
  disjunct cannot turn the suite red — the pending-frames cap subsumes it
  (frames ≤ issued − accepted < 0 is impossible) — so the red-demo drops the
  pending-frames/bytes pairing disjunct, which is not redundant.

### Decision/observation schemas (task priority; packet contract)

- `test_property_protocol.py` — intents derive only from offered candidates
  and carry the observation's authority fields with `expires_ms ==
  captured_ms + ttl`; every out-of-domain field is rejected at its boundary
  (duplicate candidates via `duplicate_candidates`); the exact domain
  boundaries (ttl 100/30000, health 0/100, sequence 0) validate.

### F-brain-chat-encoding (ad951b539, routing predicates)

- `test_property_route_bands.py` — `route_probability` partitions [0,1]
  monotonically into abstain/clarify/act with inclusive thresholds
  (`route_threshold` at exactly 0.70); invalid probabilities and threshold
  pairs raise; grounded replies respect the 600-char cap and never invent a
  grounding outside the offer.

### F-ops-digest-contract (fc23b78bb, b151f78dd, 0427d895c, b363b5bad)

- `test_property_ops_digest.py` — Canary timestamps parse as year-day-month
  for every valid generated date (`digest_formats`, which swaps the format
  list); impossible dates degrade to None; the reference tie-break picks the
  nearest interpretation; save-completion pairing takes count/duration from
  the completion line, never a capture alone, and a legacy completion pairs
  only with a preceding capture (`legacy_pattern`).

### F-brain-benchmark-horizon (rate half: b18f45fc3/9aade71b1, 0e2e489af, 31ac00544)

- `test_property_replay_rates.py` — rates depend only on the recorded
  timeline: wall_ms/active_ms/xp-rate match an independent model over seeded
  streams with calendar-clock jumps and straddled restart gaps
  (`wall_calendar` reverts the fix to the calendar clock; `gap_reset`
  removes the gap-pair reset).

### F-async-cleanup-drain (replay half: 847e92bbd)

- `test_property_replay_rates.py` — export → import round trip reproduces
  status/incomplete/event_count/duration_ms and the summarize metrics; a
  tampered member (value shift that keeps schema and duration consistent) is
  refused by the integrity manifest (`import_integrity` removes the hash
  check).

## Families not covered, with reasons

The 44 Brain-touching rows span 18 families; nine have worker-side
behavioral invariants and are covered above. The rest:

- **F-async-cleanup-drain (other halves)** — cancellation injected at any
  await point, Docker cwd anchoring and drain-before-cancel need an async
  fault-injection state machine (hypothesis-style) over Docker subprocesses;
  not a pure property. Existing example suites cover the recorded shapes
  (test_benchmark_abort, test_subprocess_cwd, test_publication_recovery).
- **F-brain-benchmark-horizon (admission half)** — horizon enforcement lives
  in the benchmark admission path (Docker fixtures); already example-covered
  by test_benchmark_horizon.py / test_benchmark_startup_interrupt.py. The
  rate half (the calendar-clock bug) is covered above.
- **F-brain-gateway-contract** — wire-format preservation needs the LiteLLM
  bridge fakes end to end; already pinned by the gateway test files
  (strict tools, Gemini schema, flat loader, Redis coordination).
- **F-db-snapshot-consistency** — the torn-read property needs concurrent
  writer interleavings; inherently timing-based, not deterministic under the
  no-timing rule.
- **F-benchmark-ownership-recovery** — Compose ownership records need
  filesystem exclusive-create/O_NOFOLLOW fault injection; example-covered by
  test_benchmark.py recovery cases.
- **F-recorder-lifecycle** — recorder/video staging crash-consistency needs
  process/subprocess fakes; example-covered by test_recording*.
- **F-qa-image-pinning** — the Brain row (251d29d5c) is an admission-path
  attestation inside benchmark.py; the family's real guard lives in
  tests/fixture/m5_qa.py and deployment/core-qa, outside this agent's owned
  paths; covered there by test_m5_attestations.py / test_benchmark_image_pins.py.
- **F-qa-stop-gating / F-qa-hold-mutation-gates / F-qa-fixture-harness /
  F-m5-fixture-witness / F-qa-evidence-fencing** — guards live in
  `tests/fixture/` and `deployment/core-qa/`, outside `deployment/brain`;
  the fixture-suite owner covers them (test_m5_qualification_gates.py
  already has the stop-shape examples the slice suggests converting).
- **F-db-deadlock-retry, F-cast-lifecycle, F-bot-lua-reload-state** — these
  families appear in the Brain count only through their companion test
  scripts (`tools/bot_brain/*.py`); the invariants themselves are C++/engine
  invariants owned by the props/invariants agents.
- **F-ci-build (2 rows: e653a6977 and the import-lint row)** — typing
  annotations and CI import linting only, no behavioral invariant to
  property-test; ruff + strict mypy are the gates.
- **F-bot-mixed-supervision (d81b348c7)** — bundle commit; its invariants
  live in the families above.

## Red-demo ledger (mutation → failing property)

| mutation (file) | failing test(s) |
|---|---|
| learn_bound (learning.py) | test_property_learned_arm_counts_increase_and_means_stay_in_unit_interval |
| grind_guard (learning.py) | test_property_a_learned_bad_arm_is_still_sampled_and_grinding_is_broken |
| probability_epsilon (learning.py) | test_property_selection_probability_stays_positive_within_the_unit_interval |
| rollback_delete (learning.py) | test_property_checkpoint_rollback_restores_exact_arm_statistics |
| deaths_zero (learning.py) | test_property_episode_reward_stays_gated_and_bounded_for_any_metrics |
| hiatus_cap (supervision.py) | test_property_hiatus_duration_doubles_and_never_exceeds_the_cap |
| hiatus_mean_gate (supervision.py) | test_property_hiatus_never_touches_out_of_scope_episodes[middle_mean] |
| retreat_distance (supervision.py) | test_property_retreat_unavailable_truth_table_holds_at_every_boundary |
| offers_retreat (supervision.py) | test_property_blocked_route_is_not_re_offered_until_retried_or_cleared + test_property_a_failed_return_route_outcome_blocks_only_that_shape |
| cooldown_const (controller.py) | test_property_strategy_calls_respect_context_change_and_cooldown |
| month_liability (store.py) | test_property_reservations_from_past_months_stay_liable_until_settled |
| cap_boundary (store.py) | test_property_ledger_matches_a_row_model_and_the_cap_fails_closed + test_property_reservations_from_past_months_stay_liable_until_settled |
| settle_contradiction (store.py) | test_property_settlement_is_idempotent_and_rejects_contradictions |
| duplicate_candidates (protocol.py) | test_property_observation_rejects_every_out_of_domain_field |
| telemetry_fence (protocol.py) | test_property_telemetry_counters_are_accepted_exactly_when_consistent |
| route_threshold (intent_routing.py) | test_property_route_bands_partition_probability_monotonically |
| deadline_class (provider.py) | test_property_external_cancellation_never_masquerades_as_a_timeout |
| optional_base (tracing.py) | test_property_optional_wrapper_swallows_only_exceptions |
| payload_redact (tracing.py) | test_property_payload_redacts_trace_ids_and_stays_bounded_for_any_input |
| payload_bound (tracing.py) | test_property_payload_redacts_trace_ids_and_stays_bounded_for_any_input |
| digest_formats (wsl/ops-digest.py) | test_property_canary_dates_parse_as_year_day_month_for_every_valid_date |
| legacy_pattern (wsl/ops-digest.py) | test_property_legacy_save_pairs_only_with_a_preceding_capture |
| wall_calendar (replay.py) | test_property_rates_depend_only_on_the_recorded_timeline |
| import_integrity (replay.py) | test_property_tampered_archive_members_fail_closed |
| gap_reset (replay.py) | test_property_rates_depend_only_on_the_recorded_timeline |

Every property in the suite is covered by at least one of these mutations;
none was deleted for being unprovable — one mutation target
(`accepted > issued` in TelemetryStatus) proved redundant with a stronger
disjunct and was re-aimed at the non-redundant one instead.
