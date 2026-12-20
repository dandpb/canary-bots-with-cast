from unittest.mock import AsyncMock

import pytest
from test_protocol import observation

from canary_brain.experimental_router import route_dialogue
from canary_brain.protocol import Observation
from canary_brain.provider import DialogueRoute, Provider


def state(*hunts: str) -> Observation:
    data = observation()
    for verb in ("follow", "hold", "retreat"):
        data["actions"].append(
            {"id": verb, "action": verb, "description": verb, "ttl_ms": 500}
        )
    for index, target in enumerate(hunts):
        data["actions"].append(
            {
                "id": f"hunt:{index}",
                "action": "hunt",
                "description": f"Guide a prudent party hunt: Route {index} (any lvl, targets: {target})",
                "ttl_ms": 500,
            }
        )
    return Observation.model_validate(data)


@pytest.mark.parametrize(
    ("text", "candidate"),
    [
        ("Por favor, me acompanhe agora!", "follow"),
        ("Cola em mim.", "follow"),
        ("Me acompanha, bora!", "follow"),
        ("Não planeje agora, apenas me siga.", "follow"),
        ("Espere aqui por um momento!", "hold"),
        ("RECUe PARA O TEMPLO!", "retreat"),
        ("Compre mais poções, por favor.", "resupply"),
        ("Passe na loja e reponha o estoque de poções.", "resupply"),
        ("Me guia nos orcs, não nos trolls.", "hunt:1"),
        ("Me leva pra caçar Orc.", "hunt:1"),
        ("Bora caçar!", "hunt:0"),
    ],
)
async def test_exact_authorized_proposals(text, candidate):
    bot = AsyncMock(spec=Provider)
    obs = state("Troll", "Orc") if text != "Bora caçar!" else state("Orc")
    route = await route_dialogue(bot, obs, text, True)
    assert route.decision == "act"
    assert route.candidate_id == candidate
    assert route.reply and route.probability is None
    bot.route_dialogue.assert_not_called()


@pytest.mark.parametrize(
    "text", ["Me siga", "Planeje uma rota", "Me siga depois compre poções"]
)
async def test_authority_and_ordered_steps(text):
    bot = AsyncMock(spec=Provider)
    assert await route_dialogue(bot, state(), text, False) is None
    if text != "Me siga":
        assert await route_dialogue(bot, state(), text, True) is None
    bot.route_dialogue.assert_not_called()


@pytest.mark.parametrize(
    "text",
    ["Vai naquela de antes", "Escolha outra", "Me guia nos orcs", "Vamos caçar!"],
)
async def test_ambiguous_destinations_never_default_to_first(text):
    bot = AsyncMock(spec=Provider)
    result = await route_dialogue(bot, state("Orc", "Orc, Ghost"), text, True)
    assert result.decision == "clarify" and result.candidate_id is None
    assert result.reply.endswith("?")
    bot.route_dialogue.assert_not_called()


@pytest.mark.parametrize(
    "text", ["Me leva para caçar trolls", "Me guia nos orcs, não nos trolls"]
)
async def test_unknown_or_excluded_hunt_never_substituted(text):
    bot = AsyncMock(spec=Provider)
    result = await route_dialogue(
        bot, state("Orc, Troll" if "não" in text else "Troll Champion"), text, True
    )
    assert (
        result.decision == "converse" and result.candidate_id is None and result.reply
    )
    bot.route_dialogue.assert_not_called()


@pytest.mark.parametrize(
    "text",
    ["Me siga?", "Se chover, me siga", "Compre poções amanhã", "Quanto custa a outra?"],
)
async def test_no_command_for_questions_or_conditionals(text):
    bot = AsyncMock(spec=Provider)
    result = await route_dialogue(bot, state("Orc", "Troll"), text, True)
    assert result.decision == "converse" and not result.reply
    bot.route_dialogue.assert_not_called()


@pytest.mark.parametrize(
    "text", ["Vamos juntos", "Volta", "Me siga, bora comprar poções"]
)
async def test_unsupported_language_delegates_unchanged(text):
    bot = AsyncMock(spec=Provider)
    bot.route_dialogue.return_value = DialogueRoute("converse")
    obs = state()
    history = [{"speaker": "player", "text": "Venha"}]
    result = await route_dialogue(bot, obs, text, True, history)
    assert result is bot.route_dialogue.return_value
    bot.route_dialogue.assert_awaited_once_with(obs, text, True, history)
