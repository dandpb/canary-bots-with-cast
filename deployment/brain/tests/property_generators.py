"""Seeded, boundary-biased generators for the Brain property tests.

There is no ``hypothesis`` dependency and none may be added: each generator
draws from a ``random.Random`` the test seeds explicitly, and every generator
injects the boundary values that historically broke this worker (zero, one,
max, one past max, negative, empty, duplicates, shuffled order) so a fixed
seed always reaches the same edges. Shrinking is not required: every
assertion message carries the seed through :meth:`SeededCase.fail`, so a
failing case replays exactly.
"""

import random
from collections.abc import Sequence
from typing import NoReturn, TypeVar

T = TypeVar("T")

BOUNDARY_PROBABILITIES = (0.0, 1.0, 0.30, 0.70, 0.25, 0.50, 0.300001, 0.699999)


class SeededCase:
    """One replayable property case: a seed, its rng, and seeded failures."""

    def __init__(self, seed: int) -> None:
        self.seed = seed
        self.rng = random.Random(seed)

    def fail(self, message: str) -> NoReturn:
        raise AssertionError(f"{message} [seed={self.seed}]")

    def check(self, condition: bool, message: str) -> None:
        if not condition:
            self.fail(message)

    def pick(self, sequence: Sequence[T]) -> T:
        return self.rng.choice(sequence)

    def shuffled(self, sequence: Sequence[T]) -> list[T]:
        copied = list(sequence)
        self.rng.shuffle(copied)
        return copied

    def maybe(self, value: T, alternative: T, probability: float = 0.3) -> T:
        return alternative if self.rng.random() < probability else value


def boundary_int(rng: random.Random, low: int, high: int) -> int:
    """Draw an int biased to low, high, one past each edge, zero and one."""
    edge = rng.choice(
        (
            0,
            1,
            low,
            low - 1,
            high,
            high + 1,
            rng.randint(low, high) if high > low else low,
        )
    )
    return edge


def boundary_float(rng: random.Random, low: float, high: float) -> float:
    """Draw a float biased to the closed edges, just outside them and 0/1."""
    return rng.choice(
        (
            0.0,
            1.0,
            low,
            high,
            low - 0.001,
            high + 0.001,
            rng.uniform(low, high) if high > low else low,
        )
    )


def boundary_count(rng: random.Random, threshold: int) -> int:
    """Draw a sample count biased around a gating threshold."""
    return rng.choice(
        (
            0,
            1,
            threshold - 1,
            threshold,
            threshold + 1,
            threshold * 2,
            rng.randint(0, threshold * 3),
        )
    )


def boundary_text(rng: random.Random, length: int) -> str:
    """Draw a string biased to empty, one char, the exact cap and one past."""
    alphabet = "aäç Hunting RESET\t"
    choice = rng.choice(("empty", "one", "cap", "past", "random"))
    if choice == "empty":
        return ""
    if choice == "one":
        return "x"
    if choice == "cap":
        return "".join(rng.choice(alphabet) for _ in range(length))
    if choice == "past":
        return "".join(rng.choice(alphabet) for _ in range(length + 1))
    return "".join(rng.choice(alphabet) for _ in range(rng.randint(1, length)))


def candidate_ids(rng: random.Random, count: int) -> list[str]:
    """Unique ``hunt:`` candidate ids (confirmable arms for the bandit)."""
    return [f"hunt:{rng.randrange(1000)}-{index}" for index in range(count)]


def with_duplicates(rng: random.Random, items: Sequence[str]) -> list[str]:
    """Return the items with one duplicated element inserted."""
    if not items:
        return []
    copied = list(items)
    position = rng.randrange(len(copied) + 1)
    copied.insert(position, copied[rng.randrange(len(copied))])
    return copied


def boundary_metrics(rng: random.Random) -> dict[str, float]:
    """Episode metrics biased to every historically broken edge."""
    return {
        "progress": rng.choice((0.0, 1.0, -1.0, 2.0, 0.5, rng.random())),
        "elapsed_seconds": rng.choice(
            (0.0, 4.999, 5.0, 300.0, 1e9, rng.random() * 3600)
        ),
        "deaths": rng.choice((0.0, 1.0, 3.0)),
        "danger": rng.choice((0.0, 1.0, -0.5, 1.5, rng.random())),
        "level": rng.choice((0.0, 1.0, 8.0, 1e9, rng.random() * 500)),
        "party_size": rng.choice((0.0, 1.0, 4.0)),
        "xp_delta": rng.choice((0.0, -5.0, 1.0, 250000.0)),
        "defeats_delta": rng.choice((0.0, -1.0, 5.0)),
        "supply_delta": rng.choice((0.0, -40.0, 40.0)),
        "party_distance": rng.choice((0.0, 12.0, 120.0)),
        "novelty": rng.choice((0.0, 1.0, 0.5)),
        "efficiency": rng.choice((0.0, 1.0, 0.5)),
    }
