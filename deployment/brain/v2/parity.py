"""Drive Controller.handle with a list sink and compare learned shadow receipts."""

import argparse
import asyncio
import json
import math
import random
import tempfile
import time
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

from benchmark import HERE, stats

from canary_brain import controller, learning, supervision
from canary_brain.store import Store


class Tape(random.Random):
    """Share uniform variates, preserving Python's real weighted choices."""

    def random(self):
        if not self.values:
            raise AssertionError("unexpected random draw")
        return self.values.pop(0)

    def choice(self, seq):
        return seq[int(self.values.pop() * len(seq))]


class Offline:
    async def decide(self, snapshot, memory):
        return self.preferred


def match(actual, expected, where):
    if (
        isinstance(expected, float)
        and isinstance(actual, (int, float))
        and math.isclose(actual, expected, rel_tol=1e-12, abs_tol=1e-12)
    ):
        return
    if (
        isinstance(expected, dict)
        and isinstance(actual, dict)
        and expected.keys() == actual.keys()
    ):
        for k in expected:
            match(actual[k], expected[k], f"{where}.{k}")
        return
    if actual != expected:
        raise AssertionError(f"{where}: {actual!r} != {expected!r}")


def packet(index, bot):
    actions = [
        {
            "id": name,
            "action": name.partition(":")[0],
            "ttl_ms": 5000,
            "description": name,
        }
        for name in (
            "continue",
            "hold",
            "retreat",
            "hunt:1",
            "hunt:2",
            "hunt:3",
            "resupply",
        )
    ]
    return {
        "type": "observation",
        "version": 1,
        "sequence": index + 1,
        "captured_ms": (index + 1) * 60000,
        "lease": f"lab:{bot}:{index}:1",
        "world": "lab",
        "objective_generation": index,
        "mode": "shadow",
        "autonomous": True,
        "actions": actions,
        "bot": {
            "id": bot,
            "name": "Pilot",
            "level": 103,
            "vocation": 2,
            "state": "awake",
            "position": [510, 300, 7],
            "health": 95,
            "mana": 55,
            "potions": 10 if index % 13 in (1, 2) else 30,
            "xp": 700,
            "alive": True,
        },
    }


def terminal(index):
    metrics = {
        "progress": 0.8,
        "elapsed_seconds": 95,
        "xp_delta": index * 10,
        "danger": 0.2,
        "level": 103,
        "supply_delta": -3,
        "novelty": 0.35,
        "party_distance": 7,
    }
    return [
        ("completed", "ok", metrics),
        ("failed", "death", {"deaths": 1}),
        ("failed", "route_unavailable", {}),
        ("completed", "ok", {"progress": 1, "elapsed_seconds": 60, "defeats_delta": 2}),
        ("failed", "objective_timeout", {"elapsed_seconds": 310}),
        ("cancelled", "new_objective", {}),
        ("expired", "stale", {}),
        ("rejected", "lost", {}),
        ("completed", "no_yield", {"progress": 1, "elapsed_seconds": 12}),
        ("completed", "ok", metrics),
        ("completed", "ok", metrics),
    ][index % 11]


