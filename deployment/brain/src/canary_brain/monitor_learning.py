"""Read-only projection of learned policy and rewarded game outcomes."""

import heapq
import json
import re
import sqlite3
from collections.abc import Iterator
from typing import Any, TypedDict

from .learning import VERSION

MAX_POLICY_CONTEXTS = 2000
MAX_ACTIONS_PER_CONTEXT = 256
MAX_POLICY_DETAILS = 120
MAX_REWARDED_EPISODES = 5000
MAX_EPISODE_DETAILS = 50
MAX_LESSON_EVIDENCE = 8
TARGET_BUCKETS = 24
_BOT = re.compile(r"[1-9][0-9]{0,9}")
_CONTEXT = re.compile(r"v1:(?:[0-9]{1,10}:){5}[0-9]{1,10}")
_HUNT = re.compile(r"hunt:[0-9]{1,10}")
_COUNTS = ("contexts", "actions", "samples", "usable")


class PolicyAction(TypedDict):
    bot: int
    context: str
    action: str
    count: int
    mean: float
    updated: float | None


def _context(value: Any) -> str | None:
    return value if isinstance(value, str) and _CONTEXT.fullmatch(value) else None


def _action(value: Any) -> str | None:
    if isinstance(value, str) and (value == "resupply" or _HUNT.fullmatch(value)):
        return value
    return None


def _number(value: Any, maximum: float) -> float | None:
    if type(value) in (int, float) and 0 <= value <= maximum:
        return float(value)
    return None


def _identifier(key: str) -> int | None:
    if _BOT.fullmatch(key):
        result = int(key)
        if result < 2**32:
            return result
    return None


def _policy_actions(raw_data: str) -> dict[str, Any] | None:
    try:
        data = json.loads(raw_data)
    except (TypeError, ValueError):
        return None
    if not isinstance(data, dict) or data.get("version") != VERSION:
        return None
    actions = data.get("actions")
    return actions if isinstance(actions, dict) else None


def _policy_entry(
    bot: int, context: str, raw_action: str, stats: Any
) -> PolicyAction | None:
    action = _action(raw_action)
    if action is None or not isinstance(stats, dict):
        return None
    count, mean = stats.get("count"), _number(stats.get("mean"), 1)
    if type(count) is not int or not 0 < count <= 2**53 - 1 or mean is None:
        return None
    return {
        "bot": bot,
        "context": context,
        "action": action,
        "count": count,
        "mean": mean,
        "updated": _number(stats.get("updated"), 4_102_444_800),
    }


def _policy_entries(
    context: str, bot: int, pairs: dict[str, Any]
) -> Iterator[PolicyAction]:
    for index, (action, stats) in enumerate(pairs.items()):
        if index >= MAX_ACTIONS_PER_CONTEXT:
            break
        entry = _policy_entry(bot, context, action, stats)
        if entry is not None:
            yield entry


def _usable(policy: PolicyAction) -> bool:
    return policy["action"].startswith("hunt:") and policy["count"] >= 3


def _read_policy_rows(
    db: sqlite3.Connection, bot: int | None
) -> tuple[list[dict[str, int]], list[PolicyAction], dict[str, bool]]:
    rows = db.execute(
        """
        SELECT key, CASE WHEN length(data)<=65536 THEN data END AS data FROM records
        WHERE kind='policy' ORDER BY key LIMIT ?
        """,
        (MAX_POLICY_CONTEXTS + 1,),
    )
    coverage = {"policy_source": False, "policy_details": False}
    totals: dict[int, dict[str, int]] = {}
    selected_count = 0

    def selected_entries() -> Iterator[PolicyAction]:
        nonlocal selected_count
        for index, row in enumerate(rows):
            if index >= MAX_POLICY_CONTEXTS:
                coverage["policy_source"] = True
                break
            prefix, _, raw_context = row["key"].partition(":")
            guid, context = _identifier(prefix), _context(raw_context)
            if guid is None or context is None:
                continue
            if row["data"] is None:
                coverage["policy_source"] = True
                continue
            actions = _policy_actions(row["data"])
            if actions is None:
                continue
            if len(actions) > MAX_ACTIONS_PER_CONTEXT:
                coverage["policy_source"] = True
            entries = list(_policy_entries(context, guid, actions))
            if not entries:
                continue
            current = totals.setdefault(
                guid, {"bot": guid, **dict.fromkeys(_COUNTS, 0)}
            )
            current["contexts"] += 1
            current["actions"] += len(entries)
            current["samples"] += sum(item["count"] for item in entries)
            current["usable"] += sum(_usable(item) for item in entries)
            if bot is None or bot == guid:
                selected_count += len(entries)
                yield from entries

    details = heapq.nlargest(
        MAX_POLICY_DETAILS,
        selected_entries(),
        key=lambda row: (
            row["count"],
            row["updated"] or 0,
            -row["bot"],
            row["context"],
            row["action"],
        ),
    )
    coverage["policy_details"] = selected_count > MAX_POLICY_DETAILS
    return (
        sorted(totals.values(), key=lambda row: (-row["samples"], row["bot"])),
        details,
        coverage,
    )


