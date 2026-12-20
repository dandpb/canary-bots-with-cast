from unittest.mock import AsyncMock

import pytest
from test_protocol import observation

from canary_brain import variant_f_actions, variant_g_actions
from canary_brain.protocol import Observation
from canary_brain.provider import Provider


def scene(stock=40):
    data = observation()
    data["bot"].update(potions=stock)
    for key, name, distance, floor, targets in [
        (90, "Harbor", 60, "same floor", "Pirate Marauder"),
        (91, "Mire", 12, "floor 8", "Hydra, Dragon Lord"),
        (92, "Lawn", 32, "same floor", "Hydra, Dragon"),
    ]:
        data["actions"].append(
            {
                "id": f"hunt:{key}",
                "action": "hunt",
                "ttl_ms": 900,
                "description": f"Guide a prudent party hunt: {name} (lvl 55-90, dist {distance}, {floor}, targets: {targets})",
            }
        )
    return Observation.model_validate(data)


@pytest.mark.parametrize(
    "text,stock,expected",
    [
        (
            "A reserva geral é de 30 poções. Vamos a Harbor. Para Harbor, o mínimo é de 16 poções.",
            16,
            "hunt:90",
        ),
        ("Vamos a Lawn. Lawn exige 22 poções, Mire exige 12 poções.", 21, "resupply"),
        ("Vamos a Lawn. Lawn exige 22 poções, Mire exige 12 poções.", 22, "hunt:92"),
        ("Para piratas, leve pelo menos 11 poções. Vamos a Harbor.", 11, "hunt:90"),
        ("Mantenha pelo menos 30 poções.", 29, "resupply"),
        ("Quero uma caçada de Hydra, mas sem Dragon Lord.", 35, "hunt:92"),
        ("Procure Hydra no mesmo andar. Prefiro a menor distância.", 45, "hunt:92"),
        ("Só Hydra no andar 8.", 35, "hunt:91"),
        ("Prefiro o ponto de Hydra mais perto.", 50, "hunt:91"),
        ("Quero Dragon Lord no mesmo andar.", 35, "continue"),
    ],
)
async def test_scope_and_eligibility(text, stock, expected):
    assert (
        await variant_g_actions.decide(
            Provider(None, None), scene(stock), {"operator_advice": text}
        )
        == expected
    )


async def test_xp_rate_compares_last_observed_results():
    def episode(key, delta, seconds):
        return {
            "candidate": f"hunt:{key}",
            "kind": "observed_episode",
            "status": "completed",
            "reason": "hunt_progress",
            "metrics": {"xp_delta": delta, "elapsed_seconds": seconds},
        }

    memory = {
        "operator_advice": "Quero caçar Hydra onde fiz mais XP por minuto.",
        "episodes": [episode(91, 999, 10), episode(91, 600, 120), episode(92, 400, 60)],
    }
    assert (
        await variant_g_actions.decide(Provider(None, None), scene(), memory)
        == "hunt:92"
    )


async def test_validator_rejects_ineligible_fallback(monkeypatch):
    monkeypatch.setattr(variant_f_actions, "decide", AsyncMock(return_value="hunt:90"))
    with pytest.raises(ValueError, match="route constraints"):
        await variant_g_actions.decide(
            Provider(None, None), scene(), {"operator_advice": "Quero caçar Hydra."}
        )


async def test_preserve_emergency_retreat():
    data = scene().model_dump()
    data["bot"]["health"] = 14
    data["actions"].append(
        {"id": "retreat", "action": "retreat", "ttl_ms": 500, "description": "Return"}
    )
    assert (
        await variant_g_actions.decide(
            Provider(None, None),
            Observation.model_validate(data),
            {"operator_advice": "Vamos a Mire."},
        )
        == "retreat"
    )


@pytest.mark.parametrize(
    "text,stock,expected",
    [
        ("Quero a rota Mire para caçar piratas.", 40, "continue"),
        ("Quero a rota Lawn para caçar Hydra.", 40, "hunt:92"),
        ("Quero uma hunt com pelo menos 300 XP em Harbor.", 25, "hunt:90"),
        ("Quero Hydra a menos de 25 casas.", 15, "resupply"),
        (
            "Quero a rota Mire com pelo menos 20 poções e pelo menos 500 XP.",
            28,
            "hunt:91",
        ),
    ],
)
async def test_do_not_mix_constraints_or_units(text, stock, expected):
    assert (
        await variant_g_actions.decide(
            Provider(None, None), scene(stock), {"operator_advice": text}
        )
        == expected
    )


@pytest.mark.parametrize(
    "text", ["Vamos a Mire para caçar trolls.", "Quero a rota Canyon para caçar Hydra."]
)
async def test_missing_destination_or_monster_cannot_be_substituted(text):
    assert (
        await variant_g_actions.decide(
            Provider(None, None), scene(), {"operator_advice": text}
        )
        == "continue"
    )
