"""Variant G: resolve explicit operator constraints before ranking idle hunts."""

import re
from dataclasses import dataclass, field
from typing import Any

from . import experimental_actions, provider
from . import variant_f_actions as previous
from .protocol import Observation
from .variant_g_metrics import Route, routes, target_aliases

_MINIMUM = re.compile(
    r"\b(?:(?:minimo|menos|abaixo|reserva|a partir|mais) de |pelo menos |"
    r"(?:minimo|reserva|normal|exijo|exige|exigir|requer|precisa|bastam|basta|necessario)"
    r" (?:e )?(?:de )?)?(\d{1,5})(?: (?:pocoes|pocao|pots?)\b)?"
)
_NEGATED = re.compile(
    r"\b(?:sem|exceto|evit\w*|exclu\w*|ignore|nao(?: quero| escolha| use| va)?|nunca|longe de)\s+(?:[ao]s? )?$"
)
_SAME = re.compile(
    r"\b(?:(?:mesmo|nosso|este|neste) (?:andar|piso)|(?:andar|piso) atual|sem (?:trocar|mudar|sair) d[eo] (?:andar|piso)|sem escadas)\b"
)


@dataclass
class Requirements:
    eligible: set[str]
    minimum: dict[str, int] = field(default_factory=dict)
    default: int = 20


def _mentions(text: str, offers: dict[str, Route]) -> list[tuple[int, int, set[str]]]:
    vocabulary: dict[str, set[str]] = {}
    for k, route in offers.items():
        vocabulary.setdefault(previous._fold(route.name), set()).add(k)
        for target in route.targets:
            for name in target_aliases(target):
                vocabulary.setdefault(name, set()).add(k)
    names = "|".join(
        re.escape(word) for word in sorted(vocabulary, key=len, reverse=True) if word
    )
    if not names:
        return []
    return [
        (m.start(), m.end(), vocabulary[m[0]])
        for m in re.finditer(rf"\b(?:{names})\b", text)
    ]


def _constraints(advice: str, offers: dict[str, Route], floor: int) -> Requirements:
    rules = Requirements(set(offers))
    if _SAME.search(advice):
        rules.eligible.intersection_update(
            k for k, r in offers.items() if r.floor == floor
        )
    for m in re.finditer(r"\b(?:andar|piso) (\d{1,2})\b", advice):
        avoid = bool(_NEGATED.search(advice[: m.start()]))
        rules.eligible.intersection_update(
            k for k, r in offers.items() if (r.floor == int(m[1])) != avoid
        )
    for sentence in re.split(r"[.;!\n]", advice):
        if not sentence.strip():
            continue
        # An omitted unit is allowed only in a stock instruction or exception.
        stock_context = re.search(
            r"\b(?:pocoes|pocao|pots?|reserva|estoque)\b", sentence
        )
        limits = [
            m
            for m in _MINIMUM.finditer(sentence)
            if (stock_context or ("exijo" in sentence and "pocoes" in advice))
            and (m[0] != m[1] or stock_context)
            and not re.search(
                r"\b(?:andar|piso|nivel|distancia) $", sentence[: m.start()]
            )
            and not re.match(
                r"\s*(?:xp|casas?|tiles?|metros?|minutos?|segundos?|visitas?|vezes|%|monstros?|derrotas?)\b",
                sentence[m.end() :],
            )
        ]
        mentions = _mentions(sentence, offers)
        # Explicit destination + target must both be present, even when one
        # term is absent from the vocabulary of all admitted offers.
        pair = re.search(
            r"\b(?:rota |vamos a |vamos para |ir a |ir para )(.+?) (?:pra|para) (?:cacar|enfrentar|alvo) (.+?)(?=,|$| (?:no|na|sem|com|agora|e) )",
            sentence,
        )
        if pair:
            rules.eligible.intersection_update(
                k
                for k, r in offers.items()
                if previous._fold(r.name)
                == pair[1].removeprefix("a rota ").removeprefix("rota ")
                and r.matches_target(pair[2])
            )
        chosen: set[str] | None = None
        last_end = 0
        for start, end, scope in mentions:
            prefix = sentence[:start]
            if _NEGATED.search(prefix):
                rules.eligible.difference_update(scope)
            elif (
                not limits
                and not re.search(
                    r"\b(?:aceito|pode ter|tambem serve|tanto faz)\b", prefix
                )
                or re.search(
                    r"\b(?:vamos|quero|prefiro|escolha|priorize|parta|va)(?: (?:ir|a|ao|para|por|cacar|na|no|em|a rota))* $",
                    prefix,
                )
            ):
                if chosen is None:
                    chosen = set(scope)
                elif re.search(r"\bou\b", sentence[last_end:start]):
                    chosen.update(scope)
                else:
                    chosen.intersection_update(scope)
                last_end = end
        if chosen is not None:
            rules.eligible.intersection_update(chosen)
        for i, m in enumerate(limits):
            left = limits[i - 1].end() if i else 0
            right = limits[i + 1].start() if i + 1 < len(limits) else len(sentence)
            text = sentence[left : m.start()]
            threshold = int(m[1]) + int(m[0].startswith("mais de "))
            before = [
                scope for start, end, scope in mentions if left <= start < m.start()
            ]
            after = [
                scope for start, end, scope in mentions if m.end() <= start < right
            ]
            if re.search(r"\b(?:geral|normal|padrao|todas)\b", text) and not before:
                rules.default = threshold
            elif before or after:
                scope = before[-1] if before else after[0]
                for k in scope:
                    rules.minimum[k] = threshold
            else:
                rules.default = threshold
    return rules


