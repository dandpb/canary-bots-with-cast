"""Decode the native population log without game, Docker, or Brain dependencies."""

import math
import re
from collections.abc import Iterable
from typing import TypedDict

MAX_AGE = 120
COUNTERS = (
    "registered",
    "active",
    "awake",
    "hibernated",
    "materialized",
    "humans",
    "watched_bots",
    "viewers",
    "anchors",
)
_COUNT = r"([0-9]{1,10})"
_NATIVE = re.compile(
    r"\[BotPopulation\] v2 " + " ".join(name + "=" + _COUNT for name in COUNTERS) + r"$"
)
_LEGACY = re.compile(
    r"\[BotHibernation\]\s*"
    + _COUNT
    + r" bots:\s*hibernated="
    + _COUNT
    + r"\s+awake="
    + _COUNT
    + r"(?:,\s*"
    + _COUNT
    + r" real players)?$"
)
_UNAVAILABLE = "[BotPopulation] v2 unavailable"


class Census(TypedDict):
    version: int
    available: bool
    reason: str | None
    registered: int | None
    active: int | None
    awake: int | None
    hibernated: int | None
    materialized: int | None
    humans: int | None
    watched_bots: int | None
    viewers: int | None
    anchors: int | None
    legacy_tracked: int | None
    legacy_awake: int | None
    legacy_hibernated: int | None


def _decode(line: str) -> tuple[Census, str] | None:
    raw = line.rstrip()
    counts: Census = {
        "version": 2,
        "available": True,
        "reason": None,
        "registered": None,
        "active": None,
        "awake": None,
        "hibernated": None,
        "materialized": None,
        "humans": None,
        "watched_bots": None,
        "viewers": None,
        "anchors": None,
        "legacy_tracked": None,
        "legacy_awake": None,
        "legacy_hibernated": None,
    }
    if raw.endswith(_UNAVAILABLE):
        counts["available"] = False
        counts["reason"] = "native_unavailable"
        return counts, _UNAVAILABLE
    if match := _NATIVE.search(raw):
        (
            registered,
            active,
            awake,
            hibernated,
            materialized,
            humans,
            watched,
            viewers,
            anchors,
        ) = (int(value) for value in match.groups())
        if not (
            awake + hibernated == active <= registered
            and watched <= min(materialized, viewers)
            and humans + watched <= anchors <= humans + materialized
        ):
            return None
        counts.update(
            {
                "registered": registered,
                "active": active,
                "awake": awake,
                "hibernated": hibernated,
                "materialized": materialized,
                "humans": humans,
                "watched_bots": watched,
                "viewers": viewers,
                "anchors": anchors,
            }
        )
        return counts, match[0]
    if match := _LEGACY.search(raw):
        tracked, hibernated, awake = map(int, match.groups()[:3])
        if tracked != awake + hibernated:
            return None
        # Lua counted its iterated subset; "real players" included watched bots.
        counts.update(
            {
                "version": 1,
                "anchors": int(match[4]) if match[4] is not None else None,
                "legacy_tracked": tracked,
                "legacy_awake": awake,
                "legacy_hibernated": hibernated,
            }
        )
        return counts, match[0]
    return None


def parse_census(line: str) -> Census | None:
    result = _decode(line)
    return result[0] if result is not None else None


def choose_census(
    samples: Iterable[tuple[float, str]], now: float, max_age: float = MAX_AGE
) -> tuple[float, Census, str] | None:
    """Prefer current v2 (including explicit outages), then current legacy data."""
    best_key: tuple[bool, int, float] | None = None
    best = None
    for at, line in samples:
        if not math.isfinite(at) or at <= 0 or at > now + 10:
            continue
        decoded = _decode(line)
        if decoded is None:
            continue
        census, message = decoded
        current = now - at <= max_age
        key = (current, census["version"] if current else 0, at)
        if best_key is None or key > best_key:
            best_key = key
            best = at, census, message
    return best
