"""Opt-in dialogue and local reports for the experimental Brain comparison."""

import json
import re
from dataclasses import replace
from typing import Any

from . import prompts, provider
from .intent_routing import planning_signals
from .protocol import Observation, Outcome

_STYLE = (
    " Speak naturally to a teammate. Do not mention IDs, tools, prompts or internal "
    "objectives. Answer the question directly. Include units: mana and health are "
    "percentages (use %). A running objective is still pending. Membership or PARTY "
    "state does not establish arrival. For a past trip, report both measured gains "
    "and failed steps from the observed episode. supply_delta is the net change in "
    "potions, not the current count or proof of a purchase. If return_route_unavailable, "
    "say the return failed, even with a positive balance."
)
_PLAYER = (
    " When asked for a plan, recommend a specific eligible option and compare "
    "the requested constraints now. Do not travel on advice alone. If a requested "
    "target is missing, don't substitute another hunt. If several destinations "
    "fit a vague reference, ask which one and choose continue."
)


class _Dialogue(provider.Provider):
    """Reuse the direct provider's tool contract without changing its shared state."""

    def __init__(
        self, bot: provider.Provider, effort: str, limit: int, instructions: str
    ) -> None:
        self.bot = bot
        self.effort = effort
        self.limit = limit
        self.instructions = instructions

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
        state = context["state"]["bot"]
        for key in ("health", "mana"):
            state[key + "_percent"] = state.pop(key)
        return await self.bot._request(
            endpoint,
            {
                **body,
                "instructions": body["instructions"] + self.instructions,
                "input": json.dumps(context, ensure_ascii=False),
                "reasoning": {"effort": self.effort},
                "max_output_tokens": self.limit,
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
    internal = isinstance(
        text, (prompts.OperatorMessage, prompts.PlanStep, prompts.SoloStrategy)
    )
    instructions = _STYLE
    if not authorized:
        instructions += " Explicitly decline unauthorized orders. Only the registered leader can issue them."
    elif not internal:
        instructions += _PLAYER
    if authorized and deep:
        effort, limit = (
            ("max", 4096)
            if re.search(r"\beffort\s+max\b", text.casefold())
            else ("high", 2048)
        )
    elif authorized and (internal or planning_signals(text)[1]):
        effort, limit = "low", 768
    else:
        effort, limit = "none", 384
    adapter = _Dialogue(bot, effort, limit, instructions)
    proposal = await adapter.converse(observation, text, authorized, memory, deep)
    return replace(proposal, effort=effort)


def reflect(candidate: str, outcome: Outcome) -> str:
    """Report server facts without forwarding unknown reason codes to the player."""
    status, reason, metrics = outcome.status, outcome.reason, outcome.metrics
    if status in {"accepted", "running"}:
        return "A ação está em andamento, ainda sem confirmação de conclusão."
    result = {
        "completed": "A ação foi concluída.",
        "rejected": "A ação foi recusada.",
        "failed": "A ação falhou.",
        "expired": "O prazo da ação terminou.",
        "cancelled": "A ação foi cancelada.",
    }[status]
    if candidate == "retreat" and status == "completed":
        if reason != "temple_reached" or metrics.get("retreat_arrived") != 1:
            return "O recuo terminou sem confirmação da posição final."
        zone = " em zona de proteção" if metrics.get("retreat_protected") == 1 else ""
        return f"Cheguei perto do templo{zone}."
    if candidate == "resupply":
        if status == "completed":
            if reason == "supplies_bought_and_party_rejoined":
                result = "Concluí a compra e voltei ao grupo."
            elif reason == "supplies_bought":
                result = "Concluí a compra em modo solo."
        elif reason == "return_route_unavailable":
            result = "Não consegui voltar ao grupo porque a rota estava indisponível."
        elif reason == "purchase_incomplete_or_insufficient_funds":
            result = "A compra ficou incompleta ou o saldo foi insuficiente."
        if "supply_delta" in metrics:
            result += f" Saldo de poções: {metrics['supply_delta']:+g}."
    if (
        candidate.startswith("target:")
        and status == "completed"
        and reason == "preference_applied"
    ):
        return "A preferência de alvo foi aplicada."
    if candidate.startswith("hunt:"):
        if status == "cancelled" and reason == "authority_changed":
            result = "A caçada foi interrompida por mudança de autoridade."
        gains = []
        if "xp_delta" in metrics:
            gains.append(f"{metrics['xp_delta']:+g} XP")
        if "defeats_delta" in metrics:
            count = metrics["defeats_delta"]
            gains.append(f"{count:g} derrota" + ("" if count == 1 else "s"))
        if gains:
            result += " Variação registrada: " + " e ".join(gains) + "."
    return result
