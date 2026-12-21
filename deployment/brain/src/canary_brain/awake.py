"""Deterministic local fallback shared with offline shadow comparisons."""

from .protocol import Observation


def awake_fallback(snapshot: Observation, allowed: set[str]) -> str | None:
    """Choose a local proposal from eligible offers before learned hunt selection."""
    priorities = (
        ("resupply", "hunt", "retreat")
        if snapshot.bot.potions < 20
        else ("hunt", "resupply", "retreat")
    )
    return next(
        (
            item.id
            for action in priorities
            for item in snapshot.actions
            if item.action == action and item.id in allowed
        ),
        None,
    )
