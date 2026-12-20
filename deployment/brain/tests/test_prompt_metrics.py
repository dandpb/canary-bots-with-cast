"""Scoring must not silently drop misses or turn missing bills into zero."""

import json
from typing import Any

import pytest

from tools.prompt_metrics import summarize


def measurement(**changes: Any) -> dict[str, Any]:
    return {
        "id": "orders-01",
        "group": "orders",
        "variant": "A",
        "repeat": 1,
        "passed": True,
        "timeout": False,
        "false_action": False,
        "elapsed_ms": 100.5,
        "spent_nanousd": 42,
        "input_tokens": 10,
        "output_tokens": 5,
        "cached_tokens": 3,
        "reasoning_tokens": 2,
        **changes,
    }


def test_reordered_pairs_report_regressions_even_on_equal_overall_score() -> None:
    rows = [
        measurement(variant="B", elapsed_ms=120, passed=False),
        measurement(id="other", group="planning", passed=False),
        measurement(),
        measurement(
            id="other", group="planning", variant="B", elapsed_ms=95, spent_nanousd=0
        ),
    ]
    report = summarize(rows)
    assert report == summarize(rows[::-1])
    assert report["count"] == 4
    assert report["variants"]["B"]["spent_nanousd"] == 42
    assert report["variants"]["B"]["total_tokens"] == 30
    assert report["variants"]["B"]["cached_tokens"] == 6
    assert report["variants"]["B"]["reasoning_tokens"] == 4
    vs = report["vs_A"]["B"]
    assert vs["pairs"] == 2
    assert vs["improved"] == vs["regressed"] == 1
    assert vs["groups"]["orders"]["regressed"] == 1
    assert vs["groups"]["planning"]["improved"] == 1
    assert vs["delta"]["pass_rate"] == 0
    assert vs["delta"]["spent_nanousd"] == -42
    assert vs["delta"]["p50_ms"] == -5.5
    assert vs["delta"]["p95_ms"] == 19.5


def test_cost_per_success_uses_full_spend_and_reports_paired_delta() -> None:
    rows = [
        measurement(),
        measurement(repeat=2, timeout=True),
        measurement(variant="C"),
        measurement(variant="C", repeat=2, spent_nanousd=15),
    ]
    report = summarize(rows)
    field = "cost_per_success_nanousd"
    assert report["variants"]["A"][field] == 84
    assert report["variants"]["C"][field] == 28.5
    assert report["vs_A"]["C"]["delta"][field] == -55.5
    assert report["vs_A"]["C"]["groups"]["orders"]["delta"][field] == -55.5


@pytest.mark.parametrize(
    "changes", [{"passed": False}, {"passed": None}, {"spent_nanousd": None}]
)
def test_cost_per_success_requires_complete_evidence(changes: dict[str, Any]) -> None:
    rows = [
        measurement(),
        measurement(repeat=2),
        measurement(variant="D", passed=changes.get("passed") is not False),
        measurement(variant="D", repeat=2, **changes),
    ]
    report = summarize(rows)
    field = "cost_per_success_nanousd"
    assert report["variants"]["D"][field] is None
    assert report["vs_A"]["D"]["delta"][field] is None


def test_end_to_end_latency_includes_deadlines_and_quality_includes_failures() -> None:
    rows = [measurement(repeat=i, elapsed_ms=i) for i in range(1, 21)]
    rows[-1]["timeout"] = rows[-2]["timeout"] = True
    rows[0].update(false_action=True, passed=None)
    report = summarize(rows)
    assert report["vs_A"] == {}
    a = report["variants"]["A"]
    assert a["passed"] == 17 and a["failed"] == 3
    assert a["pass_rate"] == 0.85
    assert a["timeouts"] == 2 and a["false_actions"] == 1
    assert a["p50_ms"] == 10 and a["p95_ms"] == 19
    assert rows[0]["passed"] is None


def test_unknowns_invalidate_only_affected_totals_and_deltas() -> None:
    rows = [
        measurement(),
        measurement(repeat=2),
        measurement(variant="D"),
        measurement(
            variant="D",
            repeat=2,
            passed=None,
            spent_nanousd=None,
            input_tokens=None,
            elapsed_ms=None,
            cached_tokens=None,
        ),
    ]
    report = summarize(rows)
    json.dumps(report, allow_nan=False)
    d = report["variants"]["D"]
    vs = report["vs_A"]["D"]
    assert d["unknown_costs"] == d["latency_samples"] == 1
    assert d["unjudged"] == vs["unjudged_pairs"] == 1
    assert d["output_tokens"] == 10 and vs["delta"]["output_tokens"] == 0
    for field in (
        "pass_rate",
        "spent_nanousd",
        "input_tokens",
        "total_tokens",
        "cached_tokens",
        "p50_ms",
        "p95_ms",
    ):
        assert d[field] is None and vs["delta"][field] is None


@pytest.mark.parametrize(
    "changes",
    [
        {"id": " "},
        {"group": None},
        {"variant": "other"},
        {"repeat": True},
        {"repeat": -1},
        {"passed": 1},
        {"timeout": "false"},
        {"false_action": None},
        {"elapsed_ms": float("nan")},
        {"elapsed_ms": float("inf")},
        {"elapsed_ms": -1},
        {"elapsed_ms": False},
        {"spent_nanousd": 0.5},
        {"spent_nanousd": True},
        {"input_tokens": -1},
        {"output_tokens": 0.1},
        {"cached_tokens": 11},
        {"reasoning_tokens": 6},
    ],
)
def test_invalid_measurements(changes: dict[str, Any]) -> None:
    with pytest.raises(ValueError):
        summarize([measurement(**changes)])


def test_measurements_need_all_fields() -> None:
    row = measurement()
    del row["spent_nanousd"]
    with pytest.raises(ValueError, match="missing"):
        summarize([row])


@pytest.mark.parametrize(
    "rows",
    [
        [],
        [measurement(), measurement()],
        [measurement(), measurement(variant="C", repeat=2)],
        [measurement(), measurement(variant="D", id="another")],
        [measurement(), measurement(variant="B", group="planning")],
        [measurement(variant="B"), measurement(variant="C")],
    ],
)
def test_invalid_sample_sets(rows: list[dict[str, Any]]) -> None:
    with pytest.raises(ValueError):
        summarize(rows)
