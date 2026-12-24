"""Separate local WSL and release pilot endpoints and generated files."""

from pathlib import Path
from typing import NamedTuple

BASE = Path(__file__).resolve().parent


class Profile(NamedTuple):
    port: int
    game: int
    web: int
    folder: Path


def profile(pilot):
    if pilot:
        return Profile(18726, 17172, 18080, BASE / "runtime" / "piloto")
    return Profile(18725, 7172, 8080, BASE / "runtime" / "local")
