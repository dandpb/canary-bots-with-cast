"""Constrain proposed routes to the player's explicit destination and target."""

import re
from typing import Any

from . import variant_f_router as previous
from .experimental_router import _GENERIC_HUNT, _REFERENCE, _fold
from .intent_routing import planning_signals
from .protocol import Observation
from .provider import DialogueRoute, Provider
from .variant_g_metrics import Route, routes, target_aliases

_EXCLUDE = re.compile(
    r"(?:,\s*| )(?:mas )?(?:nao|menos|exceto|evit(?:e|a|ando)) (?:ir )?(?:(?:pra|pro|para|ate|em|n[oa]s?|a[oa]s?) )?(?:[ao] )?"
)
_LOCATION = re.compile(
    r"(?:(?:me )?(?:lev[ae]|gui[ae]) (?:n[oa]s?|a[oa]s?|pra|pro|para|ate) (?:[ao] |d[oa]s? |cacar )?|(?:vamos|bora) cacar )([\w -]+?)(?: (?:pra|para) cacar ([\w -]+))?"
)
_REVERSED = re.compile(
    r"(?:quero |vamos |bora )?cacar ([\w -]+?) (?:em|n[ao]) ([\w -]+?)(,? me (?:lev[ae]|gui[ae])(?: (?:la|ate la))?)?"
)
_SWITCH = re.compile(
    r"(?:troca|troque|muda|mude) (?:o )?(?:foco|alvo) d[oa] [\w -]+? (?:pr[ao]|para [ao]) ([\w -]+)"
)


_SAME = re.compile(
    r"\b(?:sem (?:escadas?|(?:trocar|mudar) de (?:piso|andar))|"
    r"(?:no|neste|do) (?:nosso|mesmo) (?:piso|andar))\b"
)
_LIMIT = re.compile(r"\b(?:ate|no maximo|maximo de|nao mais de) (\d{1,6}) casas?\b")


def excluded(text: str, route: Route, z: int, level: int) -> str:
    if not route.accepts_level(level):
        return "nível incompatível"
    if route.floor != z and _SAME.search(text):
        return "mudança de andar"
    if any(route.distance > int(m[1]) for m in _LIMIT.finditer(text)):
        return "distância acima do limite"
    for target in route.targets:
        for alias in target_aliases(target):
            if re.search(
                rf"\b(?:sem|evite|evitar|exceto) {re.escape(alias)}(?=$|[,.!?;]| (?:e|mas|no|na|em|ate|com|por)\b)",
                text,
            ):
                return f"alvo excluído: {target}"
    return ""


def _matches(route: Route, term: str) -> bool:
    return _fold(route.name) == term or route.matches_target(term)


def _allowed(observation: Observation, command: str) -> tuple[list[Route], bool]:
    """Separate positive constraints from exclusions before considering eligibility."""
    offered = list(routes(observation).values())
    positive, *negatives = _EXCLUDE.split(command)
    viable = [
        r
        for r in offered
        if not excluded(command, r, observation.bot.position[2], observation.bot.level)
        and not any(_matches(r, term) for term in negatives)
    ]
    if reverse := _REVERSED.fullmatch(positive):
        monster, place, guide = reverse.groups()
        direct = bool(guide or positive.startswith(("vamos ", "bora ")))
    elif not _GENERIC_HUNT.fullmatch(positive) and (
        order := _LOCATION.fullmatch(positive)
    ):
        place, monster = order.groups()
        direct = True
    else:
        # Unrecognized syntax may still reach Decisions or Responses. Check
        # named destinations as whole phrases (North Bay vs North Bay East).
        names = sorted(
            {_fold(r.name) for r in offered if r.name}, key=len, reverse=True
        )
        if names:
            pattern = r"\b(?:" + "|".join(map(re.escape, names)) + r")\b"
            mentioned = set(re.findall(pattern, positive))
            if mentioned:
                viable = [r for r in viable if _fold(r.name) in mentioned]
        if target := re.search(
            r"\bcacar ([\w -]+?)(?: (?:em|na|no|por favor)\b|[,!.]|$)", positive
        ):
            viable = [r for r in viable if r.matches_target(target[1])]
        return viable, False

    if monster:
        viable = [
            r for r in viable if _fold(r.name) == place and r.matches_target(monster)
        ]
    else:
        viable = [r for r in viable if _matches(r, place)]
    return viable, direct


def _normalize(text: str) -> str:
    command = _fold(text).rstrip("!. ")
    command = re.sub(r"^por favor,? |,? por favor$", "", command)
    return command.removesuffix(" agora")


def _conflict() -> DialogueRoute:
    return DialogueRoute(
        "converse",
        reply="Não encontrei uma rota disponível que combine o destino e o alvo pedidos.",
    )


def validate_hunt(
    observation: Observation, text: str, candidate_id: str
) -> DialogueRoute | None:
    """Guard model proposals without silently choosing an alternative."""
    allowed, _ = _allowed(observation, _normalize(text))
    return None if any(r.id == candidate_id for r in allowed) else _conflict()


async def route_dialogue(
    bot: Provider,
    observation: Observation,
    text: str,
    authorized: bool,
    history: list[dict[str, Any]] | None = None,
) -> DialogueRoute | None:
    if not authorized or any(planning_signals(text)):
        return None
    command = _normalize(text)
    if re.search(r"\bnao agora\b", _fold(text)):
        return DialogueRoute("converse")
    if "?" in command or previous._DEFERRED.search(command):
        return DialogueRoute("converse")
    if switch := _SWITCH.fullmatch(command):
        return await previous.route_dialogue(
            bot, observation, f"Foca {switch[1]}", authorized, history
        )
    if (
        observation.bot.objective_running
        and observation.bot.objective == "hold"
        and re.search(r"\b(?:mantem|mantenha|continua) a pausa$", command)
    ):
        return DialogueRoute("converse", reply="Vou manter a pausa atual.")
    if not _REFERENCE.search(command):
        available, direct = _allowed(observation, command)
        if direct:
            if not available:
                return _conflict()
            if len(available) > 1:
                names = ", ".join(sorted(r.name for r in available))
                return DialogueRoute(
                    "clarify", reply=f"Qual dessas rotas você prefere: {names}?"
                )
            route = available[0]
            target = re.search(r"\bcacar ([\w -]+?)(?= (?:em|na|no) |,|$)", command)
            goal = f" para caçar {target[1]}" if target else ""
            return DialogueRoute(
                "act",
                route.id,
                reply=f"Vou te guiar até {route.name}{goal}. Pode me seguir.",
            )

    result = await previous.route_dialogue(bot, observation, text, authorized, history)
    if (
        result
        and result.decision == "act"
        and result.candidate_id
        and result.candidate_id.startswith("hunt:")
    ):
        return validate_hunt(observation, text, result.candidate_id) or result
    return result
