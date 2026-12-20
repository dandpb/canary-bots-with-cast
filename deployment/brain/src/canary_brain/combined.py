"""Opt-in worker policy. Only the underlying provider owns network and budget."""

from dataclasses import dataclass
from typing import Any

from . import combined_actions, combined_dialogue, combined_router
from .protocol import Observation
from .provider import DialogueRoute, Proposal, Provider


@dataclass(frozen=True)
class CombinedPolicy:
    # Composition keeps fallback calls on the original OpenAI or gateway transport.
    provider: Provider

    async def decide(
        self, observation: Observation, memory: dict[str, Any] | None = None
    ) -> str:
        return await combined_actions.decide(self.provider, observation, memory or {})

    async def route_dialogue(
        self,
        observation: Observation,
        text: str,
        authorized: bool,
        history: list[dict[str, Any]] | None = None,
    ) -> DialogueRoute | None:
        return await combined_router.route_dialogue(
            self.provider, observation, text, authorized, history
        )

    async def converse(
        self,
        observation: Observation,
        text: str,
        authorized: bool,
        memory: list[dict[str, Any]] | None = None,
        deep: bool = False,
    ) -> Proposal:
        return await combined_dialogue.converse(
            self.provider, observation, text, authorized, memory, deep
        )

    # No reflect method. The controller already includes format_factual_outcome
    # with each observed episode. A second copy is not a model hypothesis.
