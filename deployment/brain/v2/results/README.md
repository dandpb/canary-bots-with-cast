# Synthetic measurements on 2026-12-21

Linux x86-64 under WSL, Python 3.12.3, SQLite 3.45.1, Rust 1.100.1 release. Shared host. Reference base afe135812 for the ledger and the same local fallback extracted into a Python function for the replay. Follow the [reproduction steps](../README.md). These are illustrative timings, never admission evidence or CI speed thresholds.

## Shadow replay

Five warmups then 100 measured rounds per size, one observation per simulated bot per batch. Both subprocesses stay resident and alternate execution order. Wall time includes pipe transport, decoding, validation, local choice and output serialization. Generation and comparison are outside the timer. All 166,000 measured JSON envelopes matched, including skips. The ten rotating cases cover missing work, retreat, unavailable bots, low supplies and normal hunting. This is a batch test with repeated synthetic cases, not a count of simultaneous model calls.

| Bots | Python p50 / p95 / p99 (ms) | Rust p50 / p95 / p99 (ms) |
|---:|---:|---:|
| 10 | 0.75 / 0.90 / 0.98 | 0.23 / 0.31 / 0.37 |
| 50 | 3.15 / 3.44 / 3.50 | 0.58 / 0.82 / 0.91 |
| 100 | 6.24 / 7.00 / 8.12 | 0.98 / 1.49 / 1.73 |
| 500 | 31.71 / 33.98 / 35.21 | 5.30 / 6.08 / 7.22 |
| 1000 | 64.59 / 74.01 / 80.38 | 11.02 / 12.44 / 13.91 |

At 1000 bots the reference and Rust processes peaked at 31,072 and 3,032 KiB respectively. CPU time over the 100 batches was 6.54 and 1.12 seconds, sampled in kernel ticks. Zero in a small sample means below resolution. See [replay.jsonl](replay.jsonl). The optional journal was off.

## Budget accounting

100 measured reserve, settle and balance cycles after five warmups. Half of the seed rows belong to each of two months, every 1001st reservation stays open. Each iteration checks actual totals. Timings include opening and closing SQLite connections. Startup is a single sample per size.

| Rows | Balance p50 old / new (ms) | Reserve p50 old / new (ms) | Reserve + settle p50 old / new (ms) |
|---:|---:|---:|---:|
| 10,000 | 2.02 / 0.53 | 27.62 / 6.91 | 54.34 / 14.07 |
| 100,000 | 12.68 / 0.44 | 36.57 / 5.97 | 63.91 / 11.92 |
| 290,510 | 32.51 / 0.48 | 30.74 / 11.85 | 34.78 / 23.74 |

At 290,510 rows the first open took 214.54 ms including migration versus 28.89 ms on the base. Settlement alone rose from 4.06 to 11.79 ms. Balance p95 fell from 45.15 to 0.59 ms. Storage contention and run order affect commit times considerably. Earlier trials during development also saw slower small-ledger writes. Treat the bounded balance query as the reliable gain and remeasure write latency on representative storage. The timings exclude model latency. Compare [base](ledger-base.jsonl) and [candidate](ledger-src.jsonl).

## Policy replay follow-up on Linux

Python 3.12.3, Rust 1.100.1 release, reference fd111ee3f. Use the [reproduction commands](../README.md#reproduce-on-linux). All data is synthetic.

* [Policy replay](policy.json) used 240 rounds with 10 bots and SQLite files on tmpfs. All 2,400 decisions matched, including 334 vetoes. There were 5,532 receipt deliveries with intentional duplicates, 1,252 reward updates and 2,066 state comparisons. Both sides consumed controlled draws. The timing samples omit the first two rounds and cover observations only. Python runs the actual controller with a list sink and extra bookkeeping. Rust runs a narrower transaction with subprocess I/O. Do not infer an end-to-end speedup from these numbers.
* [Fallback only](fallback-policy.jsonl) used 100 rounds per size after five warmups with alternate execution order. All 166,000 measured results matched. At 1,000 synthetic offers per batch, median latency was 42.4052 ms in Python and 4.9694 ms in Rust. These figures include asynchronous pipe I/O in the new bounded harness. Compare the two processes within this run. Scheduling and the changed harness limit comparisons with earlier measurements.
* A fresh single-file Python Store fixture passed 586 budget comparisons after import, including open liabilities across months. The file was unchanged. Missing summary rows and unknown policy versions prevented import. No production backup was used.
