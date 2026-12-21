# Brain v2 offline shadow

This Linux experiment runs beside the Python reference on synthetic data. It has no active mode, provider credentials, game writer, budget access or Compose service. It accepts one world and one lease per bot per process. Start a new process after either changes. The optional private journal records proposals only and is never used for recovery.

## Scope

Feed protocol v1 solo autonomous shadow observations with already eligible offers, empty messages and no party. The Rust worker validates a bounded subset of the Python schema (32 KiB, at most 32 unique candidates, 24 nearby objects, 4096 bots, native integer widths). It rejects stale sequences and regressing timestamps or generations. It skips dead bots and running objectives. Below 20 potions it prefers resupply, then hunt, then retreat. Otherwise hunt comes first. It picks the first matching offer and keeps the original expiry. Library callers can simulate delay via `step_after`. CLI replay assumes zero simulated delay.

The output is a shadow envelope with a reason and an optional deterministic proposal. Do not forward these receipts to the game. Standard output includes the simulated lease. Use synthetic input only. The experiment stops before learned hunt selection, supervision, model calls, dialogue, tactical combat, execution and outcomes. Its Python reference shares the worker's protocol, local fallback and intent builder. Neither benchmark exercises an entire running Brain.

## Reproduce on Linux

From deployment/brain, use the locked Python development dependencies in a virtual environment, install the package with `python -m pip install --no-deps -e .` and use a stable Rust toolchain with a C compiler. Keep Cargo's default target directory.

```sh
cargo test --release --locked --manifest-path v2/Cargo.toml
python v2/socket_check.py
python v2/benchmark.py --rounds 100
python -c 'import sys; sys.path.insert(0,"v2"); from benchmark import batch; sys.stdout.buffer.write(batch(10,1))' | v2/target/release/brain-v2
```

The CLI reads one JSON object per line. Optional `--journal NEW_FILE` exclusively creates a SQLite file. Optional `--socket-dir NEW_DIR` creates a private directory and receives Unix datagrams on shadow.sock until stopped. Results still go to stdout. Drain stdout continuously to avoid backpressure. The socket check uses a temporary directory and compares first deliveries and duplicates.

To compare ledger versions, run these commands from **the repository root** with the same virtual environment. Inspect the selected base before running its Python code.

```sh
base=$(mktemp -d)
git archive afe13581214b52d3c9c3890429471317b96cd071:deployment/brain/src | tar -x -C "$base"
PYTHONPATH="$base" python deployment/brain/v2/ledger_benchmark.py
PYTHONPATH=deployment/brain/src python deployment/brain/v2/ledger_benchmark.py
```

The benchmark creates fresh temporary WAL databases per size. First open backfills monthly totals under a writer lock. SQLite triggers maintain the summary on normal INSERT, UPDATE and DELETE, including writes from older workers. The raw requests table remains authoritative. Keep the existing append-and-settle API. REPLACE, editing summaries and disabling triggers are unsupported. Run caps still use the existing run index. The current month's spend plus every month's unpaid reservations consume the cap. A failed migration rolls back its summary transaction. Before any future rollout rehearse migration on a private backup with writers stopped, reconcile to the raw ledger and verify recovery. No live migration is part of the experiment.

See [measurements](results/README.md) for limitations and raw JSON lines.
