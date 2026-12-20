"""Resolve explicit numeric and conjunctive orders before the standard router."""

import re
from dataclasses import replace
from typing import Any

from . import variant_g_router
from .experimental_router import _fold
from .intent_routing import planning_signals
from .protocol import Observation
from .provider import DialogueRoute, Provider
from .variant_f_router import _DEFERRED, _FOCUS
from .variant_g_metrics import Route, routes, target_aliases

_RELATIVE = re.compile(
    r"([\w -]+?) (?:que (?:esta|ta) )?mais (longe|distante|perto|proxim[oa])(?: de voce| de ti)?"
)
_GUIDE = r"(?:me )?(?:lev[ae]|gui[ae]) "
_DISTANCE = re.compile(
    _GUIDE + r"(?:(?:a|ate|pra|para|na) )?(?:a )?(?:rota|hunt|caca) "
    r"(?:de|a|com) (\d{1,6}) casas?(?: daqui)?(?P<reference> que [\w -]+)?"
)
_PAIR = re.compile(
    r"(?:" + _GUIDE + r"(?:pra|para) |vamos |bora )cacar "
    r"(?:onde (?:tem|ha) )?([\w -]+?) e ([\w -]+?)(?: junt[oa]s)?"
)
_INTERNAL = re.compile(
    r"\b(?:hunt|target):\w+|\b(?:hold|follow|retreat|resupply|release)\b|\bcontinue \(",
    re.IGNORECASE,
)


def _focus(state: Observation, term: str, direction: str) -> DialogueRoute:
    """Use the same tile metric as Position::getDiagonalDistance, never offer order."""
    x, y, z = state.bot.position
    choices = []
    for candidate in state.actions:
        if candidate.action != "target":
            continue
        name = candidate.description.removeprefix("Prioritize visible monster ")
        if term not in target_aliases(name):
            continue
        visible = [
            m
            for m in state.nearby
            if type(m.get("id")) is int and f"target:{m['id']}" == candidate.id
        ]
        pos = visible[0].get("position") if len(visible) == 1 else None
        if (
            not isinstance(pos, list)
            or len(pos) != 3
            or type(pos[0]) is not int
            or type(pos[1]) is not int
            or type(pos[2]) is not int
            or pos[2] != z
            or visible[0].get("name") != name
        ):
            return DialogueRoute(
                "clarify",
                reply="Não consigo comparar as posições. Qual alvo você quer?",
            )
        distance = max(abs(pos[0] - x), abs(pos[1] - y))
        choices.append((distance, candidate.id, name))
    if not choices:
        return DialogueRoute(
            "converse", reply="Não vejo esse alvo entre os que posso priorizar."
        )
    far = direction in {"longe", "distante"}
    best = (max if far else min)(d for d, _, _ in choices)
    matches = [(key, name) for d, key, name in choices if d == best]
    if len(matches) != 1:
        return DialogueRoute(
            "clarify", reply="Há alvos à mesma distância. Qual deles você quer?"
        )
    key, name = matches[0]
    qualifier = "distante" if far else "perto"
    return DialogueRoute("act", key, reply=f"Vou priorizar o {name} mais {qualifier}.")


def _hunt(state: Observation, command: str) -> DialogueRoute | None:
    distance = _DISTANCE.fullmatch(command)
    pair = _PAIR.fullmatch(command)
    if not distance and not pair:
        return None
    matches: list[Route] = []
    for route in routes(state).values():
        if variant_g_router.excluded(
            command, route, state.bot.position[2], state.bot.level
        ):
            continue
        if distance and route.distance != int(distance[1]):
            continue
        if pair and not all(route.matches_target(term) for term in pair.groups()):
            continue
        matches.append(route)
    if not matches:
        return DialogueRoute(
            "converse", reply="Não encontrei uma rota disponível que atenda ao pedido."
        )
    if len(matches) > 1:
        names = ", ".join(sorted(r.name for r in matches))
        return DialogueRoute(
            "clarify", reply=f"Qual dessas rotas você prefere: {names}?"
        )
    selected = matches[0]
    if distance and distance["reference"]:
        return DialogueRoute("clarify", reply=f"Você quer seguir para {selected.name}?")
    goal = " para caçar os dois alvos" if pair else ""
    return DialogueRoute(
        "act",
        selected.id,
        reply=f"Vou te guiar até {selected.name}{goal}. Pode me seguir.",
    )


def _player_reply(state: Observation, result: DialogueRoute) -> DialogueRoute:
    """Keep internal choice labels in routing metadata only."""
    if not _INTERNAL.search(result.reply) and len(result.reply) <= 600:
        return result
    if result.decision == "clarify":
        return replace(
            result, candidate_id=None, reply="Pode confirmar qual opção você quer?"
        )
    if result.decision == "act":
        selected = next((a for a in state.actions if a.id == result.candidate_id), None)
        if selected:
            reply = {
                "follow": "Vou te acompanhar.",
                "hold": "Vou manter a posição.",
                "retreat": "Vou iniciar o recuo.",
                "resupply": "Vou tentar repor as poções.",
                "target": "Vou priorizar o alvo pedido.",
                "hunt": "Vou guiar a caçada. Pode me seguir.",
            }.get(selected.action, "Vou tentar fazer isso.")
            return replace(result, reply=reply)
    return DialogueRoute("clarify", reply="Pode especificar melhor o pedido?")


async def route_dialogue(
    bot: Provider,
    observation: Observation,
    text: str,
    authorized: bool,
    history: list[dict[str, Any]] | None = None,
) -> DialogueRoute | None:
    if not authorized or any(planning_signals(text)):
        return None
    command = variant_g_router._normalize(text)
    if (
        "?" in command
        or _DEFERRED.search(command)
        or re.search(r"\bnao agora\b", _fold(text))
    ):
        return DialogueRoute("converse")
    local = None
    focus = _FOCUS.fullmatch(command)
    if focus and (relative := _RELATIVE.fullmatch(focus[1])):
        local = _focus(observation, relative[1], relative[2])
    if not local:
        local = _hunt(observation, command)
    result = local or await variant_g_router.route_dialogue(
        bot, observation, text, authorized, history
    )
    return _player_reply(observation, result) if result else None
