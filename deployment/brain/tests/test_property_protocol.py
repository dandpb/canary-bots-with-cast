"""Wire-schema invariants (decision/observation contracts): intents are
derived only from offered candidates and carry the server's own authority
fields, the observation schema rejects every out-of-domain field at its
boundary, and the telemetry delivery counters are accepted exactly when they
are internally consistent."""

import pytest
from property_generators import SeededCase, boundary_int
from pydantic import ValidationError
from test_protocol import observation

from canary_brain.protocol import (
    Candidate,
    Observation,
    TelemetryStatus,
    intent_for,
)

ACTIONS = (
    "continue",
    "follow",
    "hold",
    "hunt",
    "resupply",
    "target",
    "retreat",
    "release",
)
TLV_MIN, TLV_MAX = 100, 30000


def candidate(rng, index):
    return {
        "id": f"cand-{index}",
        "action": rng.choice(ACTIONS),
        "description": "Offered by the server",
        "ttl_ms": rng.choice((TLV_MIN, 1500, TLV_MAX)),
    }


def test_property_intents_are_derived_only_from_offered_candidates():
    for seed in range(10):
        case = SeededCase(seed)
        snapshot = Observation.model_validate(observation())
        offered = [candidate(case.rng, index) for index in range(1, 4)]
        updated = snapshot.model_copy(
            update={"actions": [Candidate.model_validate(item) for item in offered]}
        )
        for item in updated.actions:
            action_id = f"action-{item.id}"
            intent = intent_for(updated, item.id, action_id)
            expected_expiration = updated.captured_ms + item.ttl_ms
            if (
                intent.bot_id != updated.bot.id
                or intent.world != updated.world
                or intent.lease != updated.lease
                or intent.objective_generation != updated.objective_generation
                or intent.observation_sequence != updated.sequence
                or intent.candidate_id != item.id
                or intent.action_id != action_id
                or intent.expires_ms != expected_expiration
            ):
                case.fail(
                    f"intent for {item.id} drifted from the observation's "
                    f"authority fields or ttl: {intent}"
                )
        with pytest.raises(ValueError, match="unknown candidate"):
            intent_for(updated, "invented-candidate", "action-x")


def test_property_observation_rejects_every_out_of_domain_field():
    packet = observation()
    violations = [
        ("version", 2),
        ("sequence", -1),
        ("captured_ms", -1),
        ("lease", ""),
        ("mode", "live"),
        ("autonomous", None),
        ("actions", []),
        ("bot", {**packet["bot"], "id": 0}),
        ("bot", {**packet["bot"], "level": 0}),
        ("bot", {**packet["bot"], "health": -1}),
        ("bot", {**packet["bot"], "health": 101}),
        ("bot", {**packet["bot"], "mana": 101}),
        ("bot", {**packet["bot"], "potions": -1}),
        ("bot", {**packet["bot"], "xp": -1}),
        ("bot", {**packet["bot"], "position": [1, 2]}),
        ("bot", {**packet["bot"], "position": [1, 2, 3, 4]}),
        ("bot", {**packet["bot"], "objective_defeats": -1}),
        ("extra_top_field", 1),
    ]
    for field, value in violations:
        broken = observation()
        broken[field] = value
        with pytest.raises(ValidationError):
            Observation.model_validate(broken)
    duplicates = observation()
    duplicates["actions"] = [duplicates["actions"][0], dict(duplicates["actions"][0])]
    with pytest.raises(ValidationError, match="duplicate candidate"):
        Observation.model_validate(duplicates)
    too_many = observation()
    too_many["actions"] = [candidate(SeededCase(0).rng, index) for index in range(33)]
    with pytest.raises(ValidationError):
        Observation.model_validate(too_many)


def test_property_observation_accepts_the_exact_domain_boundaries():
    packet = observation()
    packet.update(sequence=0, captured_ms=0, lease="l", world="w")
    packet["bot"].update(health=0, mana=100, potions=0, xp=0, level=1, id=1)
    packet["actions"] = [
        {
            "id": "edge",
            "action": "continue",
            "description": "",
            "ttl_ms": TLV_MIN,
        }
    ]
    snapshot = Observation.model_validate(packet)
    assert snapshot.actions[0].ttl_ms == TLV_MIN
    packet["actions"][0]["ttl_ms"] = TLV_MAX
    assert Observation.model_validate(packet).actions[0].ttl_ms == TLV_MAX
    assert snapshot.bot.health == 0 and snapshot.bot.mana == 100


def test_property_telemetry_counters_are_accepted_exactly_when_consistent():
    for seed in range(24):
        case = SeededCase(seed)
        rng = case.rng
        issued = boundary_int(rng, 0, 100)
        accepted = boundary_int(rng, 0, issued + 5)
        frames = boundary_int(rng, 0, 20)
        payload = {
            "version": 1,
            "type": "telemetry_status",
            "world": "w",
            "bot_id": 7,
            "captured_ms": 0,
            "issued_sequence": issued,
            "accepted_sequence": accepted,
            "pending_frames": frames,
            "pending_bytes": rng.choice((0, 1, frames if frames else 1, 999)),
            "overflow_frames": 0,
            "discarded_frames": 0,
        }
        consistent = (
            issued >= 0
            and frames >= 0
            and 0 <= accepted <= issued
            and (frames == 0) == (payload["pending_bytes"] == 0)
            and frames <= issued - accepted
        )
        try:
            TelemetryStatus.model_validate(payload)
            outcome = True
        except ValidationError:
            outcome = False
        if outcome != consistent:
            case.fail(
                f"telemetry counters issued={issued} accepted={accepted} "
                f"frames={frames} bytes={payload['pending_bytes']} accepted="
                f"{outcome}, expected {consistent}"
            )
