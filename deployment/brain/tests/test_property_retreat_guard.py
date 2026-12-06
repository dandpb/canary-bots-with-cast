"""Retreat-route guard invariants (F-bot-retreat-hiatus): a retreat is
unavailable exactly when a recorded failure is close by (same world, same
floor, Chebyshev distance at most three) while the bot is healthy enough to
keep fighting; while blocked, offers never re-propose the failed route and
the block expires or yields to explicit retries."""

from property_generators import SeededCase
from test_protocol import observation

from canary_brain.controller import Controller
from canary_brain.protocol import Observation, Outcome
from canary_brain.store import Store
from canary_brain.testing import FakeProvider

WORLD = "world-a"


def console(tmp_path, monkeypatch, clock_value=10_000.0, name="state.db"):
    clock = [clock_value]
    monkeypatch.setattr("canary_brain.supervision.time.time", lambda: clock[0])
    controller = Controller(
        Store(tmp_path / name), FakeProvider(), lambda _: None, "active"
    )
    packet = observation()
    packet.update(autonomous=True, party=None, mode="active")
    packet["actions"] += [
        {
            "id": "retreat",
            "action": "retreat",
            "description": "Run to depot",
            "ttl_ms": 5000,
        },
        {"id": "hunt:3", "action": "hunt", "description": "Rotworms", "ttl_ms": 5000},
    ]
    snapshot = Observation.model_validate(packet)
    controller.latest[7] = snapshot
    return controller, snapshot, clock


def move(snapshot, position, health):
    bot = snapshot.bot.model_copy(update={"position": list(position), "health": health})
    return snapshot.model_copy(update={"bot": bot})


def plant_failure(controller, world=WORLD, position=(1100, 1100, 7)):
    controller.supervisor.state(7)["retreat_route_failure"] = {
        "world": world,
        "position": list(position),
        "until": 9e12,
    }


def test_property_retreat_unavailable_truth_table_holds_at_every_boundary(
    tmp_path, monkeypatch
):
    checked = 0
    for seed in range(24):
        case = SeededCase(seed)
        controller, snapshot, _ = console(tmp_path, monkeypatch, clock_value=seed)
        failure_present = case.rng.random() < 0.6
        world = "other" if failure_present and case.rng.random() < 0.3 else WORLD
        if failure_present:
            plant_failure(controller, world=world)
        else:
            controller.supervisor.state(7).pop("retreat_route_failure", None)
        health = case.pick((0, 79, 80, 81, 100))
        floor = case.pick((7, 7, 8))
        dx, dy = case.pick((0, 1, 3, 4, -3)), case.pick((0, 2, 3, 4))
        candidate = move(snapshot, (1100 + dx, 1100 + dy, floor), health)
        expected = (
            failure_present
            and health >= 80
            and world == WORLD
            and floor == 7
            and max(abs(dx), abs(dy)) <= 3
        )
        actual = controller.supervisor.retreat_unavailable(candidate)
        checked += 1
        if actual != expected:
            case.fail(
                f"retreat_unavailable({health=}, {dx=}, {dy=}, {floor=}, "
                f"{world=}, {failure_present=}) returned {actual}, "
                f"expected {expected}"
            )
    assert checked >= 24, "truth table did not exercise every generated case"
    # Boundary anchors: distance exactly three still blocks, four does not,
    # and health 79 loses eligibility while 80 keeps it.
    anchors = [
        ((1103, 1100, 7), 80, True, "distance exactly 3 on the same floor"),
        ((1104, 1100, 7), 80, False, "distance 4 is outside the block"),
        ((1100, 1100, 8), 80, False, "a different floor is outside the block"),
        ((1100, 1100, 7), 79, False, "health 79 must be allowed to retreat"),
        ((1097, 1100, 7), 100, True, "distance 3 on the negative axis"),
    ]
    for position, health, expected, label in anchors:
        controller, snapshot, _ = console(
            tmp_path, monkeypatch, name=f"anchor-{health}-{position[0]}.db"
        )
        plant_failure(controller)
        actual = controller.supervisor.retreat_unavailable(
            move(snapshot, position, health)
        )
        if actual != expected:
            case = SeededCase(abs(position[0]) + health)
            case.fail(f"{label}: retreat_unavailable returned {actual}")


def test_property_blocked_route_is_not_re_offered_until_retried_or_cleared(
    tmp_path, monkeypatch
):
    controller, snapshot, _clock = console(tmp_path, monkeypatch)
    plant_failure(controller)
    # Stand next to the failed spot so the block actually applies.
    healthy = move(snapshot, (1100, 1100, 7), 90)
    offered = controller.supervisor.offers(healthy)
    ids = {item.id for item in offered.actions}
    assert "retreat" not in ids, (
        "a retreat route that just failed nearby was re-offered while blocked"
    )
    retried = controller.supervisor.offers(healthy, retry_retreat=True)
    assert "retreat" in {item.id for item in retried.actions}, (
        "an explicit retry request must keep the retreat candidate"
    )
    # Unavailability clears when the bot moves away from the failed spot...
    away = move(snapshot, (1100 + 4, 1100, 7), 90)
    assert not controller.supervisor.retreat_unavailable(away), (
        "moving beyond Chebyshev distance 3 must clear the retreat block"
    )
    # ...or when the bot is hurt enough that retreating becomes urgent.
    hurt = move(snapshot, snapshot.bot.position, 70)
    assert not controller.supervisor.retreat_unavailable(hurt), (
        "a hurt bot (health < 80) must be allowed to retreat again"
    )
    assert "retreat" in {
        item.id for item in controller.supervisor.offers(hurt).actions
    }, "the hurt bot's offers must include the retreat candidate again"


def test_property_a_failed_return_route_outcome_blocks_only_that_shape(
    tmp_path, monkeypatch
):
    for reason, status, should_block in (
        ("return_route_unavailable", "failed", True),
        ("objective_timeout", "failed", False),
        ("return_route_unavailable", "completed", False),
    ):
        controller, snapshot, _ = console(
            tmp_path, monkeypatch, name=f"outcome-{reason}-{status}.db"
        )
        controller.store.put(
            "episode",
            f"act-{reason}-{status}",
            {"candidate": "retreat", "bot": 7, "world": WORLD},
        )
        controller.supervisor.outcome(
            Outcome(
                world=WORLD,
                bot_id=7,
                action_id=f"act-{reason}-{status}",
                status=status,
                reason=reason,
            )
        )
        state = controller.supervisor.state(7)
        blocked = "retreat_route_failure" in state
        assert blocked == should_block, (
            f"outcome (status={status}, reason={reason}) blocked={blocked}, "
            f"expected {should_block}"
        )
        if should_block:
            offered = controller.supervisor.offers(
                move(snapshot, snapshot.bot.position, 90)
            )
            assert "retreat" not in {item.id for item in offered.actions}, (
                "the freshly failed route was immediately re-offered"
            )
