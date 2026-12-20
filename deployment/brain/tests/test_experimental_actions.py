from unittest.mock import AsyncMock

import pytest
from test_protocol import observation

from canary_brain.experimental_actions import decide
from canary_brain.protocol import Observation
from canary_brain.provider import Provider


def state(*offers, **fields):
    packet = observation()
    packet["bot"].update(fields)
    packet["actions"] = [
        {"id": key, "action": key.split(":")[0], "description": key, "ttl_ms": 750}
        for key in offers
    ]
    return Observation.model_validate(packet)


def client(choice):
    bot = Provider(None, None)
    bot._request = AsyncMock(
        return_value={
            "answers": [{"type": "choice", "name": "action", "choice": choice}]
        }
    )
    return bot


@pytest.mark.parametrize(
    "offers,fields,expected",
    [
        (["continue"], {}, "continue"),
        (["resupply", "hunt:2"], {"potions": 20}, "hunt:2"),
        (["resupply", "retreat", "continue"], {"health": 39}, "retreat"),
        (
            ["retreat", "continue"],
            {"health": 9, "objective_running": True, "objective": "retreat"},
            "continue",
        ),
        (["resupply", "hunt:2", "continue"], {"potions": 19}, "resupply"),
        (["continue", "resupply"], {"objective_running": True}, "continue"),
    ],
)
async def test_only_eligible_actions_and_no_restart(offers, fields, expected):
    bot = client(None)
    assert await decide(bot, state(*offers, **fields)) == expected
    bot._request.assert_not_awaited()


@pytest.mark.parametrize(
    "update",
    [
        {"nearby": [{"id": 12}]},
        {"party": None, "autonomous": False},
        {
            "party": {
                "leader_id": 9,
                "members": [7, 9],
                "status": [
                    {"id": 9, "health": 20, "position": [1, 2, 3], "online": True}
                ],
            }
        },
        {"messages": [{"id": "m", "player_id": 9, "text": "Pare."}]},
    ],
)
async def test_no_forced_restock_when_context_is_uncertain(update):
    bot = client("continue")
    packet = state("continue", "resupply").model_dump()
    assert (
        await decide(bot, Observation.model_validate({**packet, **update}))
        == "continue"
    )
    bot._request.assert_awaited_once()


async def test_idle_hunt_uses_history_offered_ids_and_shortest_deadline():
    bot = client("hunt:32")
    packet = state("resupply", "hunt:32", "continue", "hunt:25", potions=20)
    memory = {"operator_advice": "Vamos aos trolls."}
    assert await decide(bot, packet, memory) == "hunt:32"
    endpoint, body, timeout = bot._request.await_args.args
    assert endpoint == "decisions" and timeout == 0.75
    context = body["input"][0]["content"][0]["data"]
    assert context["experience"] == memory
    assert not {"lease", "messages"} & context.keys()
    assert [c["value"] for c in body["questions"][0]["choices"]] == [
        "hunt:32",
        "continue",
        "hunt:25",
    ]


@pytest.mark.parametrize("choice", ["hunt:99", "resupply", None])
async def test_reject_choice_outside_filtered_offer(choice):
    with pytest.raises(ValueError):
        await decide(
            client(choice), state("continue", "hunt:1", "resupply", potions=32)
        )
