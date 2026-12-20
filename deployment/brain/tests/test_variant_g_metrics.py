import pytest
from test_protocol import observation

from canary_brain.protocol import Observation
from canary_brain.variant_g_metrics import routes


def state(details="lvl 10-19, dist 12, same floor, targets: Dragon Lord, Orc Shaman"):
    data = observation()
    data["actions"].append(
        {
            "id": "hunt:55",
            "action": "hunt",
            "description": f"Guide a prudent party hunt: Tower ({details})",
            "ttl_ms": 1500,
        }
    )
    return Observation.model_validate(data)


def test_offers_include_level_ineligible_routes_for_comparison():
    route = routes(state())["hunt:55"]
    assert (route.name, route.distance, route.floor) == ("Tower", 12, 7)
    assert route.accepts_level(10) and route.accepts_level(19)
    assert not route.accepts_level(9) and not route.accepts_level(20)
    assert route.matches_target("Dragon Lords")
    assert route.matches_target("Xamãs Orcs")
    assert not route.matches_target("Dragon")
    assert not route.matches_target("dragões")
    assert not route.matches_target("orc")


@pytest.mark.parametrize(
    "level,low,high",
    [("any lvl", None, None), ("lvl <=80", None, 80), ("lvl 70+", 70, None)],
)
def test_partial_bounds_and_floor(level, low, high):
    route = routes(state(f"{level}, dist 0, floor 8"))["hunt:55"]
    assert (route.min_level, route.max_level) == (low, high)
    assert route.floor == 8 and route.distance == 0 and not route.targets


@pytest.mark.parametrize(
    "details",
    [
        "lvl 20-10, dist 2, floor 7",
        "lvl 20+, dist 1, floor 16",
        "any lvl, dist -1, floor 8",
        "any lvl, dist 3, floor 8, targets: Dragon, ",
        "any lvl, dist 3",
    ],
)
def test_malformed_details_ignored(details):
    assert not routes(state(details))


def observed(**data):
    return {
        "kind": "observed_episode",
        "status": "completed",
        "candidate": "hunt:55",
        "metrics": {"elapsed_seconds": 150, "xp_delta": 100},
        **data,
    }


def test_rate_ignores_unverified_data_and_does_not_reuse_old_measurement():
    memory = [observed(), observed(kind="model_hypothesis", metrics={})]
    assert routes(state(), memory)["hunt:55"].xp_per_minute == 40
    memory.append(observed(status="failed"))
    assert routes(state(), memory)["hunt:55"].xp_per_minute is None


@pytest.mark.parametrize("seconds", [0, -1, True, None, float("inf"), "60"])
def test_missing_or_invalid_duration(seconds):
    event = observed(metrics={"xp_delta": 90, "elapsed_seconds": seconds})
    assert routes(state(), [event])["hunt:55"].xp_per_minute is None
