from unittest.mock import AsyncMock

import pytest
from test_protocol import observation

from canary_brain.protocol import Observation
from canary_brain.provider import DialogueRoute, Provider
from canary_brain.variant_f_router import route_dialogue


def state(reverse=False):
    raw = observation()
    for key, desc in {
        "hunt:1": "Guide a prudent party hunt: North Bay (lvl 25-50, targets: Pirate Marauder, Troll)",
        "hunt:2": "Guide a prudent party hunt: East Bay (lvl 25-50, targets: Pirate Corsair, Wolf)",
        "target:7": "Prioritize visible monster Cyclops",
        "target:8": "Prioritize visible monster Cyclops Drone",
        "hold": "Hold position briefly",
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
        ("Me guia até East Bay pra caçar piratas agora!", "act", "hunt:2"),
        ("Me leva para North Bay para caçar pirata.", "act", "hunt:1"),
        ("Me guia até North Bay pra caçar lobos!", "converse", None),
        ("Me guia até South Bay pra caçar piratas!", "converse", None),
        ("Me leva na dos piratas.", "clarify", None),
        ("Bora caçar piratas!", "clarify", None),
        ("Me leva nos piratas, não nos lobos.", "act", "hunt:1"),
        ("Me guia nos lobos!", "act", "hunt:2"),
        ("Me leva na dos dragões.", "converse", None),
        ("Mudei de ideia, fica aqui mesmo!", "act", "hold"),
        ("Pensando melhor, espere aqui.", "act", "hold"),
        ("Foca o Cyclops Drone!", "act", "target:8"),
        ("Foque no ciclope!", "act", "target:7"),
        ("Foca o Cyclops Guard!", "converse", None),
        ("Não me guia até East Bay pra caçar piratas.", "converse", None),
        ("Me leva na North Bay se puder.", "converse", None),
        ("Me guia até East Bay amanhã.", "converse", None),
        ("Me guia até North Bay?", "converse", None),
    ],
)
@pytest.mark.parametrize("reverse", [False, True])
async def test_bound_order(text, decision, candidate, reverse):
    bot = AsyncMock(spec=Provider)
    result = await route_dialogue(bot, state(reverse), text, True)
    assert result.decision == decision
    assert result.candidate_id == candidate
    if decision == "clarify":
        assert "North Bay" in result.reply and "East Bay" in result.reply
    if decision == "act":
        assert result.reply and result.probability is None
    bot.route_dialogue.assert_not_called()


async def test_preserves_authority_and_delegate_history():
    bot = AsyncMock(spec=Provider)
    obs = state()
    assert await route_dialogue(bot, obs, "Foca o Cyclops!", False) is None
    bot.route_dialogue.assert_not_called()
    history = [{"speaker": "player", "text": "Boa noite!"}]
    bot.route_dialogue.return_value = DialogueRoute("converse")
    assert (
        await route_dialogue(bot, obs, "Tudo bem", True, history)
        is bot.route_dialogue.return_value
    )
    bot.route_dialogue.assert_awaited_once_with(obs, "Tudo bem", True, history)