def _episode_rows(
    db: sqlite3.Connection,
    *,
    start: float,
    now: float,
    bot: int | None,
    limit: int,
    exact: tuple[str, str] | None = None,
) -> sqlite3.Cursor:
    context, action = exact if exact is not None else (None, None)
    count = ", count(*) OVER () AS recorded_evidence" if exact is not None else ""
    return db.execute(
        f"""
        SELECT json_extract(data,'$.bot') AS bot,
            json_extract(data,'$.context') AS context,
            json_extract(data,'$.candidate') AS action,
            json_extract(data,'$.status') AS status,
            json_extract(data,'$.reward') AS reward,
            json_extract(data,'$.started') AS started,
            CASE WHEN json_type(data,'$.metrics.xp_delta') IN ('integer','real')
                THEN json_extract(data,'$.metrics.xp_delta') END AS xp_delta,
            CASE WHEN json_type(data,'$.metrics.defeats_delta') IN ('integer','real')
                THEN json_extract(data,'$.metrics.defeats_delta') END AS defeats_delta
            {count}
        FROM records
        WHERE kind='episode'
          AND json_valid(data)
          AND (:bot IS NULL OR json_extract(data,'$.bot')=:bot)
          AND (:context IS NULL OR json_extract(data,'$.context')=:context)
          AND (:action IS NULL OR json_extract(data,'$.candidate')=:action)
          AND json_type(data,'$.bot')='integer'
          AND json_type(data,'$.started') IN ('integer','real')
          AND json_type(data,'$.reward') IN ('integer','real')
          AND json_extract(data,'$.started') BETWEEN :start AND :now
          AND json_extract(data,'$.reward') BETWEEN 0 AND 1
          AND json_extract(data,'$.status') IN ('completed','failed')
          AND coalesce(json_extract(data,'$.terminal'),1)=1
        ORDER BY started DESC,key DESC LIMIT :limit
        """,
        {
            "bot": bot,
            "context": context,
            "action": action,
            "start": start,
            "now": now,
            "limit": limit,
        },
    )


def _project_episode(row: sqlite3.Row) -> dict[str, Any] | None:
    guid, context, action = row["bot"], _context(row["context"]), _action(row["action"])
    if not 0 < guid < 2**32 or context is None or action is None:
        return None
    return {
        "bot": guid,
        "context": context,
        "action": action,
        "status": row["status"],
        "reward": float(row["reward"]),
        "started": float(row["started"]),
        "xp_delta": _number(row["xp_delta"], 2**53 - 1),
        "defeats_delta": _number(row["defeats_delta"], 2**53 - 1),
    }


def _rewarded_episodes(
    db: sqlite3.Connection, now: float, window: int, bot: int | None
) -> tuple[
    list[dict[str, Any]], list[dict[str, int | float | None]], int, int, dict[str, bool]
]:
    start = now - window
    seconds_per_bucket_group = TARGET_BUCKETS * 60
    width = max(
        60, ((window + seconds_per_bucket_group - 1) // seconds_per_bucket_group) * 60
    )
    bucket_count = max(1, (window + width - 1) // width)
    counts = [0] * bucket_count
    sums = [0.0] * bucket_count
    recent: list[dict[str, Any]] = []
    rows = _episode_rows(
        db,
        start=start,
        now=now,
        bot=bot,
        limit=MAX_REWARDED_EPISODES + 1,
    ).fetchall()
    for row in rows[:MAX_REWARDED_EPISODES]:
        episode = _project_episode(row)
        if episode is None:
            continue
        index = min(int((episode["started"] - start) // width), bucket_count - 1)
        counts[index] += 1
        sums[index] += episode["reward"]
        if len(recent) < MAX_EPISODE_DETAILS:
            recent.append(episode)
    total = sum(counts)
    trend = [
        {
            "at": start + index * width,
            "count": count,
            "mean": sums[index] / count if count else None,
        }
        for index, count in enumerate(counts)
    ]
    return (
        recent,
        trend,
        width,
        total,
        {
            "episode_source": len(rows) > MAX_REWARDED_EPISODES,
            "episode_details": total > MAX_EPISODE_DETAILS,
        },
    )


def learning_report(
    db: sqlite3.Connection, now: float, window: int, bot: int | None
) -> dict[str, Any]:
    """Summarize accumulated policy and in-window evidence as separate datasets."""
    bots, details, policy_coverage = _read_policy_rows(db, bot)
    episodes, trend, width, total, episode_coverage = _rewarded_episodes(
        db, now, window, bot
    )
    selected = [row for row in bots if bot is None or row["bot"] == bot]
    coverage = {**policy_coverage, **episode_coverage}
    return {
        "summary": {
            "bots": len(selected),
            **{key: sum(row[key] for row in selected) for key in _COUNTS},
            "rewarded_episodes": total,
        },
        "bots": bots,
        "policy": details,
        "episodes": episodes,
        "trend": trend,
        "window_seconds": window,
        "bucket_seconds": width,
        "truncation": coverage,
        "truncated": any(coverage.values()),
    }


def learning_lesson(
    db: sqlite3.Connection, now: float, bot: int, context: str, action: str
) -> dict[str, Any] | None:
    """Read a current policy entry and the matching rewarded history still retained."""
    if (
        type(bot) is not int
        or not 0 < bot < 2**32
        or not _context(context)
        or not _action(action)
    ):
        raise ValueError("invalid learning lesson selector")
    row = db.execute(
        "SELECT data FROM records WHERE kind='policy' AND key=? AND length(data)<=65536",
        (f"{bot}:{context}",),
    ).fetchone()
    actions = _policy_actions(row["data"]) if row is not None else None
    policy = (
        _policy_entry(bot, context, action, actions.get(action))
        if actions is not None
        else None
    )
    if policy is None:
        return None

    rows = _episode_rows(
        db,
        start=0,
        now=now,
        bot=bot,
        limit=MAX_LESSON_EVIDENCE,
        exact=(context, action),
    ).fetchall()
    evidence = [
        episode for row in rows if (episode := _project_episode(row)) is not None
    ]
    return {
        "policy": policy,
        "usable": _usable(policy),
        "evidence": evidence,
        "recorded_evidence": rows[0]["recorded_evidence"] if rows else 0,
    }
