"""Opt-in Portuguese order routing for the E experiment only."""

import re
import unicodedata
from typing import Any

from .intent_routing import planning_signals
from .protocol import Candidate, Observation
from .provider import DialogueRoute, Provider

# Only complete, present-tense imperatives qualify. Never search for a
# command inside a longer sentence (which could negate or defer it).
_ORDERS = {
    "follow": (
        (
            r"(?:me (?:segue|siga|acompanha|acompanhe)|(?:segue|siga)-me|"
            r"(?:cola|cole) em mim|vem comigo)"
        ),
        "Vou te acompanhar.",
    ),
    "hold": (
        (
            r"(?:(?:fica|fique) (?:aqui|ai|onde (?:esta|ta)|parado)|"
            r"(?:espera|espere|aguarde|aguarda) (?:aqui|ai)|segur[ae] a posicao)"
            r"(?: por um (?:instante|momento|tempo))?"
        ),
        "Vou manter a posição por enquanto.",
    ),
    "retreat": (
        r"(?:recu[ae]|(?:recu[ae]|volt[ae]|retorne) (?:ao|pro|para o) templo)",
        "Vou iniciar o recuo.",
    ),
    "resupply": (
        (
            r"(?:(?:passa|passe|vai|va) na loja e )?"
            r"(?:compra|compre|reponha|repoe|reabastece|reabasteca|enche|encha)"
            r" (?:(?:o estoque de|as|os|mais) )?(?:pocoes|pots|suprimentos)"
        ),
        "Vou tentar repor os suprimentos.",
    ),
}
_REFERENCE = re.compile(r"\b(?:naquel[ae]|aquel[ae]|outr[ao]|de antes|que falei)\b")
_GENERIC_HUNT = re.compile(
    r"(?:(?:bora|vamos) (?:cacar|pra hunt)(?:[!, .]+me gui[ae](?: ate la)?)?"
    r"|me (?:lev[ae]|gui[ae]) (?:pra cacar|para cacar|numa hunt))"
)
_NAMED_HUNT = re.compile(
    r"(?:(?:me )?(?:lev[ae]|gui[ae]) (?:n[oa]s?|a[oa]s?|pra|para|ate) (?:cacar )?|"
    r"(?:vamos|bora) cacar )"
    r"(?P<target>[\w -]+?)(?:, nao (?:n[oa]s?|a[oa]s?) (?P<exclude>[\w -]+))?"
)


def _fold(text: str) -> str:
    normalized = unicodedata.normalize("NFD", text.casefold())
    return " ".join(
        "".join(c for c in normalized if not unicodedata.combining(c)).split()
    )


def _matches(hunt: Candidate, target: str) -> bool:
    # The native formatter lists route name followed by up to three targets.
    # A truncated description cannot establish a complete target name.
    description = hunt.description.removeprefix("Guide a prudent party hunt: ")
    name, _, metadata = description.partition(" (")
    if _fold(name) == target:
        return True
    if not metadata.endswith(")"):
        return False
    targets = metadata[:-1].partition(", targets: ")[2]
    return any(
        target in (word, word + "s") for word in _fold(targets).split(", ") if word
    )


def _propose(matches: list[Candidate], reply: str) -> DialogueRoute:
    if not matches:
        return DialogueRoute("converse", reply="Essa opção não está disponível agora.")
    if len(matches) > 1:
        return DialogueRoute("clarify", reply="Qual das opções você quer seguir?")
    return DialogueRoute("act", candidate_id=matches[0].id, reply=reply)


async def route_dialogue(
    bot: Provider,
    observation: Observation,
    text: str,
    authorized: bool,
    history: list[dict[str, Any]] | None = None,
) -> DialogueRoute | None:
    """Return local proposals or delegate unsupported language to the existing router.

    A local converse reply is a no-op explanation. No probability is invented.
    The caller still validates authority and fresh candidates before dispatch.
    """
    if not authorized or any(planning_signals(text)):
        return None
    command = _fold(text).rstrip("!. ")
    command = re.sub(r"^por favor,? |,? por favor$", "", command)
    command = re.sub(r"^nao planej(?:a|e)(?: nada)? agora, (?:so|apenas) ", "", command)
    command = command.removesuffix(", bora").removesuffix(" agora")
    for action, (pattern, reply) in _ORDERS.items():
        if re.fullmatch(pattern, command):
            return _propose(
                [a for a in observation.actions if a.action == action], reply
            )

    hunts = [a for a in observation.actions if a.action == "hunt"]
    if "?" in command or re.search(
        r"\b(?:se|quando|amanha|depois|mais tarde|nunca)\b", command
    ):
        return DialogueRoute("converse")
    if _REFERENCE.search(command) and len(hunts) > 1:
        return DialogueRoute("clarify", reply="Qual é o nome da rota que você quer?")
    if _GENERIC_HUNT.fullmatch(command):
        return _propose(hunts, "Vou guiar a caçada. Pode me seguir.")
    match = _NAMED_HUNT.fullmatch(command)
    if match:
        target, exclude = match.groups()
        choices = [
            a
            for a in hunts
            if _matches(a, target) and not (exclude and _matches(a, exclude))
        ]
        if not choices:
            return DialogueRoute(
                "converse", reply="Não encontrei uma rota disponível para esse destino."
            )
        return _propose(choices, "Vou guiar a caçada até lá. Pode me seguir.")
    if re.search(r"\b(?:nao|nem|sem)\b", command):
        return DialogueRoute("converse")
    return await bot.route_dialogue(observation, text, authorized, history)
