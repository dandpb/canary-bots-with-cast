"""Dialogue routing invariants (F-brain-chat-encoding routing predicates):
route_probability partitions [0, 1] into act/clarify/abstain monotonically
with inclusive thresholds, invalid inputs fail loudly, grounded replies never
exceed their cap and always stay grounded in the offered candidates."""

import math
import random

import pytest
from property_generators import BOUNDARY_PROBABILITIES, SeededCase, boundary_text

from canary_brain.intent_routing import (
    clarification_question,
    confirm_action_reply,
    route_probability,
)
from canary_brain.protocol import Candidate

REPLY_CAP = 600


def make_candidates(rng):
    catalog = [
        {
            "id": "continue",
            "action": "continue",
            "description": "Keep going",
            "ttl_ms": 1500,
        },
        {
            "id": "hunt:9",
            "action": "hunt",
            "description": "Rotworm caves",
            "ttl_ms": 5000,
        },
        {
            "id": "hunt:10",
            "action": "hunt",
            "description": "Goblin camps",
            "ttl_ms": 5000,
        },
        {
            "id": "resupply",
            "action": "resupply",
            "description": "Buy potions",
            "ttl_ms": 5000,
        },
    ]
    return [
        Candidate.model_validate(item)
        for item in rng.sample(catalog, rng.randint(1, 4))
    ]


def test_property_route_bands_partition_probability_monotonically():
    for seed in range(20):
        case = SeededCase(seed)
        probabilities = sorted(
            {case.rng.choice(BOUNDARY_PROBABILITIES) for _ in range(6)}
            | {case.rng.uniform(0, 1) for _ in range(4)}
        )
        bands = []
        for value in probabilities:
            band = route_probability(value)
            bands.append(("abstain", "clarify", "act").index(band))
            if value <= 0.30:
                expected_band = "abstain"
            elif value >= 0.70:
                expected_band = "act"
            else:
                expected_band = "clarify"
            if band != expected_band:
                case.fail(
                    f"route_probability({value}) returned {band}, "
                    f"expected {expected_band}"
                )
        if bands != sorted(bands):
            case.fail(f"route bands are not monotone over {probabilities}: {bands}")


def test_property_route_rejects_out_of_domain_probabilities_and_thresholds():
    for bad in (-0.1, 1.1, math.inf, -math.inf, math.nan):
        with pytest.raises(ValueError):
            route_probability(bad)
    for thresholds in ((0.7, 0.3), (0.3, 0.3), (-0.1, 0.7), (0.3, 1.2)):
        reject, act = thresholds
        with pytest.raises(ValueError):
            route_probability(0.5, act_threshold=act, reject_threshold=reject)
    with pytest.raises(ValueError):
        route_probability(0.5, act_threshold=math.nan, reject_threshold=0.2)


def test_property_grounded_replies_respect_the_cap_and_stay_grounded():
    for seed in range(16):
        case = SeededCase(seed)
        rng = random.Random(seed)
        actions = make_candidates(rng)
        hunts = [item.id for item in actions if item.action == "hunt"]
        for target in [item.id for item in actions] + ["not-offered"]:
            reply = confirm_action_reply(actions, target)
            if len(reply) > REPLY_CAP:
                case.fail(f"confirm reply exceeded its {REPLY_CAP}-char cap: {reply!r}")
            if target in hunts and target not in reply:
                case.fail(
                    f"hunt confirm reply lost the candidate id {target}: {reply!r}"
                )
        question = clarification_question(boundary_text(rng, 400), actions)
        if not question:
            case.fail("clarification reply came back empty")
        if len(question) > REPLY_CAP:
            case.fail(f"clarification exceeded its cap: {question!r}")
        # A confirm for a candidate outside the offer must not invent grounding.
        foreign = confirm_action_reply(actions, "not-offered")
        if "not-offered" not in foreign:
            case.fail(f"ungrounded confirm lost the requested id: {foreign!r}")
