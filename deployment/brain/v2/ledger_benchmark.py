"""Measure the imported Store on new disposable legacy ledgers, never live files."""

import json
import sqlite3
import tempfile
import time
from pathlib import Path

from benchmark import stats

from canary_brain.store import Store

MONTH = "2026-11"


def seed(path, count):
    db = sqlite3.connect(path)
    try:
        db.executescript("""
            PRAGMA journal_mode=WAL;
            CREATE TABLE requests (
                id TEXT PRIMARY KEY, month TEXT NOT NULL, reserved INTEGER NOT NULL,
                spent INTEGER, endpoint TEXT NOT NULL DEFAULT '', created REAL DEFAULT (unixepoch()),
                run_id TEXT NOT NULL DEFAULT ''
            );
            CREATE INDEX requests_month ON requests(month);
            CREATE INDEX requests_run ON requests(run_id);
            CREATE TABLE records (kind TEXT NOT NULL, key TEXT NOT NULL, data TEXT NOT NULL, PRIMARY KEY(kind,key));
        """)
        with db:
            db.executemany(
                "INSERT INTO requests(id,month,reserved,spent) VALUES(?,?,10,?)",
                (
                    (
                        f"charge-{i:032d}",
                        MONTH if i % 2 else "2026-10",
                        None if i % 1001 == 0 else 4,
                    )
                    for i in range(count)
                ),
            )
        return db.execute(
            "SELECT SUM(CASE WHEN month=? THEN spent ELSE 0 END),SUM(CASE WHEN spent IS NULL THEN reserved ELSE 0 END) FROM requests",
            (MONTH,),
        ).fetchone()
    finally:
        db.close()


def run(path, count):
    spent, reserved = seed(path, count)
    t = time.perf_counter_ns()
    store = Store(path)
    startup = (time.perf_counter_ns() - t) / 1e6
    times = {"reserve": [], "settle": [], "budget": [], "reserve_settle": []}
    for n in range(105):
        t = time.perf_counter_ns()
        store.reserve(f"new-{n}", 10, MONTH)
        r = time.perf_counter_ns()
        store.settle(f"new-{n}", 3)
        s = time.perf_counter_ns()
        balance = store.budget(MONTH)
        b = time.perf_counter_ns()
        if balance["spent"] != spent + 3 * (n + 1) or balance["reserved"] != reserved:
            raise RuntimeError("balance mismatch")
        if n >= 5:
            for k, elapsed in (
                ("reserve", r - t),
                ("settle", s - r),
                ("budget", b - s),
                ("reserve_settle", s - t),
            ):
                times[k].append(elapsed / 1e6)
    return {
        "rows": count,
        "startup_ms": round(startup, 3),
        **{k: stats(v) for k, v in times.items()},
    }


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as directory:
        for count in [10000, 100000, 290510]:
            print(json.dumps(run(Path(directory) / f"{count}.db", count)), flush=True)
