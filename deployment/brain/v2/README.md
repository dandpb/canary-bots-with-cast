# Brain v2 for Linux

Python remains the differential reference and the rollback image. [Build and rehearsal instructions](BUILD.md) cover the three runtime services. The default Compose configuration remains unchanged.

| Program | Purpose |
| --- | --- |
| `canary-brain serve --config FILE` | Worker and operator console. In active mode this **can send commands and incur charges**. The socket owner validates current authority, floor, generation, eligibility and deadline again when provider jobs finish. |
| `canary-monitor` | Read-only dashboard. The separate `snapshot` process publishes SQLite copies and game sources. |
| `brain-archive` | Recordings, ZIP import and export, HTML reports, local playback and visual replay. Multi-disk and ZIP64 directories are unsupported. |
| `brain-campaign` | Experiment preflight, runs, summary and synthetic demos. Explicit `--live` is required for real game or provider execution. Use the host Docker CLI for orchestrated campaigns. |
| `canary-observe` | [Opt-in Linux host collector](../../wsl/observation-rust.md) for resumable windows. Offline replay supports separate state and ledger snapshots. |
| `brain-v2` | Offline fallback and socket microbenchmark. |
| `brain-replay` | Offline deterministic policy and receipt simulation. |

The last two programs print private data including leases. Never forward their output to a game. The live worker opens the existing state and optional separate budget directly, verifies the ledger and uses monthly summaries. **Do not replace a live database with a replay import.** Back up every distinct database including committed WAL data before migration. Preserve newer charges on rollback.

Direct providers use Rust HTTP clients for OpenAI Decisions and Responses and Google Decisions. Existing reporting labels ending in SDK are retained for comparison with older records. The optional LiteLLM gateway and its plug-in run outside the worker. The image embeds the shared dashboard assets and capture Lua script. Python tests and host operations scripts are outside the image.

## Emergency retreat during a solo hunt

The Rust worker evaluates each eligible game observation before model scheduling and duplicate suppression. This local check covers a living, configured solo explorer running a hunt with an offered retreat and at least one monster within four tiles on the same floor. It excludes ambient awake bots, human parties, manual holds and other objectives. It leaves normal tactical decisions in place when there is no emergency. The native provider has no worker decisions.

The reserve starts at 40% HP. Add five percentage points for two or more
nearby monsters and ten for zero potions or at most 5% mana. A measured
loss of at least three points in 100–1000 ms can raise that reserve to
10 plus the projected loss over 1200 ms rounded up, capped at 75%. A
heal resets the slope. When the peak ages past 1000 ms, the last two
observations can still establish a loss within the same time limits.
The HP forecast alone cannot trigger a retreat above 75%. A separate supply
check can interrupt the same exposed solo hunt even at full health. With 10%
mana or less and at most one usable potion left, the worker requests retreat
before the last dose is spent. Both readings must be present. The count
combines potion types and cannot guarantee a heal. A fresh start with no
remaining resources under lethal damage can still end in death.
The following signals can preempt the hunt.

| Signal | Initial trigger |
| --- | --- |
| `critical` | HP at or below 15% |
| `depletion` | Above 15% HP, mana at or below 10% and zero or one potion, regardless of the HP reserve |
| `mana` | Mana at or below 5% and HP at or below 30% with multiple threats, after the supply check |
| `reserve` | Multiple threats and no potions or very low mana. Also applies between 40% and the reserve if the one-second forecast drops below 40% |
| `forecast` | A fall of at least three percentage points over 100–1,000 ms projects HP below 10% 1.2 seconds later |
| `damage` | Loss of at least 8 percentage points with multiple threats or 12 with one, from a recent low-health peak within 1.2 seconds |
| `sustained` | Still below 40% after 1.8 seconds with multiple threats or 2.4 seconds with one. Low mana or no potions shortens the wait to 1 second. |

