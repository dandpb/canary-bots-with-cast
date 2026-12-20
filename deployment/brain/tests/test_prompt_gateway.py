"""Probe Responses settings through the SDK's in-memory transport only."""

import json

import pytest
from test_gateway_reasoning import configuration, sdk
from test_protocol import observation
from test_recording import recorder

from canary_brain.gateway import GatewayProvider
from canary_brain.protocol import Observation
from canary_brain.recording import ReplayReader, attribution
from canary_brain.store import Store


def luna(**options):
    return configuration(**({"effective_model": "gpt-6-luna"} | options))


def test_omitted_tuning_does_not_change_legacy_participant_manifests():
    options = {
        "objective_reasoning_effort",
        "reflection_reasoning_effort",
        "decision_prompt",
    }
    assert not options.intersection(luna().model_dump(mode="json"))
    enabled = luna(
        objective_reasoning_effort="none",
        reflection_reasoning_effort="low",
        decision_prompt="priorities",
    )
    assert options.issubset(enabled.model_dump(mode="json"))


@pytest.mark.parametrize(
    "key", ["objective_reasoning_effort", "reflection_reasoning_effort"]
)
@pytest.mark.parametrize(
    "changes",
    [
        {"provider": "gemini"},
        {"effective_model": "different-model"},
        {"upstream_model": "openai/different-model"},
        {"decision_api": "decisions", "decisions_output_nanousd": 0},
    ],
)
def test_task_efforts_are_limited_to_luna_responses(key, changes):
    with pytest.raises(ValueError, match="Luna Responses"):
        luna(**{key: "none"}, **changes)


@pytest.mark.parametrize(
    "options, deep, expected",
    [
        ({}, False, None),
        ({"reflection_reasoning_effort": "none"}, False, None),
        ({"objective_reasoning_effort": "none"}, False, "none"),
        ({"objective_reasoning_effort": "none", "reasoning": True}, False, "none"),
        ({"objective_reasoning_effort": "low"}, False, "low"),
        ({"objective_reasoning_effort": "none"}, True, "max"),
    ],
)
async def test_sent_settings_match_wire_on_split_route(
    tmp_path, options, deep, expected
):
    recording = recorder(tmp_path)
    store = Store(tmp_path / "offline.db")
    marker = "PRIVATE_PROMPT_FIXTURE"
    try:
        async with sdk({"model": "gpt-6-luna"}) as (client, requests):
            root = GatewayProvider(
                store,
                None,
                gateway=configuration(
                    decision_api="decisions", decisions_output_nanousd=0
                ),
                responses=GatewayProvider(
                    store, client, gateway=luna(**options), recorder=recording
                ),
            )
            with attribution(7, "wire-check"):
                result = await root.converse(
                    Observation.model_validate(observation()), marker, True, deep=deep
                )
    finally:
        recording.close()
    assert result.effort == ("max" if deep else "low")
    assert len(requests) == 1
    assert requests[0].get("reasoning") == ({"effort": expected} if expected else None)
    assert requests[0]["max_output_tokens"] == (4096 if deep else 768)
    events = list(ReplayReader(recording.config.path).all_events("qa:7"))
    finished = next(e["data"] for e in events if e["data"]["phase"] == "finished")
    assert finished["gateway"]["sent_reasoning_effort"] == expected
    assert (
        finished["gateway"]["sent_max_output_tokens"]
        == requests[0]["max_output_tokens"]
    )
    assert marker not in json.dumps(events)
    assert store.budget()["spent"] == 14


async def test_reflection_override_does_not_change_choice_settings(tmp_path):
    store = Store(tmp_path / "offline.db")
    profile = luna(
        decision_reasoning_effort="low",
        reflection_reasoning_effort="none",
        decision_max_output_tokens=1024,
    )
    async with sdk({"model": "gpt-6-luna"}) as (client, choices):
        provider = GatewayProvider(store, client, gateway=profile)
        assert (
            await provider.decide(Observation.model_validate(observation()))
            == "resupply"
        )
    assert choices[0]["reasoning"] == {"effort": "low"}
    assert choices[0]["max_output_tokens"] == 1024
    response = {
        "model": "gpt-6-luna",
        "output": [
            {
                "type": "message",
                "id": "offline-message",
                "role": "assistant",
                "status": "completed",
                "content": [
                    {"type": "output_text", "text": "Concluído.", "annotations": []}
                ],
            }
        ],
    }
    async with sdk(response) as (client, reflections):
        provider = GatewayProvider(store, client, gateway=profile)
        result = await provider.reflect(
            {
                "type": "function_call",
                "call_id": "offline-tool",
                "name": "propose_objective",
                "arguments": '{"candidate_id":"resupply","reply":"Proposta"}',
            },
            {"status": "completed"},
        )
    assert result == "Concluído."
    assert reflections[0]["reasoning"] == {"effort": "none"}
    assert reflections[0]["max_output_tokens"] == 384
    assert store.budget()["spent"] == 28
