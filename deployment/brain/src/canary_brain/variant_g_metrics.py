"""Deterministic readings of native hunt offers and confirmed outcomes."""

import math
from dataclasses import dataclass
from typing import Any

from .protocol import Observation
from .variant_f_actions import _ROUTE, _fold

# Whole monster names only. An offer for a Dragon Lord does not imply Dragon.
_NAMES = {
    "wolf": ("wolves", "lobo", "lobos"),
    "dwarf": ("dwarves", "anao", "anoes"),
    "dwarf soldier": ("anao soldado", "anoes soldados"),
    "dwarf guard": ("anao guarda", "anoes guardas"),
    "pirate": ("pirata", "piratas"),
    "pirate marauder": ("pirata", "piratas", "pirata saqueador", "piratas saqueadores"),
    "dragon": ("dragao", "dragoes"),
    "dragon lord": (
        "lorde dragao",
        "lordes dragoes",
        "senhor dos dragoes",
        "senhores dos dragoes",
    ),
    "dragon hatchling": ("filhote de dragao", "filhotes de dragao"),
    "orc shaman": ("xama orc", "xamas orcs", "orc xama", "orcs xamas"),
    "hydra": ("hidra", "hidras"),
    "cyclops": ("ciclope", "ciclopes"),
    "rat": ("rato", "ratos"),
    "spider": ("aranha", "aranhas"),
}


def target_aliases(target: str) -> set[str]:
    """Return normalized spellings for one offered English monster name."""
    key = _fold(target.strip())
    forms = {key, *_NAMES.get(key, ())}
    if not key.endswith("s") and key != "wolf":
        forms.add(key + "s")
    return forms


@dataclass(frozen=True)
class Route:
    id: str
    name: str
    targets: tuple[str, ...]
    distance: int
    floor: int
    min_level: int | None
    max_level: int | None
    xp_per_minute: float | None

    def accepts_level(self, level: int) -> bool:
        return (self.min_level is None or self.min_level <= level) and (
            self.max_level is None or level <= self.max_level
        )

    def matches_target(self, target: str) -> bool:
        term = _fold(target.strip())
        return any(term in target_aliases(name) for name in self.targets)


def _rate(episode: dict[str, Any]) -> float | None:
    if episode.get("status") != "completed":
        return None
    metrics = episode.get("metrics")
    if not isinstance(metrics, dict):
        return None
    xp = metrics.get("xp_delta")
    seconds = metrics.get("elapsed_seconds")
    if not isinstance(xp, (int, float)) or isinstance(xp, bool):
        return None
    if not isinstance(seconds, (int, float)) or isinstance(seconds, bool):
        return None
    if not (0 <= xp < math.inf and 0 < seconds < math.inf):
        return None
    try:
        rate = xp * 60 / seconds
    except OverflowError:
        return None
    return rate if math.isfinite(rate) else None


def routes(
    state: Observation, memory: list[dict[str, Any]] | None = None
) -> dict[str, Route]:
    """Read formatHuntDescription. Keep the latest observed attempt per route."""
    rates: dict[str, float | None] = {}
    for event in memory or ():
        key = event.get("candidate")
        if event.get("kind") == "observed_episode" and isinstance(key, str):
            rates[key] = _rate(event)

    result: dict[str, Route] = {}
    for action in state.actions:
        if action.action != "hunt":
            continue
        match = _ROUTE.fullmatch(action.description)
        if not match:
            continue
        name, low, high, ceiling, dist, location, raw = match.groups()
        minimum = int(low) if low else None
        maximum = int(high or ceiling) if high or ceiling else None
        floor = (
            state.bot.position[2]
            if location == "same floor"
            else int(location.split()[1])
        )
        targets = tuple(t.strip() for t in raw.split(",")) if raw else ()
        if (
            not name.strip()
            or minimum == 0
            or maximum == 0
            or (minimum is not None and maximum is not None and minimum > maximum)
            or not 0 <= floor <= 15
            or len(targets) > 3
            or any(not t for t in targets)
        ):
            continue
        result[action.id] = Route(
            action.id,
            name.strip(),
            targets,
            int(dist),
            floor,
            minimum,
            maximum,
            rates.get(action.id),
        )
    return result
