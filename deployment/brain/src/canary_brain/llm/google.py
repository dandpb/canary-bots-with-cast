"""Direct Google Decisions transport for the bounded human-order classifier."""

from __future__ import annotations

import json
from contextlib import AsyncExitStack
from typing import Any

from google import genai
from google.genai import types

from .. import tracing
from ..decision2 import GOOGLE_MODEL, GOOGLE_PRICES, OrderClassifier
from ..recording import request_context
from ..store import Store


def google_request(body: dict[str, Any]) -> dict[str, Any]:
    state = body["input"][0]["content"][0]["data"]
    questions: dict[str, Any] = {}
    for item in body["questions"]:
        question: dict[str, Any] = {"instructions": item["instructions"]}
        if item["type"] == "predicate":
            question["type"] = "noul"
        else:
            question["type"] = "choice"
            question["criteria"] = {
                c["value"]: c["description"] for c in item["choices"]
            }
        questions[item["name"]] = question
    return {
        "model": GOOGLE_MODEL,
        "input": json.dumps(state, ensure_ascii=False, allow_nan=False),
        "questions": questions,
    }


def normalize(data: dict[str, Any]) -> dict[str, Any]:
    # Decisions does not guarantee a model echo. The route has one pinned model.
    # Keep an explicit mismatch for Provider's post-settlement identity check.
    usage = data.get("usage") or {}
    output = usage.get("total_output_tokens", 0)
    if type(output) is not int or output < 0:
        raise ValueError("invalid Google output usage")
    answers = []
    received = data.get("answers")
    if not isinstance(received, dict) or set(received) != {
        "plan",
        "sequence",
        "actionable",
        "action",
    }:
        received = {}
    for name, answer in received.items():
        if answer["type"] == "noul":
            answers.append(
                {"type": "predicate", "name": name, "probability": answer["noul"]}
            )
        elif answer["type"] == "choice":
            answers.append(
                {
                    "type": "choice",
                    "name": name,
                    "choice": answer["choice"],
                    "confidence": answer["confidence"],
                    "probabilities": [
                        {"value": key, "probability": value}
                        for key, value in answer["probabilities"].items()
                    ],
                }
            )
    return {
        "model": data.get("model", GOOGLE_MODEL),
        "answers": answers,
        "usage": {
            "input_tokens": usage.get("total_input_tokens"),
            "input_tokens_details": {
                "cached_tokens": usage.get("total_cached_tokens", 0)
            },
            "output_tokens": output,
        },
    }


class GoogleOrders(OrderClassifier):
    @classmethod
    def connect(cls, ledger: Store, key: str, clients: AsyncExitStack) -> GoogleOrders:
        client = genai.Client(
            api_key=key,
            enterprise=False,
            http_options=types.HttpOptions(
                api_version="v1beta",
                base_url="https://generativelanguage.googleapis.com",
                timeout=2000,
                retry_options=types.HttpRetryOptions(attempts=1),
            ),
        )
        clients.callback(client.close)
        clients.push_async_callback(client.aio.aclose)
        return cls(
            ledger, client.aio, model=GOOGLE_MODEL, prices=GOOGLE_PRICES, fast_slots=1
        )

    async def _request(
        self,
        endpoint: str,
        body: dict[str, Any],
        timeout: float,
        *,
        fast: bool = False,
        tactical: bool = False,
    ) -> dict[str, Any]:
        if endpoint != "decisions":
            raise ValueError("Google orders only accept Decisions")
        # Price the converted payload before dispatch, using the shared ledger.
        return await super()._request(
            endpoint, google_request(body), timeout, fast=fast, tactical=tactical
        )

    async def _transmit(
        self, endpoint: str, body: dict[str, Any], *, reservation_id: str
    ) -> dict[str, Any]:
        with tracing.capture(
            "Google decisions", "LLM", {"model": GOOGLE_MODEL}, request_context.get()[0]
        ) as trace:
            raw = await self.client.decisions.with_raw_response.create(**body)
            result = normalize(await raw.json())
            trace.output({"usage": result["usage"]})
            return result