async def compare(directory, bots, rounds):
    store = Store(directory / "reference.db")
    tape = Tape(7)
    sent = []
    model = Offline()
    worker = controller.Controller(
        store,
        model,
        sent.append,
        mode="active",
        roster=set(),
        max_active_bots=bots,
        max_awake_bots=bots,
    )
    admissions = []
    faults = []

    def record(bot, kind, data, key=None):
        if kind == "decision" and data.get("phase") == "admission":
            admissions.append(data["reason"])
        if kind == "lifecycle" and data.get("phase") in (
            "native_fallback",
            "local_policy_fallback",
        ):
            faults.append(data)

    worker.record = record
    worker.policy.rng = tape
    rng = random.Random(407)
    rust = await asyncio.create_subprocess_exec(
        str(HERE / "target/release/brain-replay"),
        "--new",
        str(directory / "rust.db"),
        stdin=asyncio.subprocess.PIPE,
        stdout=asyncio.subprocess.PIPE,
    )

    async def send(event):
        rust.stdin.write(json.dumps(event, separators=(",", ":")).encode() + b"\n")
        async with asyncio.timeout(5):
            await rust.stdin.drain()
            return json.loads(await rust.stdout.readline())

    timers = {"controller": [], "replay": []}
    clock = SimpleNamespace(time=lambda: now, monotonic=lambda: now)
    counts = {
        "observations": 0,
        "receipts": 0,
        "explored": 0,
        "rewarded": 0,
        "state_comparisons": 0,
        "vetoes": 0,
    }
    try:
        with (
            patch.object(controller, "time", clock),
            patch.object(learning, "time", clock),
            patch.object(supervision, "time", clock),
        ):
            for index in range(rounds):
                now = 1000000.0 + index * 60
                for bot in range(1, bots + 1):
                    where = f"round={index} bot={bot}"
                    obs = packet(index, bot)
                    explore, pick = rng.random(), rng.random()
                    tape.values = [explore, pick]
                    model.preferred = (
                        "hunt:3"
                        if index % 7 == 3 and index % 13 not in (1, 2)
                        else None
                    )
                    worker.next_awake_model_at = 0 if model.preferred else math.inf
                    sent.clear()
                    admissions.clear()
                    tick = time.perf_counter_ns()
                    await worker.handle(obs | {"mode": "active"})
                    await worker.drain()
                    elapsed = (time.perf_counter_ns() - tick) / 1e6
                    tick = time.perf_counter_ns()
                    result = await send(
                        {
                            "event": "observe",
                            "at": now,
                            "observation": obs,
                            "preferred": model.preferred,
                            "draw": {"explore": explore, "pick": pick},
                        }
                    )
                    replay_ms = (time.perf_counter_ns() - tick) / 1e6
                    if index >= 2:
                        timers["controller"].append(elapsed)
                        timers["replay"].append(replay_ms)
                    counts["observations"] += 1
                    intents = [p for p in sent if p["type"] == "intent"]
                    if faults:
                        raise AssertionError((where, faults))
                    if not intents:
                        match(
                            result["reason"],
                            admissions[0] if admissions else "no_offer",
                            where,
                        )
                        counts["vetoes"] += 1
                        continue
                    [intent] = intents
                    action = intent["action_id"]
                    if "intent" not in result:
                        raise AssertionError(
                            (
                                where,
                                result,
                                intent,
                                model.preferred,
                                worker.supervisor.state(bot),
                            )
                        )
                    shadow_id = result["intent"]["action_id"]
                    match(result["intent"] | {"action_id": action}, intent, where)
                    episode = store.get("episode", action)
                    context = episode["context"]
                    match(result["context"], context, where)
                    selection = episode["selection"]
                    if selection:
                        counts["explored"] += int(selection["exploring"])
                        selected = {
                            k: v for k, v in selection.items() if k != "offered"
                        }
                        match(
                            result["selection"],
                            selected | {"candidate_id": intent["candidate_id"]},
                            where,
                        )
                    else:
                        match(result["selection"], None, where)
                    final = terminal(index)
                    events = [final, final]
                    if index % 3 == 0:
                        events[0:0] = [("accepted", "ok", {}), ("running", "ok", {})]
                    for n, (status, reason, metrics) in enumerate(events):
                        receipt = {
                            "type": "outcome",
                            "world": "lab",
                            "bot_id": bot,
                            "action_id": action,
                            "status": status,
                            "reason": reason,
                            "metrics": metrics,
                        }
                        await worker.handle(receipt)
                        observed = await send(
                            {
                                "event": "receipt",
                                "at": now,
                                "outcome": receipt | {"action_id": shadow_id},
                            }
                        )
                        counts["receipts"] += 1
                        if n == len(events) - 1:
                            match(observed, {"reason": "ignored"}, where)
                        else:
                            recorded = store.get("episode", action)
                            match(observed["terminal"], recorded["terminal"], where)
                            match(observed["reward"], recorded.get("reward"), where)
                            counts["rewarded"] += int(
                                recorded.get("reward") is not None
                            )
                    state = await send(
                        {"event": "inspect", "bot": bot, "context": context}
                    )
                    match(
                        state["actions"], worker.policy.statistics(bot, context), where
                    )
                    match(
                        state["recent"],
                        store.get("recent", str(bot)) or {"actions": [], "last": {}},
                        where,
                    )
                    counts["state_comparisons"] += 1
        if (
            counts["state_comparisons"] + counts["vetoes"] != bots * rounds
            or not counts["state_comparisons"]
        ):
            raise AssertionError(
                "expected a decision and learned-state comparison on each turn"
            )
        return counts | {k: stats(v) for k, v in timers.items()}
    finally:
        rust.stdin.close()
        try:
            await asyncio.wait_for(rust.wait(), 5)
        except TimeoutError:
            rust.kill()
            await rust.wait()
        await worker.close()
        if rust.returncode:
            raise RuntimeError("Rust replay exited abnormally")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--bots", type=int, default=6)
    parser.add_argument("--rounds", type=int, default=64)
    args = parser.parse_args()
    if args.rounds < 3 or not 1 <= args.bots <= 10:
        parser.error("use at least three rounds with one to ten bots")
    with tempfile.TemporaryDirectory() as tmp:
        print(json.dumps(asyncio.run(compare(Path(tmp), args.bots, args.rounds))))
