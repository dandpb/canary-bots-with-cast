"""Store invariants (F-brain-cost-ledger ledger core + persistence round
trip): put -> get is the identity for any JSON-safe value including edges,
the money ledger matches a row-level model exactly and fails closed at the
cap, settlement is idempotent, and failed atomic scopes leave no partial
writes."""

import pytest
from property_generators import SeededCase, boundary_float

from canary_brain.store import BudgetExceeded, Store

CENT = 1_000_000_000


def round_trip_values(rng):
    """JSON-safe values biased to empty, unicode, nesting and numeric edges."""
    corpus: list[dict] = [
        {},
        {"a": 1},
        {"nested": {"list": [1, [2, {"deep": None}]], "empty": "", "u": "ção"}},
        {"big": 2**62, "neg": -(2**62), "zero": 0, "float": 0.5},
        {"tiny": 0.0, "huge": 1.5e300, "bool": [True, False]},
        {"text": "reward_hiatus_offenses" * 20},
    ]
    return [rng.choice(corpus) for _ in range(6)]


def test_property_store_put_get_is_the_identity_including_edge_values(tmp_path):
    store = Store(tmp_path / "roundtrip.db")
    with store.atomic():  # one shared connection keeps the whole sweep fast
        for seed in range(6):
            case = SeededCase(seed)
            expected_values = round_trip_values(case.rng)
            for index, value in enumerate(expected_values):
                store.put("policy", f"s{seed}-key-{index}", value)
            for index, expected in enumerate(expected_values):
                stored = store.get("policy", f"s{seed}-key-{index}")
                if stored != expected:
                    case.fail(
                        f"put -> get was not the identity for edge value {index}: "
                        f"{stored!r} != {expected!r}"
                    )
            case.check(
                store.get("policy", "missing") is None,
                "a missing key must read as None, not raise or return data",
            )
            with pytest.raises(ValueError):
                store.put("policy", f"s{seed}-bad", {"x": float("nan")})


def test_property_ledger_matches_a_row_model_and_the_cap_fails_closed(tmp_path):
    for seed in range(5):
        case = SeededCase(seed)
        store = Store(tmp_path / f"ledger-{seed}.db")
        cap = 10 * CENT
        store.cap = cap
        month = "2026-12"
        # Model: request id -> (reserved, spent or None).
        rows: dict[str, tuple[int, int | None]] = {}
        reserve_id = 0
        for step in range(16):
            action = case.rng.random()
            if action < 0.5:
                amount = case.rng.choice((1, CENT, CENT + 1, 3 * CENT, cap))
                used = sum(
                    spent if (spent := row[1]) is not None else row[0]
                    for row in rows.values()
                )
                reserve_id += 1
                request_id = f"r{reserve_id}"
                if used + amount > cap:
                    with pytest.raises(BudgetExceeded):
                        store.reserve(request_id, amount, month)
                else:
                    store.reserve(request_id, amount, month)
                    rows[request_id] = (amount, None)
            elif action < 0.85:
                unsettled = [key for key, row in rows.items() if row[1] is None]
                if unsettled:
                    request_id = case.pick(unsettled)
                    spent = case.rng.choice((0, 1, CENT, 2 * CENT, 7 * CENT))
                    store.settle(request_id, spent)
                    reserved = rows[request_id][0]
                    rows[request_id] = (reserved, spent)
            if step % 4:
                continue
            expected_spent = sum(row[1] for row in rows.values() if row[1] is not None)
            expected_reserved = sum(row[0] for row in rows.values() if row[1] is None)
            budget = store.budget(month)
            if (
                budget["spent"] != expected_spent
                or budget["reserved"] != expected_reserved
            ):
                case.fail(
                    f"ledger drifted from its row model: budget {budget}, "
                    f"model spent={expected_spent} reserved={expected_reserved}"
                )
        over = cap + 10 * CENT
        with pytest.raises(BudgetExceeded):
            store.reserve("over-cap", over, month)


def test_property_reservations_from_past_months_stay_liable_until_settled(tmp_path):
    store = Store(tmp_path / "s.db")
    store.cap = 5 * CENT
    store.reserve("old-unsettled", 4 * CENT, "2000-01")
    with pytest.raises(BudgetExceeded):
        store.reserve("new-month", 2 * CENT, "2026-12")
    # The boundary: used + amount == cap exactly is still allowed.
    store.reserve("new-fits", CENT, "2026-12")
    store.settle("old-unsettled", CENT)
    store.reserve("after-settle", 3 * CENT, "2026-12")
    assert store.budget("2000-01")["spent"] == CENT, (
        "settling must record the actual spend of the old liability"
    )


def test_property_settlement_is_idempotent_and_rejects_contradictions(tmp_path):
    store = Store(tmp_path / "s.db")
    store.reserve("r1", 2 * CENT, "2026-12")
    store.settle("r1", CENT)
    store.settle("r1", CENT)
    with pytest.raises(ValueError, match="settled differently"):
        store.settle("r1", 2 * CENT)
    with pytest.raises(ValueError, match="unknown request"):
        store.settle("missing", CENT)
    with pytest.raises(ValueError, match="nonnegative"):
        store.settle("r1", -1)
    with pytest.raises(ValueError, match="positive"):
        store.reserve("r2", 0, "2026-12")


def test_property_failed_atomic_scopes_leave_no_partial_writes(tmp_path):
    for seed in range(4):
        case = SeededCase(seed)
        store = Store(tmp_path / f"s{seed}.db")
        value = {
            "mean": boundary_float(case.rng, 0.0, 1.0),
            "count": case.rng.randint(0, 64),
        }
        store.put("policy", "before", value)
        with pytest.raises(RuntimeError, match="episode write failed"), store.atomic():
            store.put("policy", "before", {"corrupted": True})
            store.put("policy", "during", {"partial": True})
            raise RuntimeError("episode write failed")
        case.check(
            store.get("policy", "before") == value,
            "a failed atomic scope must not corrupt previously written records",
        )
        case.check(
            store.get("policy", "during") is None,
            "a failed atomic scope must not leave partial writes behind",
        )
