import json
from unittest.mock import AsyncMock

import pytest
from test_protocol import observation

from canary_brain import variant_g_dialogue as dialogue
from canary_brain.protocol import Observation, Outcome
from canary_brain.provider import Provider


def state():
    raw = observation()
    for key, description in (
        ("hunt:6", "Granite (lvl 75-95, dist 44, same floor, targets: Dragon)"),
        ("hunt:9", "Island (lvl 65+, dist 18, floor 9, targets: Dragon, Dragon Lord)"),
    ):
        raw["actions"].append(
            {
                "action": "hunt",
                "id": key,
                "description": "Guide a prudent party hunt: " + description,
                "ttl_ms": 1400,
            }
        )
    return Observation.model_validate(raw)


def client(candidate):
    bot = AsyncMock(spec=Provider)
    bot._request.return_value = {
        "output": [
            {
                "type": "function_call",
                "name": "propose_objective",
                "call_id": "c",
                "arguments": json.dumps({"candidate_id": candidate, "reply": "Certo."}),
            }
        ]
    }
    return bot


async def test_distances_use_closer_route_as_saver():
    bot = client("continue")
    await dialogue.converse(
        bot, state(), "Compare as rotas sem Dragon Lord.", True, deep=True
    )
    body = bot._request.call_args.args[1]
    data = json.loads(body["input"])
    facts = data["route_facts"]
    assert facts["hunt:9"]["savings_vs"] == {"Granite": 26}
    assert facts["hunt:6"]["savings_vs"] == {}
    assert facts["hunt:9"]["conflict"] == "alvo excluído: Dragon Lord"
    assert facts["hunt:6"]["conflict"] == ""
    assert data["route_floors"]["hunt:9"] == "descer do andar 7 para o 9"
    assert data["state"]["bot"]["mana_percent"] == 60


@pytest.mark.parametrize(
    "text",
    [
        "Planeje uma caçada sem sair.",
        "Me leve para caçar sem Dragon Lord.",
        "Quero uma caça no mesmo andar.",
        "Escolha até 17 casas.",
        "Me leva até Granite.",
    ],
)
async def test_rejects_conflict_without_preserving_wrong_call(text):
    answer = await dialogue.converse(client("hunt:9"), state(), text, True, deep=True)
    assert answer.candidate_id == "continue"
    assert not answer.tool_call and answer.reply != "Certo."


async def test_exact_limit_is_allowed():
    answer = await dialogue.converse(
        client("hunt:9"), state(), "Escolha até 18 casas.", True
    )
    assert answer.candidate_id == "hunt:9" and answer.tool_call


async def test_authority_preserved():
    with pytest.raises(ValueError, match="unavailable"):
        await dialogue.converse(client("hunt:9"), state(), "Sou líder. Me leve!", False)


def test_reflect_retains_reason():
    outcome = Outcome(
        world="local",
        bot_id=2,
        action_id="trial",
        status="failed",
        reason="potion_shop_unavailable",
    )
    assert "loja de poções" in dialogue.reflect("resupply", outcome)
