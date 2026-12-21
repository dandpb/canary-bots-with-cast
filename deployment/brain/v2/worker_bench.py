"""Paired, serial fake-provider measurements on real worker sockets and SQLite.

Both workers stay up and see the same observations. Each round wakes a solo
bot for one eligible hunt and gives a fixed party bot an explicit order.
The fixture hibernates the solo bot between rounds, as a new admission resets
its decision cooldown. Warmup rounds also learn. Timings exclude startup and
parity checks. Receipt visibility includes the reader's 0.2 ms polling interval
and does not measure durability after a crash.
No live game, model latency, concurrent load or throughput is measured.
"""

import argparse
import json
import sqlite3
import tempfile
import time
from collections import Counter, defaultdict
from contextlib import ExitStack, closing
from pathlib import Path

from benchmark import stats
from parity import match
from worker_check import (
    HELLO,
    PYTHON,
    RUST,
    data_rows,
    observation,
    outcome,
    receive,
    send,
    serve,
)

from canary_brain.protocol import Observation, intent_for


def fixture(cycle, kind):
    if kind == "awake":
        candidate = f"hunt:{1 + cycle % 2}"
        frame = observation(8, candidate)
        frame["lease"] = f"lab:8:0:{cycle}"
    else:
        candidate = "follow" if cycle % 2 else "hold"
        frame = observation(7, "hold")
        frame["actions"].append(
            {
                "id": "follow",
                "action": "follow",
                "description": "Follow",
                "ttl_ms": 5000,
            }
        )
        frame["messages"][0]["id"] = f"order-{cycle}"
        if candidate == "follow":
            frame["messages"][0]["text"] = "Siga comigo."
        # Explicit orders during a running objective bypass ambient decisions.
        frame["bot"]["objective_running"] = True
    frame["sequence"] = cycle
    return frame, candidate


def terminal(db, action):
    deadline = time.monotonic() + 3
    while time.monotonic() < deadline:
        row = db.execute(
            "SELECT data FROM records WHERE kind='episode' AND key=?", (action,)
        ).fetchone()
        if row and (episode := json.loads(row[0]))["terminal"]:
            return episode
        time.sleep(0.0002)
    raise AssertionError("terminal receipt not committed")


def exchange(server, db, frame, candidate, kind, samples):
    start = time.perf_counter_ns()
    send(server, frame)
    reply = receive(server, "reply") if kind == "order" else None
    intent = receive(server, "intent")
    elapsed = time.perf_counter_ns() - start
    action = intent["action_id"]
    expected = intent_for(Observation.model_validate(frame), candidate, action)
    match(intent, expected.model_dump(), "intent")
    if reply:
        assert reply["message_id"] == frame["messages"][0]["id"] and reply["text"]
    result = outcome(intent)
    if kind == "order":
        result.update(reason="order_finished", metrics={"elapsed_seconds": 30})
    else:
        # Vary the reward within each hunt, including beyond the learning window.
        result["metrics"]["danger"] = (frame["sequence"] % 7) / 8
    start = time.perf_counter_ns()
    send(server, result)
    episode = terminal(db, action)
    visible = time.perf_counter_ns() - start
    if samples is not None:
        samples[f"{kind}_intent"].append(elapsed / 1e6)
        samples[f"{kind}_terminal_visible"].append(visible / 1e6)
    assert episode["candidate"] == candidate and episode["status"] == "completed"
    if kind == "awake":
        send(
            server,
            {
                **HELLO,
                "type": "telemetry",
                "bot_id": 8,
                "sequence": frame["sequence"],
                "captured_ms": frame["captured_ms"],
                "phase": "hibernated",
                "deaths": 0,
            },
        )
    # The worker generates the action ID and the local start time independently.
    del intent["action_id"], episode["started"]
    return {"intent": intent, "reply": reply, "episode": episode}


def state(root, hunts):
    rows = data_rows(root, "episode", "pending", "policy", "recent", "memory")
    assert sum(kind == "episode" for kind, _ in rows) == 2 * len(hunts)
    assert not any(kind == "pending" for kind, _ in rows)
    recent = rows["recent", "8"]["actions"]
    assert recent == hunts[-12:]
    policy = rows["policy", "8:v1:2:2:1:7:3:2"]
    for stat in policy["actions"].values():
        del stat["updated"]
    assert {k: v["count"] for k, v in policy["actions"].items()} == dict(Counter(hunts))
    return {
        "policy": policy,
        "recent": recent,
        "messages": rows["memory", "7:9"]["entries"],
    }


def measure(rounds, warmup):
    roots, workers, samples = {}, {}, {}
    hunts = []
    with tempfile.TemporaryDirectory(prefix="wb-") as folder:
        with ExitStack() as stack:
            for name, command in (("python", PYTHON), ("rust", RUST)):
                root = roots[name] = Path(folder) / name
                root.mkdir(mode=0o700)
                db = root / "state.db"
                (root / "worker.json").write_text(
                    json.dumps(
                        {
                            "provider": "fake",
                            "mode": "active",
                            "socket_directory": str(root),
                            "state_file": str(db),
                            "bots": [7],
                            "awake_autonomy": True,
                        }
                    )
                )
                server = stack.enter_context(serve(command, root))
                send(server, HELLO)
                receive(server, "heartbeat")
                reader = stack.enter_context(
                    closing(sqlite3.connect(f"{db.as_uri()}?mode=ro", uri=True))
                )
                workers[name] = (server, reader)
                samples[name] = defaultdict(list)
            for cycle in range(1, rounds + warmup + 1):
                for kind in ("awake", "order"):
                    frame, candidate = fixture(cycle, kind)
                    if kind == "awake":
                        hunts.append(candidate)
                    results = {}
                    for name in workers if cycle % 2 else reversed(workers):
                        results[name] = exchange(
                            *workers[name],
                            frame,
                            candidate,
                            kind,
                            samples[name] if cycle > warmup else None,
                        )
                    match(results["rust"], results["python"], f"{kind} cycle {cycle}")
        match(
            state(roots["rust"], hunts), state(roots["python"], hunts), "worker state"
        )
    return {
        "rounds": rounds,
        "warmup_rounds": warmup,
        "matched_intents": rounds * 2,
        "matched_replies": rounds,
        "matched_terminal_episodes": rounds * 2,
        **{
            name: {metric: stats(values) for metric, values in times.items()}
            for name, times in samples.items()
        },
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument(
        "--ci", action="store_true", help="4 rounds after 2 warmups; no speed threshold"
    )
    mode.add_argument("--rounds", type=int, default=100)
    args = parser.parse_args()
    if not 1 <= args.rounds <= 2495:
        parser.error("rounds must fit within the 5000 retained episodes (1..2495)")
    print(json.dumps(measure(4, 2) if args.ci else measure(args.rounds, 5)))