These are starting thresholds. Potions are the server's aggregate count. Visible monsters are a proxy for pressure. The forecast extrapolates the net loss since the latest local peak and rounds the 1.2-second loss up. The one-second reserve check rounds down. A partial heal restarts that estimate. Duplicate and out-of-order samples cannot accelerate it. The worker cannot see exact spell availability. This is an exit threshold, never a health floor. A concentrated burst during spell exhaustion can still kill the explorer after a retreat has started. A gap over one second starts a new window. Recovery, loss of eligibility, a floor change, a new lease or a new objective generation clears previous pressure. Session eviction and world changes discard it too.

A local proposal still passes through ordinary admission, pending-intent tracking and game validation. A queued emergency invalidates the older decision ticket. Look for `survival retreat` in the worker log and correlate the proposal with the game outcome. A sent intent alone does not establish success. Check the cancelled hunt, accepted retreat and the final protected `temple_reached` receipt with zero deaths.

Run `cargo test --release --locked survival_` from this directory. The socket tests exercise seven origins and four synthetic profiles with a fake provider. For an isolated server check, start a solo hunt and introduce nearby blockers at 30% HP. Compare ordinary recovery, limited healing, exhausted mana and continuous damage. Preserve healing and movement after the disturbance. Verify the starting observation and record recovery or the final outcome for each run. The Venore summit route requires a game build with the two-stage navigation change.

## Autonomous travel for a solo explorer

The Rust worker announces `travel_v1` in its heartbeat. The game offers `travel:<town_id>` only to the configured explorer with native fallback enabled. The explorer must be idle and safe at the local temple. A hunt compatible with the explorer's level and vocation keeps the explorer in town even if another player has temporarily claimed the route. A destination needs boat connections and at least one available hunt passing the route checks from its temple.

The worker chooses among the offered towns locally. Its policy groups previous trips by origin town, vocation and 50-level band. A missed departure, a blocked route or an arrival without an available hunt earns zero on a failed trip. A cancellation earns no sample. A confirmed `hunt_available` receipt scores the number of options (up to two), travel time and danger. Subsequent combat and XP belong to a separate hunt episode. An observation of the native travel state alone cannot demonstrate a learned choice.

The explorer must remain at the dock through the three-second boarding wait. Leaving the boarding area during that wait fails the trip. Landing changes the explorer's town, but the trip still needs a safe walk to the temple and a fresh check for hunts.

After learning from a successful arrival, the worker has one opportunity to select an eligible hunt locally. The first observation must arrive within five seconds and match the world, objective generation and destination. Safety checks, operator controls and policy restrictions still apply. The worker uses the hunt policy for this choice without waiting for a model response.

For rehearsal, start an idle solo knight below level 500 at the Issavi temple with learning enabled and the fake provider. Check the offered towns, accepted action, departure at the dock and arrival at the destination temple. Verify a single travel policy update and a separate accepted hunt from the arrival offers within the five-second window. Repeat with a compatible local hunt, an explicit hold, an interrupted boarding wait and an occupied destination to exercise the guards.

## Reconciling provider timeouts

A late response with valid usage settles its cost even though the decision expires. A recording failure before dispatch settles at zero. After dispatch, missing or invalid usage keeps the entire reservation against the cap, even after restart or month rollover. This Rust version retains open request diagnostics when pruning history. Before rolling back to an older worker, preserve a private snapshot. Earlier versions may prune diagnostics while a reservation remains open.

