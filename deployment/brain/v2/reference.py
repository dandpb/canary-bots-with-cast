"""Replay the current Python protocol and awake fallback on cold solo offers."""

import sys

from pydantic import BaseModel

from canary_brain.awake import awake_fallback
from canary_brain.protocol import Intent, Observation, intent_for


class Decision(BaseModel):
    reason: str
    intent: Intent | None = None


class Reference:
    def __init__(self):
        self.world = None
        self.last = {}

    def step(self, line):
        o = Observation.model_validate_json(line)
        if o.mode != "shadow" or not o.autonomous or o.party or o.messages:
            raise ValueError("requires solo shadow offers")
        if self.world is None:
            self.world = o.world
        bot = o.bot.id
        prior = self.last.get(bot)
        if o.world != self.world or (prior and o.lease != prior[0]):
            raise ValueError("new session required")
        if prior and (
            o.sequence <= prior[1]
            or o.objective_generation < prior[2]
            or o.captured_ms < prior[3]
        ):
            return Decision(reason="stale")
        self.last[bot] = (o.lease, o.sequence, o.objective_generation, o.captured_ms)
        if not o.bot.alive or o.bot.objective_running:
            return Decision(reason="unavailable")
        choice = awake_fallback(o, {a.id for a in o.actions})
        if choice is None:
            return Decision(reason="no_offer")
        intent = intent_for(o, choice, f"shadow-{bot}-{o.sequence}")
        return Decision(reason="proposed", intent=intent)


if __name__ == "__main__":
    brain = Reference()
    for line in sys.stdin.buffer:
        print(brain.step(line).model_dump_json(), flush=True)
