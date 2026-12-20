"""Exercise the worker policy without predicting results for remote choices."""

from collections import Counter

from canary_brain.combined import CombinedPolicy
from canary_brain.combined_actions import allowed_actions
from tools.prompt_benchmark import AUTOMATIC, Captured, Offline, cases, snapshot


async def test_automatic_offers_and_immediate_orders_across_all_rotations():
    counts = Counter()
    for row in cases(include_challenge=True):
        group = row["group"]
        if group not in AUTOMATIC | {"orders", "ambiguity"}:
            continue
        for repeat in range(3):
            state = snapshot(row, repeat)
            memory = row.get("memory", [])
            model = CombinedPolicy(Offline("combined", group))
            if group in AUTOMATIC:
                context = {
                    "episodes": [e for e in memory if e["kind"] == "observed_episode"],
                    "operator_advice": [
                        e for e in reversed(memory) if e["kind"] == "operator_advice"
                    ],
                }
                allowed = allowed_actions(state, context)
                assert allowed.intersection(row["expected"]), row["id"]
                try:
                    chosen = await model.decide(state, context)
                except Captured:
                    counts["remote_action"] += 1
                    continue
                assert chosen in row["expected"], row["id"]
                counts["action"] += 1
            else:
                history = [m for m in memory if "speaker" in m]
                try:
                    route = await model.route_dialogue(
                        state, row["message"], row["authorized"], history
                    )
                except Captured:
                    route = None
                if route is None or (route.decision == "converse" and not route.reply):
                    counts["remote_message"] += 1
                    continue
                assert route.decision == row.get("expected_route", route.decision), row[
                    "id"
                ]
                assert (route.candidate_id or "continue") in row["expected"], row["id"]
                counts[group] += 1
    # Detect silent loss of the local paths. Pending requests are not scored.
    assert counts["action"] >= 141
    assert counts["orders"] >= 51
    assert counts["ambiguity"] >= 24
