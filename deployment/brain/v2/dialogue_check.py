"""Compare the Rust dialogue router with the Python provider without an SDK client."""

import asyncio
import itertools
import json
import subprocess
from dataclasses import asdict

from benchmark import HERE
from parity import packet

from canary_brain.decision2 import eligible, proposal
from canary_brain.intent_routing import planning_signals
from canary_brain.protocol import Observation
from canary_brain.provider import Provider


class Script:
    decision_timeout = 1.2

    async def _request(self, *args, **kwargs):
        return self.fixture


def response(p, conf, choice):
    return {
        "answers": [
            {"type": "predicate", "name": "plan", "probability": 0.1},
            {"type": "predicate", "name": "sequence", "probability": 0.0},
            {"type": "predicate", "name": "actionable", "probability": p},
            {
                "type": "choice",
                "name": "action",
                "choice": choice,
                "confidence": conf,
                "probabilities": [
                    {
                        "value": name,
                        "probability": conf
                        if name == choice
                        else (1 - (conf or 0)) / 3,
                    }
                    for name in ["follow", "hold", "resupply", "retreat"]
                ],
            },
        ]
    }


async def check():
    script = Script()
    obs = packet(1, 1)
    obs["party"] = {"leader_id": 20, "members": [1, 20]}
    obs["autonomous"] = False
    obs["actions"].append(
        {"id": "follow", "action": "follow", "description": "Siga", "ttl_ms": 3000}
    )
    cases = []
    expected = []
    texts = [
        "Não me siga, espere!",
        "Bora caçar?",
        "Espere aqui.",
        "Me siga quando sair",
        "Pense com calma. Depois me acompanhe",
        "Primeiro compre. Assim que voltar, me siga.",
        "Antes de sair, compre poções.",
        "Reabasteça e depois aguarde aqui.",
        "Faça um roteiro",
        "Não planeje, só siga.",
        "Se puder, siga.",
        "Sem planejar, siga.",
        "Me segue.",
    ]
    inputs = list(
        itertools.product(
            ["Me segue.", "Siga quando acabar."],
            [0.30, 0.31, 0.69, 0.7, 1.0],
            [None, False, 0.49, 0.50, 0.55, 0.69, 0.70, 0.95],
            ["continue", "hunt:1", "follow", "hold", "unknown", "retreat"],
        )
    )
    inputs.extend((text, 0.9, 0.9, "follow") for text in texts)
    for text, p, confidence, choice in inputs:
        obs["messages"] = [
            {"id": "m", "player_id": 20, "channel": "brain", "text": text}
        ]
        script.fixture = response(p, confidence, choice)
        snapshot = Observation.model_validate(obs)
        planning, sequence = planning_signals(text)
        route = await Provider.route_dialogue(script, snapshot, text, True)
        orders = (
            proposal(script.fixture, snapshot)
            if eligible(snapshot.messages[0], snapshot) and not (planning or sequence)
            else None
        )
        if orders and orders.candidate_id not in ("follow", "hold"):
            orders = None
        expected.append(
            {
                "planning": planning,
                "sequence": sequence,
                "standard": asdict(route) if route else None,
                "decision2": asdict(orders) if orders else None,
            }
        )
        cases.append(
            json.dumps(
                {
                    "event": "route",
                    "snapshot": obs,
                    "message_id": "m",
                    "response": script.fixture,
                }
            )
        )
    result = await asyncio.to_thread(
        subprocess.run,
        [HERE / "target/release/brain-replay"],
        input="\n".join(cases) + "\n",
        capture_output=True,
        text=True,
        timeout=20,
        check=True,
    )
    for n, (actual, want) in enumerate(
        zip(result.stdout.splitlines(), expected, strict=True)
    ):
        if json.loads(actual) != want:
            raise AssertionError((n, inputs[n], actual, want))
    print(json.dumps({"routes": len(cases)}))


if __name__ == "__main__":
    asyncio.run(check())
