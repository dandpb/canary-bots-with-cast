"""Worker-level regression checks without a credential or transport."""

import time

import pytest
from pydantic import ValidationError
from test_controller import awake_observation
from test_protocol import observation

from canary_brain.combined import CombinedPolicy
from canary_brain.controller import Controller
from canary_brain.protocol import Observation
from canary_brain.provider import Provider
from canary_brain.runtime import Configuration
from canary_brain.store import Store


class Offline(Provider):
    def __init__(self):
        self.requests = []

    async def _request(self, endpoint, body, timeout, **kwargs):
        self.requests.append(endpoint)
        raise AssertionError("unexpected API call")


def test_worker_policy_is_opt_in(tmp_path):
    defaults = {
        "socket_directory": tmp_path,
        "state_file": tmp_path / "state",
        "bots": [7],
    }
    assert Configuration(**defaults).brain_policy == "standard"
    assert Configuration(**defaults, brain_policy="combined").provider == "openai"
    for provider in ("native", "fake"):
        with pytest.raises(ValidationError, match="combined policy"):
            Configuration(**defaults, brain_policy="combined", provider=provider)


def worker(tmp_path, **kwargs):
    sent = []
    controller = Controller(
        Store(tmp_path / "state.db"),
        CombinedPolicy(Offline()),
        sent.append,
        mode="active",
        **kwargs,
    )
    return controller, sent


def hunt(uid, low=70):
    return {
        "id": f"hunt:{uid}",
        "action": "hunt",
        "description": f"Guide a prudent party hunt: Arch {uid} (lvl {low}-110, dist 26, same floor, targets: Bonebeast, Mummy)",
        "ttl_ms": 5000,
    }


def test_terminal_facts_are_scoped_and_chronological(tmp_path):
    brain, _ = worker(tmp_path)
    state = Observation.model_validate(observation())
    for i, overrides in enumerate(
        [
            {},
            {"world": "other"},
            {"bot": 8},
            {"terminal": False},
            {"status": "proposed"},
            {"status": "cancelled", "reason": "left_party"},
        ]
    ):
        brain.store.put(
            "episode",
            str(i),
            {
                "bot": 7,
                "world": state.world,
                "candidate": "hunt:4",
                "status": "completed",
                "terminal": True,
            }
            | overrides,
        )
    facts = brain._observed_episodes(state, 3)
    assert [v["source"] for v in facts] == ["0", "5"]
    assert "left_party" in facts[-1]["factual_summary"]
    assert not hasattr(brain.model, "reflect")


@pytest.mark.parametrize("limited", [True, False])
async def test_exploration_and_awake_fallback_respect_eligibility(tmp_path, limited):
    brain, sent = worker(tmp_path, roster={65001}, max_awake_bots=2, learning=True)
    if limited:
        brain.next_awake_model_at = time.monotonic() + 60
    packet = awake_observation(65002)
    packet["bot"]["potions"] = 40
    packet["actions"] = [hunt(1, 99), hunt(2)]
    await brain.handle(packet)
    await brain.drain()
    intents = [x for x in sent if x["type"] == "intent"]
    assert [x["candidate_id"] for x in intents] == ["hunt:2"]
    record = brain.store.get("episode", intents[0]["action_id"])
    assert record["selection"]["offered"] == ["hunt:2"]
    assert brain.model.provider.requests == []


async def test_ineligible_single_offer_is_not_a_shortcut(tmp_path):
    brain, sent = worker(tmp_path, roster={65001}, max_awake_bots=2)
    packet = awake_observation(65002)
    packet["bot"]["potions"] = 40
    packet["actions"] = [hunt(1, 99)]
    await brain.handle(packet)
    await brain.drain()
    assert not any(x["type"] == "intent" for x in sent)
    assert brain.model.provider.requests == []


@pytest.mark.parametrize(
    "text,expected",
    [
        ("Me leva pra caçar onde tem Bonebeast e Mummy juntos.", "hunt:2"),
        ("Me leva pra caçar onde tem Larva e Mummy juntos.", None),
    ],
)
async def test_controller_consumes_local_reply_without_remote_call(
    tmp_path, text, expected
):
    brain, sent = worker(tmp_path)
    packet = observation()
    packet.update(mode="active", messages=[{"id": "m", "player_id": 9, "text": text}])
    packet["bot"]["potions"] = 40
    packet["actions"].append(hunt(2))
    await brain.handle(packet)
    await brain.drain()
    assert brain.model.provider.requests == []
    assert any(p["type"] == "reply" and p["text"] for p in sent)
    assert [p["candidate_id"] for p in sent if p["type"] == "intent"] == (
        [expected] if expected else []
    )


async def test_advisory_skips_immediate_routers(tmp_path, monkeypatch):
    from unittest.mock import AsyncMock

    from canary_brain.provider import Proposal

    brain, sent = worker(tmp_path)
    packet = observation()
    packet.update(
        mode="active",
        messages=[
            {
                "id": "m",
                "player_id": 9,
                "text": "Me leva para Arch 2, não inicie a viagem.",
            }
        ],
    )
    packet["actions"].append(hunt(2))
    packet["bot"]["potions"] = 40
    monkeypatch.setattr(CombinedPolicy, "route_dialogue", AsyncMock())
    monkeypatch.setattr(
        CombinedPolicy,
        "converse",
        AsyncMock(return_value=Proposal("hunt:2", "Sugestão.", "low")),
    )
    await brain.handle(packet)
    await brain.drain()
    brain.model.route_dialogue.assert_not_awaited()
    brain.model.converse.assert_awaited_once()
    assert not any(p["type"] == "intent" for p in sent)


async def test_strategy_separates_worlds(tmp_path, monkeypatch):
    from unittest.mock import AsyncMock

    from canary_brain.provider import Proposal

    brain, _ = worker(tmp_path)
    data = observation()
    data.update(autonomous=True, party=None)
    snapshot = Observation.model_validate(data)
    brain.latest[snapshot.bot.id] = snapshot
    for world in [snapshot.world, "another"]:
        brain.store.put(
            "episode",
            world,
            {
                "bot": snapshot.bot.id,
                "world": world,
                "terminal": True,
                "candidate": "continue",
                "status": "completed",
                "metrics": {},
            },
        )
    monkeypatch.setattr(
        CombinedPolicy,
        "converse",
        AsyncMock(return_value=Proposal("continue", "Teste.", "low")),
    )
    await brain._autonomous_strategy(snapshot)
    assert [f["source"] for f in brain.model.converse.await_args.args[3]] == [
        snapshot.world
    ]
    assert (
        brain.store.get("autonomous_strategy", str(snapshot.bot.id))["world"]
        == snapshot.world
    )