Direct OpenAI requests include the random ledger UUID in [X-Client-Request-Id](https://developers.openai.com/api/reference/overview/) for correlation where supported. An ID or a timeout alone cannot establish a charge.

Inspect a private read-only snapshot of the accounting file (`budget_file` when separate) to locate outstanding timeouts.

```sql
SELECT q.id, q.month, q.endpoint, q.created, q.reserved
FROM requests q JOIN records r ON r.kind='request' AND r.key=q.id
WHERE q.spent IS NULL AND json_extract(r.data,'$.error')='TimeoutError'
  AND json_extract(r.data,'$.unsettled')=1
  AND json_extract(r.data,'$.endpoint')=q.endpoint
  AND json_extract(r.data,'$.reserved_nanousd')=q.reserved;
```

For an authorized correction, verify an individual provider receipt against the original request and retain the evidence privately. Use the original private ledger (mode 0600, current WAL schema), São Paulo month, confirmed amount in integer nanodollars and lowercase SHA-256 of that individual receipt. Enter zero only for a confirmed free attempt. Never use a monthly total or infer zero from a missing response.

```bash
canary-brain reconcile-timeout --state "$LEDGER" --id "$REQUEST_ID" \
  --month "$ORIGINAL_MONTH" --nanousd "$CONFIRMED_AMOUNT" --receipt-sha256 "$RECEIPT_SHA256"
```

The command checks the fingerprint format and uniqueness without contacting the provider or verifying the invoice. An unresolved timeout diagnostic matching the reservation must still exist. Missing evidence, repeated settlement, a reused fingerprint or an amount above the reservation requires separate investigation. The transaction settles the existing request, preserves the timeout error, and stores the original reserve and confirmed cost in a `timeout_receipt` record. Check the ledger with `canary-brain status --state "$LEDGER"`. Do not create a second charge with `record-cost`.

## Local fallback

`brain-v2` accepts protocol v1 solo autonomous shadow observations with eligible offers, empty messages and no party. The worker validates a bounded subset of the Python schema (32 KiB, 32 unique candidates, 24 nearby objects, 4096 bots, native integer widths). One process owns one world. Opaque leases stay pinned. Native leases have the form `world:bot:generation[:awake_epoch]`. A generation change needs a higher sequence. A new positive awake epoch can reset the sequence and generation of a previous positive epoch. Captured time cannot regress.

Dead bots and running objectives are skipped. Below 20 potions the fallback prefers resupply, then hunt, then retreat. Otherwise hunt comes first. It selects the first matching offer with its original expiry. The library can simulate delay via `step_after`. The Python fallback benchmark uses fixed synthetic leases and measures proposal generation before learning.

## Solo retreat after arrival

The Rust worker filters a repeated automatic retreat after a completed
`temple_reached` receipt confirms a protected arrival within three tiles on
the temple floor. For up to 45 seconds, the same solo bot in the same world
and objective generation can leave via nearby stairs without being pulled
back. The initial filter covers six tiles in either horizontal direction
and one floor. For a positive measured trip duration of at most six seconds, it also covers
three tiles around the last observed departure on the temple floor.
The worker keeps this position in the pending record, outside the intent.
If the very next generation returns to the same protected
temple within ten seconds and the second trip took at most six seconds,
the 45-second filter also covers idle movement anywhere on that floor.
This avoids repeatedly recalling the explorer at the edge of the radius.
It requires an idle or dwelling bot with at least 80% health, no
running objective and an empty nearby list. Explicit operator retreat can
still use an eligible server offer. No new action is synthesized.

The arrival is connection-local and expires on worker restart. The Python
reference retains its previous behavior. Failed routes use their separate
displacement check.

## Decision 2 recording

[Focused recording](../REPLAY.md#focused-decision-2-diagnostics-in-the-rust-worker)
captures a fixed bot in a rotating roster for local frame correlation.

## Learning and receipt replay

`brain-replay` consumes one NDJSON event per line, with a 32 KiB cap. It defaults to an in-memory session. Use `--new FILE` to create a private SQLite replay and `--resume FILE` to reopen it. Use a dedicated private directory. One transaction covers each event. Invalid input returns an invalid verdict. Storage errors terminate the process.

| Event | Contract |
| --- | --- |
| observe | Supply a solo awake shadow observation, nondecreasing virtual seconds in `at`, and uniform draws `draw.explore` and `draw.pick` in [0,1). Optional `preferred` replays a model suggestion. `frozen` disables learning. `delay_ms` simulates latency. Use native hunt IDs such as `hunt:1`. |
| receipt | Match a protocol outcome against the synthetic world, bot and action ID at time `at`. Confirmation changes recency once. Terminal rewards, route guards and pending cleanup commit together. Repeated terminal receipts are ignored. |
| tick | At virtual time `at`, return a simulated heartbeat and due retries. Up to three sends use the same ID before status queries. The pending limit models a ten-bot pilot. |
| inspect | Return the statistics for `bot` and `context` plus recent confirmed hunts. |
| checkpoint, rollback | Save or restore all learning records by `name`. Commands, receipts, supervision and money stay outside the rollback. |
| admit | Independently check a recorded Decisions answer or Responses tool call with `snapshot`, `latest`, `game_ms`, `response` and optional `message_id`. This checks eligibility only. |
| reserve, settle, usage, budget | Simulate integer nanodollars, a fixed USD 50 cap, optional run limits and the existing Luna price fixture. Months are explicit. Unknown usage leaves the reservation open. |

See [the differential runner](parity.py) for executable inputs. It drives Python Controller.handle with a list sink, a scripted model, virtual clocks and shared random draws. It compares intents except generated action IDs, veto reasons, context, selection probabilities, exploration, terminal effects, recent actions and learned statistics. Timings cover different layers and cannot estimate whole-worker speedup.

`--from-v1 SOURCE NEW_FILE` reads a **closed, private synthetic Python Store snapshot** and imports its bandit-v1 policies, recent hunts and raw requests into a new replay. It checks monthly totals if present and audits the new ledger. An interrupted or failed import can leave an unusable destination. Use a fresh filename. This rehearsal assumes a single state and budget file. It does not transfer pending commands, active episodes, conversations, operator state, checkpoints or separate recording databases.

## Reproduce on Linux

From deployment/brain, use the locked Python development dependencies in a virtual environment, install the package with `python -m pip install --no-deps -e .` and use a stable Rust toolchain with a C compiler, FFmpeg (including libx264) and ffprobe. Keep Cargo's default target directory.

```sh
cargo test --release --locked --manifest-path v2/Cargo.toml -- --include-ignored
python v2/worker_check.py
python v2/worker_bench.py --rounds 100
python v2/dialogue_check.py
python v2/socket_check.py
TMPDIR=/dev/shm python v2/migration_check.py
TMPDIR=/dev/shm python v2/parity.py --bots 10 --rounds 240
python v2/benchmark.py --rounds 100
python -c 'import sys; sys.path.insert(0,"v2"); from benchmark import batch; sys.stdout.buffer.write(batch(10,1))' | v2/target/release/brain-v2
```

The [service comparison](worker_bench.py) alternates two isolated active workers over real Unix sockets using fake providers. It checks intent contents, replies, terminal episodes, learning and memory. Latency includes SQLite and local scheduling. Confirmation timing includes polling. This does not measure external provider performance, aggregate throughput or gameplay.

The brain-v2 CLI reads one JSON object per line. Optional `--journal NEW_FILE` exclusively creates a SQLite file. Optional `--socket-dir NEW_DIR` creates a private directory and receives Unix datagrams on shadow.sock until stopped. Results still go to stdout. Drain stdout continuously to avoid backpressure. The socket check uses a temporary directory and compares first deliveries and duplicates.

To compare ledger versions, run these commands from **the repository root** with the same virtual environment. Inspect the selected base before running its Python code.

```sh
base=$(mktemp -d)
git archive afe13581214b52d3c9c3890429471317b96cd071:deployment/brain/src | tar -x -C "$base"
PYTHONPATH="$base" python deployment/brain/v2/ledger_benchmark.py
PYTHONPATH=deployment/brain/src python deployment/brain/v2/ledger_benchmark.py
```

The benchmark creates fresh temporary WAL databases per size. First open backfills monthly totals under a writer lock. SQLite triggers maintain the summary on normal INSERT, UPDATE and DELETE, including writes from older workers. The raw requests table remains authoritative. Keep the existing append-and-settle API. REPLACE, editing summaries and disabling triggers are unsupported. Run caps still use the existing run index. The current month's spend plus every month's unpaid reservations consume the cap. A failed migration rolls back its summary transaction. Before any future rollout rehearse migration on a private backup with writers stopped, reconcile to the raw ledger and verify recovery. No live migration is part of the experiment.

See [measurements](results/README.md) for limitations and raw JSON lines.
