"""Player dialogue with grounded route comparisons and advisory-only proposals."""

import json
import re
from copy import deepcopy
from typing import Any

from . import prompts, provider, variant_f_dialogue
from .intent_routing import planning_signals
from .protocol import Observation
from .variant_f_actions import _fold
from .variant_g_metrics import Route, routes
from .variant_g_router import validate_hunt

_ADVICE = re.compile(
    r"\b(?:sem (?:iniciar|executar|partir)|nao (?:saia|inicie|parta|execute)|"
    r"so (?:quero |estou |para )?(?:(?:uma?|a) )?(?:comparar|comparando|sugestao|"
    r"recomendacao|ideia|planejar|planejando|analisar|analise|pergunta|conta))\b"
)
_RATE = re.compile(r"\bxp\s*(?:/|por )\s*min(?:uto)?s?\b")
_FACTS = (
    " You are the bot. Use first person for your own actions. For shared results "
    "report measured changes without guessing who earned them. bot.potions is your "
    "current count. objective_defeats covers the running hunt, not a past episode. "
    "Never attribute your health to the leader. A failed return means you did not "
    "return, even when still in the party."
)
_READ_ONLY = (
    " This is a question or advice only. Choose continue. Answer fully, including "
    "requested figures and comparisons, without promising or starting any action."
)


def advisory_only(text: str) -> bool:
    return "?" in text or bool(_ADVICE.search(_fold(text)))


class _PlayerContext(provider.Provider):
    """Narrow the tool before gateway reservation while retaining all route data."""

    def __init__(
        self, bot: provider.Provider, advice: bool, facts: dict[str, Any], deep: bool
    ) -> None:
        self.bot = bot
        self.advice = advice
        self.facts = facts
        self.deep = deep

    async def _request(
        self,
        endpoint: str,
        body: dict[str, Any],
        timeout: float,
        *,
        fast: bool = False,
        tactical: bool = False,
    ) -> dict[str, Any]:
        body = dict(body)
        if not self.deep:
            body["instructions"] += _FACTS
        if self.advice:
            body["instructions"] += _READ_ONLY
            body["tools"] = deepcopy(body["tools"])
            properties = body["tools"][0]["parameters"]["properties"]
            properties["candidate_id"]["enum"] = ["continue"]
        if self.facts:
            context = json.loads(body["input"])
            context["route_measurements"] = self.facts
            body["input"] = json.dumps(context, ensure_ascii=False)
        return await self.bot._request(
            endpoint, body, timeout, fast=fast, tactical=tactical
        )


def _measurements(offers: dict[str, Route], command: str) -> dict[str, Any]:
    facts: dict[str, Any] = {}
    if _RATE.search(command):
        facts["last_xp_per_minute"] = {r.id: r.xp_per_minute for r in offers.values()}
    if re.search(r"\b(?:andares?|andar|pisos?|escadas?)\b", command):
        facts["entry_floors"] = {r.id: r.floor for r in offers.values()}
        if len(offers) == 2:
            a, b = offers.values()
            facts["floor_gap"] = abs(a.floor - b.floor)
    if "ida e volta" in command:
        facts["round_trip_same_path_tiles"] = {
            r.id: 2 * r.distance for r in offers.values()
        }
    if len(offers) == 2 and re.search(
        r"\b(?:economiz\w*|diferenca|mais curt[ao])\b", command
    ):
        near, far = sorted(offers.values(), key=lambda r: r.distance)
        if near.distance < far.distance:
            facts["shorter_route"] = near.id
            facts["tiles_saved"] = far.distance - near.distance
    return facts


def _advisory_fallback(offers: dict[str, Route], command: str) -> str:
    # Never forward a rejected tool call or a reply that promises to execute it.
    if _RATE.search(command):
        rates = [
            (r.xp_per_minute, r.name)
            for r in offers.values()
            if r.xp_per_minute is not None
        ]
        if rates:
            rates.sort(reverse=True)
            measured = ", ".join(f"{name} ({rate:g} XP/min)" for rate, name in rates)
            report = f"Em ordem de rendimento observado: {measured}."
            if len(report) <= 600:
                return report
    return "Não vou iniciar uma ação. Pode esclarecer o que deseja comparar?"


async def converse(
    bot: provider.Provider,
    observation: Observation,
    text: str,
    authorized: bool,
    memory: list[dict[str, Any]] | None = None,
    deep: bool = False,
) -> provider.Proposal:
    if isinstance(
        text, (prompts.PlanStep, prompts.SoloStrategy, prompts.OperatorMessage)
    ):
        return await variant_f_dialogue.converse(
            bot, observation, text, authorized, memory, deep
        )
    command = _fold(text)
    advice = not authorized or advisory_only(text)
    if (
        authorized
        and advice
        and not any(a.id == "continue" for a in observation.actions)
    ):
        raise ValueError("advice requires an offered continue action")
    offers = routes(observation, memory)
    context = _PlayerContext(bot, advice, _measurements(offers, command), deep)
    result = await variant_f_dialogue.converse(
        context, observation, text, authorized, memory, deep
    )
    if result.candidate_id == "continue":
        return result
    if advice:
        return provider.Proposal(
            "continue", _advisory_fallback(offers, command), result.effort
        )
    if result.candidate_id.startswith("hunt:"):
        step = command
        if planning_signals(text)[1]:
            step = re.split(
                r"\b(?:depois|em seguida|na sequencia|antes de)\b", command, maxsplit=1
            )[0]
            step = re.sub(r"\bcacar (?=em |na |no )", "", step)
            if re.search(
                r"\b(?:reabastec\w*|abastec\w*|compr\w*|recu\w*|espere|aguarde|siga|segue)\b",
                step,
            ):
                if not any(a.id == "continue" for a in observation.actions):
                    raise ValueError("out-of-order hunt and continue unavailable")
                return provider.Proposal(
                    "continue", "A caçada deve esperar a primeira etapa.", result.effort
                )
        guard = validate_hunt(observation, step, result.candidate_id)
        if guard:
            if not any(a.id == "continue" for a in observation.actions):
                raise ValueError(
                    "hunt conflicts with order and continue is unavailable"
                )
            return provider.Proposal("continue", guard.reply, result.effort)
    return result
