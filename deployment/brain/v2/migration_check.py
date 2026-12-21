"""Exercise a read-only handoff on private, synthetic Python Store snapshots."""

import json
import random
import sqlite3
import subprocess
import tempfile
from pathlib import Path

from benchmark import HERE

from canary_brain.learning import Policy
from canary_brain.store import USD, BudgetExceeded, Store

BIN = HERE / "target/release/brain-replay"


def check(path):
    src = path / "python.db"
    target = path / "replay.db"
    store = Store(src)
    policy = Policy(store)
    context = "v1:2:2:1:7:2:3"
    policy.learn(7, context, "hunt:2", 0.85)
    policy.confirm(7, "hunt:2")
    store.reserve("old", 2 * USD, "2026-09", "responses")
    store.reserve("done", 3 * USD, "2026-10", "decisions")
    store.settle("done", USD)
    before = src.read_bytes()

    def migrate(dest, success):
        result = subprocess.run(
            [BIN, "--from-v1", src, dest],
            check=False,
            input=b"",
            capture_output=True,
            timeout=10,
        )
        if (result.returncode == 0) != success:
            raise AssertionError("migration outcome")

    migrate(target, True)
    migrate(target, False)
    if before != src.read_bytes():
        raise AssertionError("source changed")
    steps = [{"event": "inspect", "bot": 7, "context": context}]
    expected = [
        {"actions": policy.statistics(7, context), "recent": store.get("recent", "7")}
    ]
    rng = random.Random(79)
    for n in range(500):
        month = f"2026-{rng.randrange(9, 13):02}"
        if n % 4 == 0:
            steps.append({"event": "budget", "month": month})
        else:
            amount = rng.randrange(1, USD * 2)
            steps.append(
                {
                    "event": "reserve",
                    "amount": amount,
                    "id": str(n),
                    "month": month,
                    "endpoint": "responses",
                }
            )
            try:
                store.reserve(str(n), amount, month, "responses")
            except BudgetExceeded:
                expected.append({"reason": "budget_exceeded"})
                continue
            if n % 3:
                expected.append(store.budget(month))
                spent = rng.randrange(amount)
                steps.append({"event": "settle", "id": str(n), "spent": spent})
                store.settle(str(n), spent)
        expected.append(store.budget(month))
    result = subprocess.run(
        [BIN, "--resume", target],
        input="".join(json.dumps(x) + "\n" for x in steps),
        capture_output=True,
        text=True,
        timeout=20,
        check=True,
    )
    actual = [json.loads(line) for line in result.stdout.splitlines()]
    if actual != expected:
        raise AssertionError("learned state or ledger mismatch")
    subprocess.run([BIN, "--resume", target], input=b"", timeout=10, check=True)
    store.put("policy", "7:invalid", {"version": "incompatible", "actions": {}})
    failed = path / "incompatible.db"
    migrate(failed, False)
    if (
        failed.exists()
        and not subprocess.run(
            [BIN, "--resume", failed],
            check=False,
            input=b"",
            capture_output=True,
            timeout=10,
        ).returncode
    ):
        raise AssertionError("resumed partial import")
    store.delete("policy", "7:invalid")
    with sqlite3.connect(src) as db:
        db.execute("DELETE FROM brain_monthly")
    migrate(path / "bad-balance.db", False)
    print(
        json.dumps(
            {
                "budget_checks": len(expected) - 1,
                "learned_contexts": 1,
                "source_unchanged": True,
            }
        )
    )


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as temp:
        check(Path(temp))
