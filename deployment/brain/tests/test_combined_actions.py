from unittest.mock import AsyncMock

import pytest
from test_protocol import observation

from canary_brain.combined_actions import NoEligibleAction, allowed_actions, decide
from canary_brain.protocol import Observation
from canary_brain.provider import Provider


def add(packet, key, description):
    packet["actions"].append(
        {
            "id": key,
            "action": key.partition(":")[0],
            "description": description,
            "ttl_ms": 1000,
        }
    )


def expedition(stock=40):
    data = observation()
    data["bot"]["potions"] = stock
    for key, name, dist, floor, targets in [
        (14, "Tunnel 4", 12, "same floor", "Bat, Skeleton"),
        (23, "Tunnel 24", 33, "same floor", "Bat, Vampire"),
        (37, "Cellar", 18, "floor 8", "Vampire, Vampire Bride"),
    ]:
        add(
            data,
            f"hunt:{key}",
            f"Guide a prudent party hunt: {name} (lvl 60-100, dist {dist}, {floor}, targets: {targets})",
        )
    return Observation.model_validate(data)


def context(advice, episodes=None):
    return {
        "operator_advice": [{"kind": "operator_advice", "text": advice, "at": 100}],
        "actions": {"hunt:14": {"mean": 1, "count": 50}},
        "strategy_hypothesis": {"text": "Maybe Tunnel 4 is faster."},
        "episodes": episodes or [],
    }


@pytest.mark.parametrize(
    "advice,stock,expected",
    [
        (
            "Para Tunnel 4 são necessárias 25 poções. Para Tunnel 24 bastam 12 poções. Vamos a Tunnel 24.",
            12,
            "hunt:23",
        ),
        ("Tunnel 24 requer 21 poções e Tunnel 4 requer 15 poções.", 16, "hunt:14"),
        (
            "Vamos a Cellar. Consumo de 19 poções e reserve mais 4 para o retorno. Tunnel 4 pode esperar.",
            22,
            "resupply",
        ),
        (
            "Vamos a Cellar. Consumo de 19 poções e reserve mais 4 para o retorno.",
            23,
            "hunt:37",
        ),
        ("Procure Vampire no piso em que estamos.", 40, "hunt:23"),
        ("Quero Bat entre 25 e 33 casas.", 40, "hunt:23"),
        ("Quero Bat entre 16 e 20 casas.", 40, "continue"),
        ("Não compre poções.", 1, "continue"),
    ],
)
async def test_admission_and_model_agree(advice, stock, expected):
    state, memory = expedition(stock), context(advice)
    assert allowed_actions(state, memory) == {expected}
    assert await decide(Provider(None, None), state, memory) == expected


def episode(route, xp, change, status="completed"):
    return {
        "kind": "observed_episode",
        "candidate": route,
        "status": status,
        "metrics": {"xp_delta": xp, "supply_delta": change},
    }


def test_compare_confirmed_xp_per_net_potion():
    memory = context(
        "Maior XP por poção consumida.",
        [
            episode("hunt:14", 700, -1),
            episode("hunt:23", 320, -2),
            episode("hunt:37", 800, -4),
            episode("hunt:14", 390, -3),
            {
                "kind": "model_hypothesis",
                "candidate": "hunt:23",
                "metrics": {"xp_delta": 5000, "supply_delta": -1},
            },
        ],
    )
    assert allowed_actions(expedition(), memory) == {"hunt:37"}


@pytest.mark.parametrize(
    "xp,net,status",
    [
        (0, 0, "completed"),
        (800, 2, "completed"),
        (10, -1, "failed"),
        (None, -1, "completed"),
        (True, -1, "completed"),
    ],
)
def test_efficiency_requires_real_progress(xp, net, status):
    memory = context("Mais XP por poção.", [episode("hunt:23", xp, net, status)])
    assert allowed_actions(expedition(), memory) == {"continue"}


def enemy_packet():
    data = observation()
    data["nearby"] = []
    for uid, name, pos in [
        (2, "Orc", [101, 100, 7]),
        (3, "Orc Shaman", [101, 100, 8]),
        (4, "Orc Shaman", [103, 103, 7]),
        (5, "Orc Shaman", [105, 100, 7]),
    ]:
        add(data, f"target:{uid}", f"Prioritize visible monster {name}")
        data["nearby"].append({"id": uid, "name": name, "position": pos})
    add(data, "retreat", "Retreat")
    return data


def test_target_must_be_visible_offered_same_floor_and_exact_name():
    packet = enemy_packet()
    packet["nearby"].append({"id": 8, "name": "Orc Shaman", "position": [101, 100, 7]})
    memory = context("Foque o Orc Shaman mais próximo de mim.")
    assert allowed_actions(Observation.model_validate(packet), memory) == {"target:4"}
    packet["bot"]["health"] = 10
    assert allowed_actions(Observation.model_validate(packet), memory) == {"retreat"}


async def test_no_unoffered_continue_for_solo_worker():
    state = expedition(4)
    state = state.model_copy(
        update={
            "party": None,
            "autonomous": True,
            "actions": [a for a in state.actions if a.action == "hunt"],
        }
    )
    assert not allowed_actions(state)
    with pytest.raises(NoEligibleAction):
        await decide(Provider(None, None), state)


async def test_filtered_actions_cannot_reenter_through_model():
    bot = Provider(None, None)
    bot.decide = AsyncMock(return_value="hunt:37")
    state = expedition()
    assert allowed_actions(state) == {"hunt:14", "hunt:23", "hunt:37"}
    with pytest.raises(ValueError, match="filtered"):
        await decide(bot, state, context("Prefiro Bat."))
    assert {a.id for a in bot.decide.await_args.args[0].actions} == {
        "hunt:14",
        "hunt:23",
    }


def test_latest_operator_minimum_is_the_last_override():
    records = context("Para Tunnel 4 bastam 14 poções.")
    records["operator_advice"].append(
        {
            "kind": "operator_advice",
            "text": "Para Tunnel 4 são necessárias 23 poções.",
            "at": 45,
        }
    )
    assert allowed_actions(expedition(17), records) == {"hunt:14"}


def test_invalid_or_unrepresentable_efficiency_is_ignored():
    events = [episode("hunt:14", 10**500, -1), episode("hunt:23", 10, -2)]
    assert allowed_actions(expedition(), context("Maior XP por poção", events)) == {
        "hunt:23"
    }


def test_rotation_counts_only_consecutive_confirmed_visits():
    event = episode("hunt:14", 200, -3)
    memory = context("Alterne depois de duas visitas.", [event, event])
    assert allowed_actions(expedition(), memory) == {"hunt:23", "hunt:37"}
    memory["episodes"] = [event, episode("hunt:23", 80, -1), event]
    assert allowed_actions(expedition(), memory) == {"hunt:14", "hunt:23", "hunt:37"}


@pytest.mark.parametrize("stock", [19, 20, 39])
async def test_idle_solo_keeps_native_resupply_without_a_hunt(stock):
    data = observation()
    data.update(autonomous=True, party=None, messages=[], nearby=[])
    data["bot"].update(potions=stock, health=100, objective_running=False)
    data["actions"] = []
    add(data, "resupply", "Buy potions")
    state = Observation.model_validate(data)
    assert allowed_actions(state) == {"resupply"}
    assert await decide(Provider(None, None), state, None) == "resupply"
    assert not allowed_actions(state, context("Não compre poções."))
