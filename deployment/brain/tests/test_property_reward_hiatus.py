"""Reward-hiatus invariants (F-bot-retreat-hiatus): a sustainably low-reward
solo hunt is excluded for a bounded, doubling hiatus; recovery clears the
offense; unsampled, non-solo, operator-run and non-hunt episodes are never
touched; and the hiatus only ever removes candidates."""

from typing import Any

import pytest
from test_protocol import observation

from canary_brain.controller import Controller
from canary_brain.learning import VERSION
from canary_brain.protocol import Observation, Outcome
from canary_brain.store import Store
from canary_brain.supervision import (
    REWARD_HIATUS_BASE_SECONDS,
    REWARD_HIATUS_LOW_MEAN,
    REWARD_HIATUS_MAX_SECONDS,
    REWARD_HIATUS_MIN_SAMPLES,
    REWARD_HIATUS_RECOVERY_MEAN,
)
from canary_brain.testing import FakeProvider

CANDIDATE = "hunt:77"
CONTEXT = "v1:1:1:1:7:0:0"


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
            "id": "hunt:77",
            "action": "hunt",
            "description": "Edron rotworms",
            "ttl_ms": 5000,
        },
        {
            "id": "hunt:12",
            "action": "hunt",
            "description": "Carlin goblins",
            "ttl_ms": 5000,
        },
    ]
    snapshot = Observation.model_validate(packet)
    controller.latest[7] = snapshot
    return controller, snapshot, clock


def plant(controller, count, mean, bot=7, context=CONTEXT, candidate=CANDIDATE):
    controller.policy.store.put(
        "policy",
        f"{bot}:{context}",
        {
            "version": VERSION,
            "actions": {candidate: {"count": count, "mean": mean, "updated": 0.0}},
        },
    )


def trigger(controller, snapshot, status="completed"):
    episode: dict[str, Any] = {"candidate": CANDIDATE, "context": CONTEXT}
    state = controller.supervisor.state(7)
    outcome = Outcome(world=snapshot.world, bot_id=7, action_id="a1", status=status)
    controller.supervisor.reward_hiatus(outcome, episode, state, snapshot)
    return state


def test_property_hiatus_duration_doubles_and_never_exceeds_the_cap(
    tmp_path, monkeypatch
):
    controller, snapshot, clock = console(tmp_path, monkeypatch)
    plant(controller, REWARD_HIATUS_MIN_SAMPLES, 0.0)
    durations = []
    for expected_level in range(1, 7):
        state = trigger(controller, snapshot)
        entry = state.get("avoided", {}).get(CANDIDATE)
        expected = min(
            REWARD_HIATUS_BASE_SECONDS * (2 ** (expected_level - 1)),
            REWARD_HIATUS_MAX_SECONDS,
        )
        if entry is None:
            assert False, f"hiatus level {expected_level} never triggered"
        assert entry["until"] == clock[0] + expected, (
            f"hiatus duration at level {expected_level} is not {expected}s"
        )
        durations.append(entry["until"] - clock[0])
        clock[0] += 1
        controller.supervisor.state(7)["avoided"].pop(CANDIDATE)
    assert durations == [1800, 3600, 7200, 7200, 7200, 7200]
    assert max(durations) <= REWARD_HIATUS_MAX_SECONDS


def test_property_hiatus_sample_mean_and_scope_gates_hold_at_the_boundaries(
    tmp_path, monkeypatch
):
    for count in (REWARD_HIATUS_MIN_SAMPLES - 1, REWARD_HIATUS_MIN_SAMPLES):
        for mean in (REWARD_HIATUS_LOW_MEAN, REWARD_HIATUS_RECOVERY_MEAN):
            controller, snapshot, _clock = console(
                tmp_path, monkeypatch, name=f"hiatus-{count}-{mean}.db"
            )
            plant(controller, count, mean)
            state = trigger(controller, snapshot)
            if count < REWARD_HIATUS_MIN_SAMPLES:
                assert CANDIDATE not in state.get("avoided", {}), (
                    f"hiatus fired with only {count} samples "
                    f"[count={count}, mean={mean}]"
                )
            elif mean >= REWARD_HIATUS_RECOVERY_MEAN:
                assert CANDIDATE not in state.get("avoided", {}), (
                    f"recovered mean {mean} must not be excluded"
                )
                assert not state.get("reward_hiatus_offenses", {}).get(CANDIDATE), (
                    f"recovered mean {mean} must clear the offense counter"
                )
            else:
                assert CANDIDATE in state.get("avoided", {}), (
                    f"sustainably low mean {mean} with {count} samples must be excluded"
                )


@pytest.mark.parametrize(
    "change",
    ["party", "operator", "frozen", "resupply", "pending_status", "middle_mean"],
)
def test_property_hiatus_never_touches_out_of_scope_episodes(
    tmp_path, monkeypatch, change
):
    for seed in range(4):
        controller, snapshot, _clock = console(
            tmp_path, monkeypatch, clock_value=seed, name=f"scope-{seed}.db"
        )
        plant(controller, 50, 0.0)
        episode = {"candidate": CANDIDATE, "context": CONTEXT}
        status = "completed"
        if change == "party":
            packet = observation()
            packet.update(autonomous=True, mode="active")
            snapshot = Observation.model_validate(packet)
            controller.latest[7] = snapshot
        elif change == "operator":
            controller.supervisor.state(7)["automatic"] = False
        elif change == "frozen":
            controller.memory_mode = "frozen"
        elif change == "resupply":
            episode["candidate"] = "resupply"
        elif change == "pending_status":
            status = "running"
        elif change == "middle_mean":
            plant(controller, 50, 0.4)
        state = controller.supervisor.state(7)
        outcome = Outcome(
            world=snapshot.world, bot_id=7, action_id=f"a-{change}", status=status
        )
        controller.supervisor.reward_hiatus(outcome, episode, state, snapshot)
        assert CANDIDATE not in state.get("avoided", {}), (
            f"out-of-scope episode ({change}) was placed on hiatus"
        )
        assert not state.get("reward_hiatus_offenses", {}).get(CANDIDATE), (
            f"out-of-scope episode ({change}) recorded an offense"
        )


def test_property_hiatus_only_removes_candidates_and_expires_on_its_own(
    tmp_path, monkeypatch
):
    controller, snapshot, clock = console(tmp_path, monkeypatch)
    plant(controller, REWARD_HIATUS_MIN_SAMPLES, 0.0)
    state = trigger(controller, snapshot)
    offered = controller.supervisor.offers(snapshot)
    original_ids = {item.id for item in snapshot.actions}
    offered_ids = {item.id for item in offered.actions}
    assert offered_ids <= original_ids, (
        "hiatus added or invented candidates instead of only removing"
    )
    assert CANDIDATE not in offered_ids, "a hunt on hiatus was still offered"
    assert state["avoided"][CANDIDATE]["until"] > clock[0]
    clock[0] += REWARD_HIATUS_MAX_SECONDS + 1
    expired = controller.supervisor.offers(snapshot)
    assert CANDIDATE in {item.id for item in expired.actions}, (
        "the hiatus did not expire on its own after its bounded window"
    )
