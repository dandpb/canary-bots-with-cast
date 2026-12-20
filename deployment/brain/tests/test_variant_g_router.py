from unittest.mock import AsyncMock

import pytest
from test_protocol import observation

from canary_brain.protocol import Observation
from canary_brain.provider import DialogueRoute, Provider
from canary_brain.variant_g_router import route_dialogue, validate_hunt


def state(reverse=False):
    raw = observation()
    for key, desc in {
        "hunt:1": "Guide a prudent party hunt: Fire Cave (lvl 25-100, dist 35, floor 8, targets: Dragon, Hydra)",
        "hunt:2": "Guide a prudent party hunt: Fire Cave East (lvl 25-100, dist 50, same floor, targets: Dragon Lord, Hydra)",
        "hunt:3": "Guide a prudent party hunt: Shore (lvl 95+, dist 2, same floor, targets: Hydra)",
        "target:1": "Prioritize visible monster Dragon",
        "target:2": "Prioritize visible monster Dragon Lord",
    }.items():
        raw["actions"].append(
            {"id": key, "action": key.split(":")[0], "description": desc, "ttl_ms": 500}
        )
    if reverse:
        raw["actions"].reverse()
    return Observation.model_validate(raw)


@pytest.mark.parametrize(
    ("text", "decision", "candidate"),
    [
        ("Me guia até Fire Cave pra caçar hidras agora!", "act", "hunt:1"),
        ("Me leva pra Fire Cave East, não pra Fire Cave.", "act", "hunt:2"),
        ("Me leva até Fire Cave para caçar Dragon Lord.", "converse", None),
        ("Me guia até Fire Cave, não até Fire Cave.", "converse", None),
        ("Quero caçar dragões em Fire Cave East, me leva lá!", "converse", None),
        ("Quero caçar Dragon Lord em Fire Cave East, me guia lá!", "act", "hunt:2"),
        ("Me leva na dos dragões.", "act", "hunt:1"),
        ("Me guia nas hidras, não nos dragões.", "act", "hunt:2"),
        ("Me guia nas hidras.", "clarify", None),
        ("Me guia até Shore.", "converse", None),
        ("Troca o foco do Dragon pro Dragon Lord agora!", "act", "target:2"),
        ("Me guia até Fire Cave amanhã.", "converse", None),
        ("Me guia até Fire Cave, mas não agora.", "converse", None),
        ("Me guia até Fire Cave?", "converse", None),
        ("Não me guia até Fire Cave.", "converse", None),
    ],
)
@pytest.mark.parametrize("reverse", [False, True])
async def test_constraints(text, decision, candidate, reverse):
    bot = AsyncMock(spec=Provider)
    result = await route_dialogue(bot, state(reverse), text, True)
    assert result.decision == decision
    assert result.candidate_id == candidate
    bot.route_dialogue.assert_not_called()


@pytest.mark.parametrize("wrong", ["hunt:2", "hunt:3", "hunt:404"])
async def test_wrong_decision_does_not_trigger_a_second_request(wrong):
    bot = AsyncMock(spec=Provider)
    bot.route_dialogue.return_value = DialogueRoute("act", wrong)
    obs = state()
    result = await route_dialogue(
        bot, obs, "Partiu Fire Cave, vamos caçar Dragon!", True
    )
    assert result.candidate_id is None and result.reply
    bot.route_dialogue.assert_awaited_once()


async def test_no_substitution_or_invented_authority():
    bot = AsyncMock(spec=Provider)
    obs = state()
    assert await route_dialogue(bot, obs, "Me leva até Fire Cave.", False) is None
    bot.route_dialogue.assert_not_called()
    assert (
        validate_hunt(obs, "Me leva até Fire Cave pra caçar Hydra.", "hunt:1") is None
    )
    assert validate_hunt(obs, "Me leva até Fire Cave pra caçar Hydra.", "hunt:2")
    assert validate_hunt(obs, "Vamos caçar Dragon Lord", "hunt:1")
    assert validate_hunt(obs, "Partiu Fire Cave sem escadas!", "hunt:1")
    assert validate_hunt(obs, "Hunt até 34 casas", "hunt:1")
    assert validate_hunt(obs, "Hunt até 35 casas", "hunt:1") is None
    assert validate_hunt(obs, "Hunt sem Dragon Lord", "hunt:1") is None
    assert validate_hunt(obs, "Hunt sem Dragon Lord", "hunt:2")