def _rank(pool: list[Route], advice: str, events: list[dict[str, Any]]) -> list[Route]:
    if len(pool) < 2:
        return pool
    last = {
        e.get("candidate"): e for e in events if isinstance(e.get("candidate"), str)
    }
    if re.search(r"\b(?:deu certo|dado certo|ja funcionou|com sucesso)\b", advice):
        pool = [r for r in pool if last.get(r.id, {}).get("status") == "completed"]
    if not pool:
        return []
    if re.search(
        r"\b(?:mais perto|mais curt[ao]|mais proxim[ao]|menor distancia)\b", advice
    ):
        best = min(r.distance for r in pool)
        return [r for r in pool if r.distance == best]
    if re.search(r"\b(?:mais|maior|melhor) (?:ganho de )?xp\b", advice):
        per_minute = bool(re.search(r"xp *(?:por |/)min", advice))
        scores: dict[str, float] = {}
        for r in pool:
            event = last.get(r.id, {})
            metrics = event.get("metrics")
            value = (
                r.xp_per_minute
                if per_minute
                else metrics.get("xp_delta")
                if isinstance(metrics, dict)
                else None
            )
            if (
                isinstance(value, (int, float))
                and not isinstance(value, bool)
                and event.get("status") == "completed"
            ):
                scores[r.id] = value
        if scores:
            high = max(scores.values())
            return [r for r in pool if scores.get(r.id) == high]
    return pool


async def decide(
    bot: provider.Provider, state: Observation, memory: dict[str, Any] | None = None
) -> str:
    player = state.bot
    actions = {item.action: item.id for item in state.actions}
    if (
        "hunt" not in actions
        or player.objective_running
        or not player.alive
        or player.health < 80
        or state.nearby
        or state.messages
        or "target" in actions
        or (state.party is None and not state.autonomous)
        or (state.party and any(m.online and m.health < 50 for m in state.party.status))
    ):
        return await previous.decide(bot, state, memory)
    entries: list[dict[str, Any]] = []
    for key in ("episodes", "operator_advice"):
        records = (memory or {}).get(key, [])
        if key == "operator_advice" and isinstance(records, str):
            records = [{"kind": "operator_advice", "text": records}]
        if isinstance(records, list):
            entries.extend(e for e in records if isinstance(e, dict))
    advice = previous._fold(
        "\n".join(
            str(e.get("text", ""))
            for e in entries
            if e.get("kind") == "operator_advice"
        )
    )
    events = [e for e in entries if e.get("kind") == "observed_episode"]
    offers = routes(state, events)
    rules = _constraints(advice, offers, player.position[2])
    eligible = [
        offers[a.id]
        for a in state.actions
        if a.id in rules.eligible
        and offers[a.id].accepts_level(player.level)
        and previous._eligible(a, state, "", events) is not None
    ]
    ready = [
        r for r in eligible if player.potions >= rules.minimum.get(r.id, rules.default)
    ]
    ranked = _rank(ready, advice, events)
    if not ranked:
        if (
            eligible
            and not ready
            and "resupply" in actions
            and not re.search(
                r"\b(?:nao (?:compre|reponha|reabasteca|repita)|sem (?:comprar|repor))\b",
                advice,
            )
        ):
            return actions["resupply"]
        if "continue" in actions:
            return actions["continue"]
        raise ValueError("no eligible route")
    if len(ranked) == 1:
        return ranked[0].id
    allowed = {r.id for r in ranked}
    if "continue" in actions:
        allowed.add(actions["continue"])
    narrowed = state.model_copy(
        update={"actions": [a for a in state.actions if a.id in allowed]}
    )
    # Only use F for ties where its legacy stock floor cannot override a lower minimum.
    fallback = experimental_actions if player.potions < 20 else previous
    choice = await fallback.decide(bot, narrowed, memory)
    if not isinstance(choice, str) or choice not in allowed:
        raise ValueError("proposal failed route constraints")
    return choice
