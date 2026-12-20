"""Constrain automatic proposals and policy exploration to the same native offers."""

import math
import re
from dataclasses import replace
from typing import Any

from . import variant_g_actions as hunt
from .protocol import Observation
from .provider import Provider
from .variant_f_actions import _eligible, _fold
from .variant_g_metrics import Route, routes, target_aliases

Context = dict[str, Any]
_UNITS = re.compile(r"\b(?:entre|de) (\d{1,5}) (?:e|a|ate) (\d{1,5}) (?:casas|tiles)\b")
_MARGIN = re.compile(
    r"\b(?:consumo de|gastar|consumir) (\d{1,5}) pocoes\b[^.;\n\d]{0,60}?"
    r"(?:reserve|reservar|guarde|margem de|reserva de) (?:mais )?(\d{1,5})\b(?!\s*(?:xp|casas|tiles|minutos|segundos|%))"
)
_PER_POTION = re.compile(r"\bxp\s*(?:por |/)(?:pocao|pot)\b")
_NO_BUY = re.compile(
    r"\b(?:nao (?:compre|reponha|reabasteca|repita)|sem (?:comprar|repor))\b"
)


class NoEligibleAction(ValueError):
    """The admitted action list contains no compatible proposal."""


def _context(memory: Context | None) -> tuple[str, list[Context]]:
    entries: list[Context] = []
    for key in ("episodes", "operator_advice"):
        records = (memory or {}).get(key, [])
        if key == "operator_advice" and isinstance(records, str):
            records = [{"kind": "operator_advice", "text": records}]
        if isinstance(records, list):
            # Supervisor guidance arrives newest first, observed facts oldest first.
            source = reversed(records) if key == "operator_advice" else iter(records)
            entries.extend(item for item in source if isinstance(item, dict))
    advice = _fold(
        "\n".join(
            str(e.get("text", ""))
            for e in entries
            if e.get("kind") == "operator_advice"
        )
    )
    return advice, [e for e in entries if e.get("kind") == "observed_episode"]


def _constraints(
    advice: str, offers: dict[str, Route], floor: int
) -> hunt.Requirements:
    # Hide digits in route names from the stock parser. Both the offer and each
    # mention use the same spelling, so numbered destinations remain distinct.
    digits = str.maketrans("0123456789", "⓪①②③④⑤⑥⑦⑧⑨")
    masked = {}
    for uid, route in offers.items():
        name = _fold(route.name)
        masked[uid] = replace(route, name=name.translate(digits))
        if any(c.isdigit() for c in name):
            advice = re.sub(
                rf"\b{re.escape(name)}\b", lambda m: m[0].translate(digits), advice
            )
    advice = re.sub(r"\b(?:andar|piso) em que estamos\b", "mesmo andar", advice)
    advice = _MARGIN.sub(lambda m: f"minimo de {int(m[1]) + int(m[2])} pocoes", advice)
    for route in masked.values():
        advice = re.sub(
            rf"\b{re.escape(route.name)} pode esperar\b",
            lambda match: "evite " + match[0].removesuffix(" pode esperar"),
            advice,
        )
    rules = hunt._constraints(advice, masked, floor)
    for low, high in _UNITS.findall(advice):
        rules.eligible.intersection_update(
            k for k, r in offers.items() if int(low) <= r.distance <= int(high)
        )
    return rules


def _efficiency(pool: list[Route], events: list[Context]) -> list[Route]:
    latest = {e["candidate"]: e for e in events if isinstance(e.get("candidate"), str)}
    rates: dict[str, float] = {}
    for r in pool:
        event = latest.get(r.id, {})
        metrics = event.get("metrics")
        if event.get("status") != "completed" or not isinstance(metrics, dict):
            continue
        xp, delta = metrics.get("xp_delta"), metrics.get("supply_delta")
        if (
            not isinstance(xp, (int, float))
            or not isinstance(delta, (int, float))
            or isinstance(xp, bool)
            or isinstance(delta, bool)
        ):
            continue
        if 0 <= xp < math.inf and -math.inf < delta < 0:
            try:
                rate = xp / -delta
            except OverflowError:
                continue
            if math.isfinite(rate):
                rates[r.id] = rate
    best = max(rates.values(), default=None)
    return [r for r in pool if r.id in rates and rates[r.id] == best]


