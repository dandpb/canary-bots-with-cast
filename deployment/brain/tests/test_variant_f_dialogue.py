import json
from unittest.mock import AsyncMock

import pytest
from test_protocol import observation

from canary_brain import variant_f_dialogue as dialogue
from canary_brain.protocol import Observation, Outcome
from canary_brain.provider import Provider


@pytest.mark.parametrize(
    "authorized,deep,effort",
    [(True, True, "high"), (True, False, "none"), (False, True, "none")],
)
async def test_floor_context_preserves_e_contract(authorized, deep, effort):
    bot = AsyncMock(spec=Provider)
    bot._request.return_value = {
        "output": [
            {
                "type": "function_call",
                "call_id": "a",
                "name": "propose_objective",
                "arguments": json.dumps(
                    {"candidate_id": "continue", "reply": "Só uma ideia."}
                ),
            }
        ]
    }
    raw = observation()
    for n, floor in enumerate(["floor 9", "floor 4", "same floor", "unknown"]):
        raw["actions"].append(
            {
                "action": "hunt",
                "id": f"hunt:{n}",
                "description": f"Route (lvl 20+, dist 25, {floor}, targets: Orc)",
                "ttl_ms": 1200,
            }
        )
    state = Observation.model_validate(raw)
    response = await dialogue.converse(
        bot, state, "Compare os andares.", authorized, deep=deep
    )
    body = bot._request.call_args.args[1]
    data = json.loads(body["input"])
    assert response.effort == effort
    assert body["tools"][0]["strict"]
    assert data["state"]["bot"]["mana_percent"] == 60
    if deep and authorized:
        assert data["route_floors"] == {
            "hunt:0": "descer do andar 7 para o 9",
            "hunt:1": "subir do andar 7 para o 4",
            "hunt:2": "mesmo andar (7)",
        }
    else:
        assert "route_floors" not in data
    if not authorized:
        assert body["tools"][0]["parameters"]["properties"]["candidate_id"]["enum"] == [
            "continue"
        ]


def outcome(status, reason, **metrics):
    return Outcome(
        world="world",
        bot_id=7,
        action_id="trial",
        status=status,
        reason=reason,
        metrics=metrics,
    )


@pytest.mark.parametrize(
    "candidate,status,reason,phrase",
    [
        ("resupply", "failed", "potion_shop_unavailable", "loja de poções"),
        ("resupply", "failed", "shop_route_unavailable", "rota disponível até a loja"),
        (
            "target:2",
            "rejected",
            "candidate_no_longer_eligible",
            "alvo deixou de ser elegível",
        ),
        ("hunt:3", "failed", "no_confirmed_combat_progress", "Não houve progresso"),
        ("retreat", "failed", "return_route_unavailable", "rota de volta"),
        ("retreat", "completed", "party_rejoined", "Voltei ao grupo"),
        ("hold", "completed", "hold_finished", "espera terminou"),
    ],
)
def test_reflection_preserves_reason(candidate, status, reason, phrase):
    report = dialogue.reflect(candidate, outcome(status, reason))
    assert phrase in report and reason not in report
    assert "compra" not in report and "derrotado" not in report


def test_reflection_keeps_partial_progress_and_avoids_unsupported_claims():
    report = dialogue.reflect(
        "hunt:4", outcome("failed", "objective_timeout", xp_delta=12, defeats_delta=1)
    )
    assert "+12 XP" in report and "1 derrota" in report and "prazo" in report
    for status, reason in [
        ("running", "party_rejoined"),
        ("failed", "party_rejoined"),
        ("failed", "Voltei ao grupo!"),
    ]:
        assert "Voltei" not in dialogue.reflect("retreat", outcome(status, reason))
