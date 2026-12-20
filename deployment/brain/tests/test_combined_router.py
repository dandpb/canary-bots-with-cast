from unittest.mock import AsyncMock

import pytest
from test_protocol import observation

from canary_brain.combined_router import route_dialogue
from canary_brain.protocol import Observation
from canary_brain.provider import DialogueRoute, Provider


def state(reverse=False):
    raw = observation()
    raw["nearby"] = [
        {"id": 5, "name": "Dragon", "position": [104, 104, 7]},
        {"id": 6, "name": "Dragon", "position": [105, 100, 7]},
        {"id": 7, "name": "Dragon", "position": [106, 100, 7]},
    ]
    for key, desc in {
        "hunt:4": "Guide a prudent party hunt: Tower (lvl 60-85, dist 35, floor 8, targets: Hydra, Dragon Lord)",
        "hunt:5": "Guide a prudent party hunt: Lake (lvl 60-85, dist 35, same floor, targets: Dragon, Hydra)",
        "hunt:6": "Guide a prudent party hunt: Hills (lvl 90+, dist 35, same floor, targets: Dragon, Hydra)",
        "target:5": "Prioritize visible monster Dragon",
        "target:6": "Prioritize visible monster Dragon",
        "hold": "Hold position",
    }.items():
        raw["actions"].append(
            {"id": key, "action": key.split(":")[0], "description": desc, "ttl_ms": 500}
        )
    if reverse:
        raw["actions"].reverse()
        raw["nearby"].reverse()
    return Observation.model_validate(raw)


@pytest.mark.parametrize(
    ("text", "expected"),
    [
        ("Foca o dragão mais distante!", "target:6"),
        ("Priorize o Dragon mais longe de você agora", "target:6"),
        ("Mira no Dragon mais próximo", "target:5"),
        ("Me guia para caçar onde tem Hydra e Dragon Lord juntos.", "hunt:4"),
        ("Bora caçar dragões e hidras!", "hunt:5"),
        ("Me guia até Tower pra caçar Dragon Lord", "hunt:4"),
        ("Mudei de ideia, fica aqui mesmo!", "hold"),
    ],
)
@pytest.mark.parametrize("reverse", [True, False])
async def test_only_matching_eligible_offer(text, expected, reverse):
    bot = AsyncMock(spec=Provider)
    result = await route_dialogue(bot, state(reverse), text, True)
    assert result.decision == "act" and result.candidate_id == expected
    assert result.reply and expected not in result.reply
    bot.route_dialogue.assert_not_called()


@pytest.mark.parametrize(
    "change", ["missing", "wrong_floor", "tie", "unknown", "duplicate", "malformed"]
)
async def test_relative_target_requires_all_offered_positions(change):
    obs = state()
    if change == "missing":
        obs.nearby.pop(0)
    elif change == "wrong_floor":
        obs.nearby[0]["position"] = [104, 104, 8]
    elif change == "tie":
        obs.nearby[0]["position"] = [105, 104, 7]
    elif change == "unknown":
        obs.nearby[0]["name"] = "Dragon Lord"
    elif change == "duplicate":
        obs.nearby.append(obs.nearby[0])
    else:
        obs.nearby[0]["position"] = [True, 1, 7]
    result = await route_dialogue(
        AsyncMock(spec=Provider), obs, "Foca o dragão mais longe", True
    )
    assert result.decision == "clarify" and not result.candidate_id


@pytest.mark.parametrize(
    "text",
    [
        "Me guia à rota de 35 casas",
        "Me leva até a caça com 35 casas que eu tinha em mente.",
    ],
)
async def test_tied_routes_list_only_eligible_names(text):
    bot = AsyncMock(spec=Provider)
    result = await route_dialogue(bot, state(), text, True)
    assert result.decision == "clarify" and not result.candidate_id
    assert "Tower" in result.reply and "Lake" in result.reply
    assert "Hills" not in result.reply and "hunt:" not in result.reply
    bot.route_dialogue.assert_not_called()


@pytest.mark.parametrize(
    "text",
    [
        "Foca o Dragon mais perto?",
        "Não foca o Dragon mais perto",
        "Se eu pedir, me leva à rota de 35 casas",
        "Me leva pra caçar hidras e lobos",
        "Me leva na rota de 42 casas",
        "Me leva pra caçar Dragon e Hydra amanhã",
    ],
)
async def test_no_substitution_or_unintended_action(text):
    bot = AsyncMock(spec=Provider)
    result = await route_dialogue(bot, state(), text, True)
    assert result.decision != "act" and not result.candidate_id
    bot.route_dialogue.assert_not_called()


async def test_authority_and_sequence_reach_no_router():
    bot = AsyncMock(spec=Provider)
    assert await route_dialogue(bot, state(), "Foca o dragão mais longe", False) is None
    assert (
        await route_dialogue(bot, state(), "Me siga, depois espere aqui", True) is None
    )
    bot.route_dialogue.assert_not_called()


@pytest.mark.parametrize("decision", ["act", "clarify"])
async def test_provider_choice_preserves_metadata_without_technical_labels(decision):
    bot = AsyncMock(spec=Provider)
    bot.route_dialogue.return_value = DialogueRoute(
        decision, "hunt:4", 0.78, "Bora! hunt:4 (Tower)"
    )
    obs = state()
    result = await route_dialogue(bot, obs, "Partiu Tower!", True)
    assert result.decision == decision and "hunt:" not in result.reply
    assert result.probability == 0.78
    bot.route_dialogue.assert_awaited_once()
