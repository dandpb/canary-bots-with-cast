"""Gameplay rates use elapsed recording time, independent of calendar adjustments."""

import pytest
from test_protocol import observation

from canary_brain.replay import summarize


def sample(at, xp, wall, segment="a"):
    data = observation()
    data["bot"]["xp"] = xp
    return {
        "kind": "sample",
        "t_ms": at,
        "wall": wall,
        "segment": segment,
        "data": data,
    }


@pytest.mark.parametrize("calendar_adjustment", [3600, -3600])
def test_xp_rate_does_not_change_when_the_calendar_clock_is_adjusted(
    calendar_adjustment,
):
    events = [
        sample(
            index * 2500,
            1000 + 25 * index,
            10000 + 2.5 * index + (calendar_adjustment if index >= 2 else 0),
        )
        for index in range(5)
    ]
    metrics = summarize(events, {"provider": "native"})
    assert metrics["version"] == 2
    assert metrics["wall_ms"] == metrics["active_ms"] == 10000
    assert metrics["xp_per_wall_hour"] == metrics["xp_per_active_hour"] == 36000
    assert metrics["calendar_elapsed_ms"] == (10 + calendar_adjustment) * 1000


def test_elapsed_rate_includes_recorded_restart_gap_but_active_rate_excludes_it():
    events = [
        sample(0, 1000, 10000),
        sample(1000, 1010, 10001),
        {"kind": "gap", "t_ms": 10000, "data": {"reason": "worker_restart"}},
        sample(11000, 1110, 13611, "b"),
        sample(12000, 1120, 13612, "b"),
    ]
    metrics = summarize(events, {"provider": "native"})
    assert metrics["wall_ms"] == 12000
    assert metrics["active_ms"] == 2000
    assert metrics["xp_per_wall_hour"] == 36000
    assert metrics["calendar_elapsed_ms"] == 3612000


def test_admission_counts_distinct_decisions_independently_of_native_results():
    def event(kind, decision_id, **data):
        return {"kind": kind, "t_ms": 1, "data": {"decision_id": decision_id, **data}}

    records = [
        event("decision", "active", phase="requested"),
        event("decision", "active", phase="model_proposed", source="model"),
        event("decision", "active", phase="selected", source="policy"),
        event("intent", "active", action_id="sent"),
        event("decision", "active", phase="admission", status="persisted_for_send"),
        event("decision", "active", phase="admission", status="persisted_for_send"),
        event("outcome", "active", action_id="sent", status="accepted"),
        event("outcome", "active", action_id="sent", status="completed"),
        event("intent", "simulated", action_id="shadow-intent"),
        event("decision", "simulated", phase="admission", status="shadow"),
        event("decision", "current", phase="admission", status="continue"),
        event("decision", "blocked", phase="admission", status="vetoed"),
        event("proposal", "old", candidate="retreat"),
        event("intent", "old", mode="active"),
        event("decision", "conflict", phase="admission", status="persisted_for_send"),
        event("decision", "conflict", phase="admission", status="vetoed"),
    ]
    metrics = summarize(records, {"provider": "fake"})
    assert metrics["admission_outcomes"] == {
        "persisted_for_send": 1,
        "shadow": 1,
        "continue": 1,
        "vetoed": 1,
        "unknown": 2,
    }
    assert metrics["accepted_actions"] == metrics["completed_actions"] == 1
    assert metrics["model_decisions"] == metrics["valid_proposals"] == 1
    assert metrics["policy_overrides"] == 1


def test_legacy_recording_cannot_prove_admission_from_selection_or_intent():
    records = [
        {
            "kind": "decision",
            "t_ms": 0,
            "data": {"decision_id": "old", "phase": "selected", "selected": "hunt"},
        },
        {"kind": "intent", "t_ms": 1, "data": {"decision_id": "old", "mode": "shadow"}},
    ]
    assert summarize(records, {})["admission_outcomes"] == {
        "persisted_for_send": None,
        "shadow": None,
        "continue": None,
        "vetoed": None,
        "unknown": 1,
    }
