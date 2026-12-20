"""Experimental routing by explicit destination and monster constraints."""

import re
from typing import Any

from . import experimental_router as previous
from .intent_routing import planning_signals
from .protocol import Candidate, Observation
from .provider import DialogueRoute, Provider

# A route may list a family member (e.g. Pirate Marauder). A visible
# combat target, on the other hand, always needs the exact monster name.
_ALIASES = {
    "pirata": "pirate",
    "piratas": "pirate",
    "lobo": "wolf",
    "lobos": "wolf",
    "wolves": "wolf",
    "anao": "dwarf",
    "anoes": "dwarf",
    "dwarves": "dwarf",
    "dragao": "dragon",
    "dragoes": "dragon",
    "ciclope": "cyclops",
    "ciclopes": "cyclops",
    "rato": "rat",
    "ratos": "rat",
    "aranha": "spider",
    "aranhas": "spider",
}
_FOCUS = re.compile(r"(?:foca|foque|prioriz[ae]|mira|mire) (?:n?[oa] )?([\w -]+)")
_GUIDE = re.compile(
    r"(?:(?:me )?(?:lev[ae]|gui[ae]) (?:n[oa]s?|a[oa]s?|pra|para|ate) "
    r"(?:[ao] |d[oa]s? |cacar )?|(?:vamos|bora) cacar )"
    r"(?P<place>[\w -]+?)(?: (?:pra|para) cacar (?P<monster>[\w -]+?))?"
    r"(?:, nao (?:n[oa]s?|a[oa]s?) (?P<exclude>[\w -]+))?"
)
_DEFERRED = re.compile(
    r"\b(?:se|caso|quando|amanha|depois|mais tarde|nunca|assim que|talvez|daqui a)\b"
)


def _target_matches(targets: list[str], requested: str) -> bool:
    term = _ALIASES.get(requested, requested)
    return any(
        term in (target, target + "s")
        or (term in {"pirate", "dwarf"} and target.startswith(term + " "))
        for target in targets
    )


def _hunt(hunts: list[Candidate], match: re.Match[str]) -> DialogueRoute:
    place, monster, exclude = match.groups()
    matches: list[tuple[str, str]] = []
    for hunt in hunts:
        desc = hunt.description.removeprefix("Guide a prudent party hunt: ")
        name, _, details = desc.partition(" (")
        targets = []
        if details.endswith(")") and ", targets: " in details:
            targets = previous._fold(details[:-1].partition(", targets: ")[2]).split(
                ", "
            )
        route_name = previous._fold(name)
        if exclude and (route_name == exclude or _target_matches(targets, exclude)):
            continue
        if monster:
            if place != route_name or not _target_matches(targets, monster):
                continue
        elif place != route_name and not _target_matches(targets, place):
            continue
        matches.append((hunt.id, name))
    if not matches:
        return DialogueRoute(
            "converse", reply="Não encontrei uma rota disponível para esse pedido."
        )
    if len(matches) > 1:
        options = ", ".join(sorted(name for _, name in matches))
        return DialogueRoute(
            "clarify", reply=f"Qual dessas rotas você prefere: {options}?"
        )
    candidate, name = matches[0]
    goal = f" para caçar {monster}" if monster else ""
    return DialogueRoute(
        "act", candidate, reply=f"Vou te guiar até {name}{goal}. Pode me seguir."
    )


async def route_dialogue(
    bot: Provider,
    observation: Observation,
    text: str,
    authorized: bool,
    history: list[dict[str, Any]] | None = None,
) -> DialogueRoute | None:
    if not authorized or any(planning_signals(text)):
        return None
    command = previous._fold(text).rstrip("!. ")
    if "?" in command or _DEFERRED.search(command):
        return DialogueRoute("converse")
    command = re.sub(
        r"^(?:mudei de ideia|pensando melhor|por favor)[,.!]? |,? por favor$",
        "",
        command,
    )
    command = command.removesuffix(" agora")
    if re.fullmatch(r"(?:fica|fique|espera|espere) (?:ai|aqui) mesmo", command):
        command = command.removesuffix(" mesmo")
    if focus := _FOCUS.fullmatch(command):
        target = _ALIASES.get(focus[1], focus[1])
        candidates = [
            item
            for item in observation.actions
            if item.action == "target"
            and previous._fold(
                item.description.removeprefix("Prioritize visible monster ")
            )
            == target
        ]
        return previous._propose(candidates, f"Vou priorizar {target}.")
    if (
        not previous._GENERIC_HUNT.fullmatch(command)
        and not previous._REFERENCE.search(command)
        and (match := _GUIDE.fullmatch(command))
    ):
        return _hunt([a for a in observation.actions if a.action == "hunt"], match)
    for action, (pattern, reply) in previous._ORDERS.items():
        if re.fullmatch(pattern, command):
            return previous._propose(
                [a for a in observation.actions if a.action == action], reply
            )
    return await previous.route_dialogue(bot, observation, text, authorized, history)
