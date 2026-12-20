"""Offline, paired scoring for end-to-end prompt benchmark observations."""

import math
from collections import defaultdict
from typing import Any

Row = dict[str, Any]
COUNTERS = (
    "spent_nanousd",
    "input_tokens",
    "output_tokens",
    "cached_tokens",
    "reasoning_tokens",
)
REQUIRED = {
    "id",
    "repeat",
    "variant",
    "group",
    "passed",
    "timeout",
    "false_action",
    "elapsed_ms",
    *COUNTERS,
}


def _validate(row: Row) -> None:
    if not isinstance(row, dict) or not REQUIRED.issubset(row):
        raise ValueError(
            "missing observation fields; use null for unknown measurements"
        )
    for field in ("id", "group"):
        if not isinstance(row[field], str) or not row[field].strip():
            raise ValueError(f"invalid {field}")
    if row["variant"] not in ("A", "B", "C", "D", "E", "F", "G"):
        raise ValueError("invalid variant")
    for field in ("passed", "timeout", "false_action"):
        if field == "passed" and row[field] is None:
            continue
        if type(row[field]) is not bool:
            raise ValueError(f"invalid {field}")
    for field in ("repeat", *COUNTERS):
        value = row[field]
        if field != "repeat" and value is None:
            continue
        if type(value) is not int or value < 0:
            raise ValueError(f"invalid {field}")
    ms = row["elapsed_ms"]
    if ms is not None and (
        type(ms) not in (int, float)
        or ms < 0
        or (type(ms) is float and not math.isfinite(ms))
    ):
        raise ValueError("invalid elapsed_ms")
    for detail, total in (
        ("cached_tokens", "input_tokens"),
        ("reasoning_tokens", "output_tokens"),
    ):
        if (
            row[detail] is not None
            and row[total] is not None
            and row[detail] > row[total]
        ):
            raise ValueError(f"{detail} exceeds {total}")


def _score(rows: list[Row]) -> Row:
    count = len(rows)
    passed = sum(r["passed"] is True for r in rows)
    unjudged = sum(r["passed"] is None for r in rows)
    times = sorted(r["elapsed_ms"] for r in rows if r["elapsed_ms"] is not None)
    result = {
        "count": count,
        "passed": passed,
        "failed": count - passed - unjudged,
        "unjudged": unjudged,
        "pass_rate": None if unjudged else passed / count,
        "false_actions": sum(r["false_action"] for r in rows),
        "timeouts": sum(r["timeout"] for r in rows),
        "unknown_costs": sum(r["spent_nanousd"] is None for r in rows),
        "latency_samples": len(times),
    }
    # Nearest rank as in m5_report. Never drop a missing timeout to improve p95.
    for p in (50, 95):
        result[f"p{p}_ms"] = (
            times[math.ceil(count * p / 100) - 1] if len(times) == count else None
        )
    for field in COUNTERS:
        values = [r[field] for r in rows]
        result[field] = None if None in values else sum(values)
    # Failed attempts also consume budget. Divide the full spend by successes.
    spend = result["spent_nanousd"]
    result["cost_per_success_nanousd"] = (
        spend / passed if passed and not unjudged and spend is not None else None
    )
    # Cache reads and reasoning are already part of input and output, respectively.
    result["total_tokens"] = (
        result["input_tokens"] + result["output_tokens"]
        if result["input_tokens"] is not None and result["output_tokens"] is not None
        else None
    )
    return result


def _compare(a: list[Row], b: list[Row], baseline: Row, candidate: Row) -> Row:
    changes = [(x["passed"], y["passed"]) for x, y in zip(a, b, strict=True)]
    delta = {}
    for key in (
        "pass_rate",
        "cost_per_success_nanousd",
        "false_actions",
        "timeouts",
        "p50_ms",
        "p95_ms",
        *COUNTERS,
        "total_tokens",
    ):
        x, y = baseline[key], candidate[key]
        delta[key] = None if x is None or y is None else y - x
    return {
        "pairs": len(changes),
        "improved": changes.count((False, True)),
        "regressed": changes.count((True, False)),
        "unjudged_pairs": sum(None in pair for pair in changes),
        "delta": delta,
    }


def summarize(rows: list[Row]) -> Row:
    """Compare identical (id, repeat) samples, with deltas in original units.

    Use a single variant for standalone reports. Unknown quantities invalidate
    the corresponding total and delta. Pass rate is a fraction of all attempts,
    including timeouts and false actions as failures even without a judgment.
    """
    if not isinstance(rows, list) or not rows:
        raise ValueError("expected a nonempty list of observations")
    indexed: dict[str, dict[tuple[str, int], Row]] = defaultdict(dict)
    groups: dict[str, str] = {}
    for row in rows:
        _validate(row)
        key = row["id"], row["repeat"]
        bucket = indexed[row["variant"]]
        if key in bucket:
            raise ValueError(f"duplicate observation for {key} in {row['variant']}")
        if groups.setdefault(row["id"], row["group"]) != row["group"]:
            raise ValueError("inconsistent group for case")
        if row["timeout"] or row["false_action"]:
            row = {**row, "passed": False}
        bucket[key] = row
    if len(indexed) > 1 and "A" not in indexed:
        raise ValueError("comparison requires baseline A")
    keys = sorted(next(iter(indexed.values())))
    summaries: dict[str, Row] = {}
    comparisons: dict[str, Row] = {}
    for variant, bucket in sorted(indexed.items()):
        if sorted(bucket) != keys:
            raise ValueError("variants must share the same (id, repeat) samples")
        ordered = [bucket[k] for k in keys]
        summaries[variant] = _score(ordered)
        by_group: dict[str, list[Row]] = defaultdict(list)
        for row in ordered:
            by_group[row["group"]].append(row)
        summaries[variant]["groups"] = {g: _score(rs) for g, rs in by_group.items()}
        if variant == "A":
            baseline_rows, baseline_groups = ordered, by_group
        elif "A" in indexed:
            comparisons[variant] = _compare(
                baseline_rows, ordered, summaries["A"], summaries[variant]
            )
            comparisons[variant]["groups"] = {
                g: _compare(
                    baseline_groups[g],
                    rs,
                    summaries["A"]["groups"][g],
                    summaries[variant]["groups"][g],
                )
                for g, rs in by_group.items()
            }
    return {"count": len(rows), "variants": summaries, "vs_A": comparisons}