def _nearest(state: Observation, advice: str) -> set[str]:
    request = re.search(
        r"\b(?:foque|foca|priorize|prioriza|ataque|ataca|mire|mira) (?:primeiro )?(?:[oa] |n[oa] )?([\w -]+?) (?:mais perto|mais proxim[ao]|de menor distancia)\b",
        advice,
    )
    if not request or re.search(r"\b(?:nao|evite|exceto|se|sem)\b", advice):
        return set()
    x, y, z = state.bot.position
    targets = {a.id: a.description for a in state.actions if a.action == "target"}
    distances: dict[str, int] = {}
    for item in state.nearby:
        name, position, uid = item.get("name"), item.get("position"), item.get("id")
        key = f"target:{uid}"
        if (
            type(uid) is not int
            or not isinstance(name, str)
            or targets.get(key) != f"Prioritize visible monster {name}"
        ):
            continue
        if (
            not isinstance(position, list)
            or len(position) != 3
            or any(type(v) is not int for v in position)
        ):
            continue
        px, py, pz = position
        if not isinstance(px, int) or not isinstance(py, int) or pz != z:
            continue
        distance = max(abs(px - x), abs(py - y))
        if distance <= 6 and request[1] in target_aliases(name):
            distances[key] = distance
    best = min(distances.values(), default=None)
    return {k for k, v in distances.items() if v == best}


def allowed_actions(state: Observation, memory: Context | None = None) -> set[str]:
    """Return native IDs that may be used by the model and local fallbacks."""
    player = state.bot
    if not player.alive:
        return set()
    advice, events = _context(memory)

    def ids(*kinds: str) -> set[str]:
        return {a.id for a in state.actions if a.action in kinds}

    if player.objective_running and player.objective == "retreat":
        return ids("continue")
    if player.health < 40 and ids("retreat"):
        return ids("retreat")
    safe = (
        player.health >= 80
        and not state.messages
        and (state.party is not None or state.autonomous)
        and not (
            state.party and any(m.online and m.health < 50 for m in state.party.status)
        )
    )
    if not safe or state.nearby or ids("target"):
        if safe:
            nearest = _nearest(state, advice)
            if nearest:
                return nearest
        return ids("target", "retreat", "continue")
    if player.objective_running:
        return ids("continue")

    offers = routes(state, events)
    rules = _constraints(advice, offers, player.position[2])
    eligible = [
        offers[a.id]
        for a in state.actions
        if a.id in rules.eligible
        and offers[a.id].accepts_level(player.level)
        and _eligible(a, state, "", events) is not None
    ]
    ready = [
        r for r in eligible if player.potions >= rules.minimum.get(r.id, rules.default)
    ]
    if not ready and not advice and player.potions >= rules.default and not offers:
        # Older offers without structured descriptions are still server-admitted.
        legacy = {
            a.id
            for a in state.actions
            if a.action == "hunt"
            and not a.description.startswith("Guide a prudent party hunt:")
        }
        if legacy:
            return legacy
    if not ready:
        # The server offers resupply below its own stock threshold.
        low = bool(eligible) or (
            not ids("hunt")
            and (
                player.potions < rules.default
                or (state.autonomous and state.party is None)
            )
        )
        if low and not _NO_BUY.search(advice) and ids("resupply"):
            return ids("resupply")
        return ids("continue") or (
            ids("retreat") if not ids("hunt", "resupply") else set()
        )
    if len(ready) > 1 and re.search(r"\b(?:alterne|alternar|varie|variar)\b", advice):
        streak = re.search(
            r"\b(um|uma|duas|dois|tres|[1-9]\d?) (?:visitas?|vezes?|cacadas?)\b", advice
        )
        if streak:
            value = streak[1]
            count = (
                int(value)
                if value.isdigit()
                else {"um": 1, "uma": 1, "duas": 2, "dois": 2, "tres": 3}[value]
            )
            visits = [
                e["candidate"]
                for e in events
                if e.get("status") == "completed"
                and str(e.get("candidate")).startswith("hunt:")
            ]
            if len(visits) >= count and all(v == visits[-1] for v in visits[-count:]):
                ready = [r for r in ready if r.id != visits[-1]]
    ranked = (
        _efficiency(ready, events)
        if _PER_POTION.search(advice)
        else hunt._rank(ready, advice, events)
    )
    return {r.id for r in ranked} or ids("continue")


async def decide(
    bot: Provider, state: Observation, memory: Context | None = None
) -> str:
    allowed = allowed_actions(state, memory)
    if not allowed:
        raise NoEligibleAction("no compatible action")
    if len(allowed) == 1:
        return next(iter(allowed))
    filtered = [a for a in state.actions if a.id in allowed]
    narrowed = state.model_copy(update={"actions": filtered})
    choice = await bot.decide(narrowed, memory)
    if not isinstance(choice, str) or choice not in allowed:
        raise ValueError("provider selected a filtered action")
    return choice
