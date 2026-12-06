"""Strategy-cooldown invariant (F-bot-retreat-hiatus): the solo explorer's
autonomous strategy hypothesis is offered at most once per (world, actionable
set, terminal episode) context per cooldown window — 600 s after any context
change, 3600 s while the context repeats — with the boundary values counted
as due."""

import json
import random
from typing import Any

from test_protocol import observation

import canary_brain.controller as controller_mod
from canary_brain.controller import Controller
from canary_brain.provider import Proposal
from canary_brain.store import Store

ADVANCES = (1.0, 599.0, 600.0, 601.0, 3599.0, 3600.0, 3601.0, 7200.0)
WORLDS = ("world-a", "world-b")


class CountingModel:
    def __init__(self) -> None:
        self.converse_calls = 0

    async def decide(self, snapshot, memory):
        hunts = [item.id for item in snapshot.actions if item.action == "hunt"]
        return hunts[0] if hunts else "continue"

    async def converse(self, snapshot, text, authorized, *args):
        self.converse_calls += 1
        return Proposal("hunt:7", "Hipótese de estratégia.", "low")


def packet(world, sequence, hunts, captured_ms):
    data = observation()
    data.update(world=world, autonomous=True, party=None, mode="active")
    data["sequence"] = sequence
    data["captured_ms"] = captured_ms
    data["actions"] = [
        {"id": name, "action": "hunt", "description": name, "ttl_ms": 5000}
        for name in hunts
    ]
    return data


async def test_property_strategy_calls_respect_context_change_and_cooldown(
    tmp_path, monkeypatch
):
    for seed in range(2):
        now = [10_000.0]
        monkeypatch.setattr(controller_mod.time, "time", lambda now=now: now[0])
        model = CountingModel()
        sent: list[str] = []
        sink: list[dict[str, Any]] = []
        controller = Controller(
            Store(tmp_path / f"s{seed}.db"), model, sink.append, "active"
        )
        rng = random.Random(seed)
        # Every timeline exercises the two boundaries up front: elapsed == 600
        # with an unchanged context (fires: due at exactly the cooldown) and
        # elapsed == 601 with an unchanged context (throttled into the 3600 s
        # window). The rest is a seeded random interleaving of waits, world
        # changes, actionable-set changes and terminal episodes.
        timeline: list[dict[str, Any]] = [
            {"advance": 0.0, "world": 0, "hunts": ("hunt:7", "hunt:8")},
            {"advance": 600.0, "world": 0, "hunts": ("hunt:7", "hunt:8")},
            {"advance": 601.0, "world": 0, "hunts": ("hunt:7", "hunt:8")},
        ]
        for index in range(5):
            timeline.append(
                {
                    "advance": rng.choice(ADVANCES),
                    "world": rng.randrange(2),
                    "hunts": rng.choice(
                        (
                            ("hunt:7", "hunt:8"),
                            ("hunt:7", "hunt:9"),
                            ("hunt:8", "hunt:9"),
                        )
                    ),
                    "complete": rng.random() < 0.3,
                }
            )
        last_fire = 0.0
        last_key: str | None = None
        terminal: str | None = None
        expected_fires = 0
        for step in timeline:
            now[0] += step["advance"]
            world = WORLDS[step["world"]]
            hunts = step["hunts"]
            complete = step.get("complete", False) and bool(sent)
            if complete:
                terminal = sent[-1]
            key = json.dumps([world, sorted(hunts), terminal])
            cooldown = 3600.0 if key == last_key else 600.0
            if now[0] - last_fire >= cooldown:
                expected_fires += 1
                last_fire = now[0]
                last_key = key
            data = packet(
                world, len(timeline) + step["world"], hunts, int(now[0] * 1000)
            )
            if complete:
                await controller.handle(
                    {
                        "version": 1,
                        "type": "outcome",
                        "world": world,
                        "action_id": sent[-1],
                        "bot_id": 7,
                        "status": "completed",
                        "reason": "done",
                        "metrics": {"elapsed_seconds": 400.0, "xp_delta": 500.0},
                    }
                )
            await controller.handle(data)
            await controller.drain()
            sent.extend(
                item["action_id"] for item in sink if item.get("type") == "intent"
            )
        assert model.converse_calls == expected_fires, (
            f"strategy calls followed the wrong cooldown schedule: "
            f"{model.converse_calls} calls, expected {expected_fires} "
            f"[seed={seed}]"
        )
