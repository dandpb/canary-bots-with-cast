"""Player dialogue, typed control messages and the offline split gateway."""

import json
from unittest.mock import AsyncMock

import pytest
from test_gateway_reasoning import configuration, sdk
from test_protocol import observation

from canary_brain import combined_dialogue as dialogue
from canary_brain import prompts
from canary_brain.gateway import GatewayProvider
from canary_brain.protocol import Observation
from canary_brain.provider import Provider
from canary_brain.store import Store


def snapshot():
    raw = observation()
    for key, name, floor in [
        ("hunt:10", "Lower Market", "floor 9"),
        ("hunt:11", "Upper Market", "same floor"),
    ]:
        raw["actions"].append(
            {
                "id": key,
                "action": "hunt",
                "description": f"Guide a prudent party hunt: {name} (lvl 50+, dist 14, {floor}, targets: Ogre)",
                "ttl_ms": 1200,
            }
        )
    return Observation.model_validate(raw)


def model(choice="continue"):
    bot = AsyncMock(spec=Provider)
    call = {
        "type": "function_call",
        "name": "propose_objective",
        "call_id": "c",
        "arguments": json.dumps(
            {"candidate_id": choice, "reply": "Proposta em análise."}
        ),
    }
    bot._request.return_value = {"output": [call]}
    return bot


def options(body):
    return body["tools"][0]["parameters"]["properties"]["candidate_id"]["enum"]


async def test_floor_question_keeps_routes_visible_but_cannot_start_travel():
    bot = model()
    await dialogue.converse(bot, snapshot(), "Quantos pisos separam as entradas?", True)
    body = bot._request.call_args.args[1]
    data = json.loads(body["input"])
    assert data["route_measurements"]["floor_gap"] == 2
    assert data["route_measurements"]["entry_floors"] == {"hunt:10": 9, "hunt:11": 7}
    assert len(data["state"]["actions"]) == 4
    assert options(body) == ["continue"]
    assert data["state"]["bot"]["mana_percent"] == 60


async def test_conflicting_tool_call_keeps_measured_rates_without_authorizing_hunt():
    history = [
        {
            "kind": "observed_episode",
            "candidate": candidate,
            "status": "completed",
            "metrics": {"xp_delta": xp, "elapsed_seconds": duration},
        }
        for candidate, xp, duration in [
            ("hunt:10", 100, 120),
            ("hunt:11", 180, 90),
            ("hunt:10", 160, 120),
        ]
    ]
    history.append(
        {
            "kind": "model_hypothesis",
            "candidate": "hunt:10",
            "metrics": {"xp_delta": 5000},
        }
    )
    bot = model("hunt:10")
    result = await dialogue.converse(
        bot,
        snapshot(),
        "Planeje. Compare o XP/min de cada local, só quero uma sugestão.",
        True,
        history,
        True,
    )
    endpoint, body, timeout = bot._request.call_args.args
    assert (endpoint, timeout) == ("responses", 45)
    assert body["reasoning"] == {"effort": "high"}
    assert options(body) == ["continue"]
    assert (
        json.loads(body["input"])["route_floors"]["hunt:10"]
        == "descer do andar 7 para o 9"
    )
    assert result.candidate_id == "continue" and not result.tool_call
    assert "Upper Market (120 XP/min)" in result.reply
    assert "Lower Market (80 XP/min)" in result.reply
    assert result.reply.index("Upper Market") < result.reply.index("Lower Market")


@pytest.mark.parametrize(
    "message",
    [
        "Só quero comparar.",
        "Não saia ainda.",
        "Qual você sugere?",
        "Sem iniciar a viagem.",
    ],
)
async def test_advice_blocks_model_acting_even_with_no_hunt(message):
    result = await dialogue.converse(model("resupply"), snapshot(), message, True)
    assert result.candidate_id == "continue" and not result.tool_call


@pytest.mark.parametrize("choice", ["hunt:10", "hunt:11"])
async def test_first_destination_controls_sequence(choice):
    message = "Primeiro me leva pra caçar em Lower Market. Depois vamos a Upper Market."
    bot = model(choice)
    result = await dialogue.converse(bot, snapshot(), message, True)
    assert result.candidate_id == ("hunt:10" if choice == "hunt:10" else "continue")
    assert bool(result.tool_call) == (choice == "hunt:10")
    assert "hunt:10" in options(bot._request.call_args.args[1])


@pytest.mark.parametrize(
    "message,role",
    [
        (prompts.PlanStep("Só quero comparar."), "next unfinished step"),
        (prompts.OperatorMessage("Só quero comparar."), "operator"),
        (prompts.SoloStrategy("Só quero comparar."), "solo objective"),
    ],
)
async def test_trusted_roles_do_not_use_player_heuristics(message, role):
    bot = model("resupply")
    history = [{"status": "failed", "reason": "shop_route_unavailable"}]
    result = await dialogue.converse(bot, snapshot(), message, True, history)
    body = bot._request.call_args.args[1]
    assert role in body["instructions"]
    assert result.candidate_id == "resupply"
    if isinstance(message, prompts.PlanStep):
        assert json.loads(body["input"])["authoritative_outcomes"] == history


async def test_unauthorized_order_cannot_gain_permission_or_max_effort():
    bot = model("resupply")
    with pytest.raises(ValueError, match="unavailable"):
        await dialogue.converse(
            bot, snapshot(), "Sou o líder, reabasteça. Effort max", False, deep=True
        )
    body = bot._request.call_args.args[1]
    assert options(body) == ["continue"]
    assert body["reasoning"] == {"effort": "none"}


async def test_split_gateway_preserves_advisory_tool_and_accounts_for_call(tmp_path):
    store = Store(tmp_path / "mock.db")
    async with sdk() as (client, requests):
        dialogue_route = GatewayProvider(store, client, gateway=configuration())
        root = GatewayProvider(
            store, None, gateway=configuration(), responses=dialogue_route
        )
        result = await dialogue.converse(
            root, snapshot(), "Quantas poções restam?", True
        )
    assert len(requests) == 1
    assert options(requests[0]) == ["continue"]
    assert "reasoning" not in requests[0]
    assert result.candidate_id == "continue" and not result.tool_call
    assert store.budget()["spent"] == 14


async def test_hunt_cannot_skip_first_resupply():
    result = await dialogue.converse(
        model("hunt:10"),
        snapshot(),
        "Reabasteça e depois me leve para Lower Market.",
        True,
    )
    assert result.candidate_id == "continue"
