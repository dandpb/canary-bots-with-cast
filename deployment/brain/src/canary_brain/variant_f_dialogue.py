"""Opt-in F comparison. Keep E's authority, request limits and tool validation."""

import json
import re
from typing import Any

from . import experimental_dialogue, provider
from .protocol import Observation, Outcome

# Match the native route formatter after the level field, never the player's text.
_FLOOR = re.compile(r", dist \d+, (?:same floor|floor (\d+))(?=[,)])")
_COMPARE = (
    " For route advice, compare the requested facts explicitly. Name the routes "
    "and give their distances in casas when relevant. State whether the suggested "
    "route changes floor, the destination floor and direction from route_floors. "
    "Higher z means downstairs. Do not infer safety from distance alone."
)


class _RouteContext(provider.Provider):
    def __init__(self, bot: provider.Provider, floors: dict[str, str]) -> None:
        self.bot = bot
        self.floors = floors

    async def _request(
        self,
        endpoint: str,
        body: dict[str, Any],
        timeout: float,
        *,
        fast: bool = False,
        tactical: bool = False,
    ) -> dict[str, Any]:
        context = json.loads(body["input"])
        context["route_floors"] = self.floors
        return await self.bot._request(
            endpoint,
            {
                **body,
                "instructions": body["instructions"] + _COMPARE,
                "input": json.dumps(context, ensure_ascii=False),
            },
            timeout,
            fast=fast,
            tactical=tactical,
        )


async def converse(
    bot: provider.Provider,
    observation: Observation,
    text: str,
    authorized: bool,
    memory: list[dict[str, Any]] | None = None,
    deep: bool = False,
) -> provider.Proposal:
    if authorized and deep:
        z = observation.bot.position[2]
        floors = {}
        for offer in observation.actions:
            if offer.action == "hunt" and (match := _FLOOR.search(offer.description)):
                dest = int(match[1]) if match[1] else z
                direction = "descer" if dest > z else "subir"
                floors[offer.id] = (
                    f"mesmo andar ({z})"
                    if dest == z
                    else f"{direction} do andar {z} para o {dest}"
                )
        if floors:
            bot = _RouteContext(bot, floors)
    return await experimental_dialogue.converse(
        bot, observation, text, authorized, memory, deep
    )


# Keep free-form or unrecognized server text out of the player channel.
_REASONS = {
    "potion_shop_unavailable": "A loja de poções estava indisponível.",
    "shop_route_unavailable": "Não havia rota disponível até a loja.",
    "floor_route_unavailable": "Não havia rota disponível para mudar de andar.",
    "return_route_unavailable": "A rota de volta estava indisponível.",
    "route_unavailable": "A rota estava indisponível.",
    "hunt_removed": "A caçada deixou de estar disponível.",
    "no_confirmed_combat_progress": "Não houve progresso confirmado em combate.",
    "objective_timeout": "O prazo do objetivo terminou.",
    "authority_changed": "A autorização mudou.",
    "party_left": "O controle pelo grupo terminou.",
    "party_death": "Houve uma morte no grupo.",
    "death": "Morri.",
    "new_objective": "O objetivo mudou.",
    "floor_changed": "O andar mudou.",
    "candidate_no_longer_eligible": "Essa opção deixou de ser elegível.",
    "expired": "A proposta perdeu a validade.",
    "obsolete_generation": "A proposta estava desatualizada.",
    "operator_disabled": "O operador desativou o controle.",
    "controller_reloaded": "O controle foi reiniciado.",
    "worker_unavailable": "O serviço de decisões estava indisponível.",
}


def reflect(candidate: str, outcome: Outcome) -> str:
    """Add the server's reason without dropping partial progress or inventing success."""
    status, reason = outcome.status, outcome.reason
    if status == "completed" and reason == "party_rejoined":
        return "Voltei ao grupo."
    if status == "completed" and reason == "hold_finished":
        return "O período de espera terminou."
    report = experimental_dialogue.reflect(candidate, outcome)
    if status not in {"failed", "rejected", "cancelled", "expired"}:
        return report
    if candidate == "resupply" and reason == "return_route_unavailable":
        return report
    if (
        candidate.startswith("hunt:")
        and status == "cancelled"
        and reason == "authority_changed"
    ):
        return report
    if candidate.startswith("target:") and reason == "candidate_no_longer_eligible":
        return report + " O alvo deixou de ser elegível."
    why = _REASONS.get(reason)
    return f"{report} {why}" if why else report
