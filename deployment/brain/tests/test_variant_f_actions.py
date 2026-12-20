from unittest.mock import AsyncMock

import pytest
from test_protocol import observation

from canary_brain.protocol import Observation
from canary_brain.provider import Provider
from canary_brain.variant_f_actions import decide


def scene(stock, *, health=100, level="lvl 60-90"):
    p = observation()
    p["bot"].update(potions=stock, health=health)
    p["actions"].extend(
        [
            {
                "id": "hunt:51",
                "action": "hunt",
                "description": f"Guide a prudent party hunt: Island ({level}, dist 4, same floor, targets: Tiger)",
                "ttl_ms": 850,
            },
            {
                "id": "retreat",
                "action": "retreat",
                "description": "Return",
                "ttl_ms": 850,
            },
        ]
    )
    return Observation.model_validate(p)


@pytest.mark.parametrize(
    "stock,advice,expected",
    [
        (12, "Para Island, mantenha pelo menos 12 poções.", "hunt:51"),
        (11, "Para Island, mantenha pelo menos 12 poções.", "resupply"),
        (24, "Para Island, mantenha pelo menos 25 poções.", "resupply"),
        (12, "Para Jungle, mantenha pelo menos 12 poções.", "resupply"),
        (10, "Para tigres, compre se tiver menos de 10 poções.", "hunt:51"),
    ],
)
async def test_minimum_only_for_matching_route(stock, advice, expected):
    bot = Provider(None, None)
    bot._request = AsyncMock()
    memory = {"episodes": [{"kind": "operator_advice", "text": advice}]}
    assert await decide(bot, scene(stock), memory) == expected
    bot._request.assert_not_awaited()


@pytest.mark.parametrize("level", ["lvl 81+", "lvl <=79", "lvl 60-75", "lvl ?"])
async def test_ineligible_hunt_does_not_prompt_restock(level):
    assert await decide(Provider(None, None), scene(3, level=level)) == "continue"


async def test_emergency_has_priority():
    assert await decide(Provider(None, None), scene(1, health=18)) == "retreat"


async def test_ignore_hypotheses_and_reopen_route_after_success():
    bot = Provider(None, None)
    assert (
        await decide(
            bot,
            scene(3),
            {
                "episodes": [
                    {
                        "kind": "model_hypothesis",
                        "text": "Island com pelo menos 1 poções",
                    }
                ]
            },
        )
        == "resupply"
    )
    fail = {
        "kind": "observed_episode",
        "candidate": "hunt:51",
        "status": "failed",
        "reason": "route_unavailable",
    }
    assert await decide(bot, scene(40), {"episodes": [fail, fail]}) == "continue"
    assert (
        await decide(
            bot,
            scene(40),
            {
                "episodes": [
                    fail,
                    fail,
                    {**fail, "status": "completed", "reason": "hunt_progress"},
                ]
            },
        )
        == "hunt:51"
    )


async def test_confirmed_consecutive_visits_rotate_without_inference():
    packet = scene(25)
    second = packet.actions[2].model_copy(
        update={
            "id": "hunt:63",
            "description": packet.actions[2].description.replace("Island", "Grove"),
        }
    )
    state = packet.model_copy(update={"actions": [*packet.actions, second]})
    guidance = {"kind": "operator_advice", "text": "Alterne depois de duas visitas."}
    visit = {"kind": "observed_episode", "candidate": "hunt:51", "status": "completed"}
    bot = Provider(None, None)
    bot._request = AsyncMock(
        return_value={
            "answers": [{"name": "action", "type": "choice", "choice": "hunt:51"}]
        }
    )
    assert await decide(bot, state, {"episodes": [guidance, visit, visit]}) == "hunt:63"
    bot._request.assert_not_awaited()
    assert (
        await decide(
            bot,
            state,
            {"episodes": [guidance, visit, {**visit, "kind": "model_hypothesis"}]},
        )
        == "hunt:51"
    )
    bot._request.assert_awaited_once()
