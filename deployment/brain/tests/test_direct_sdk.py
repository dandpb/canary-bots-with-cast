"""Offline pilot: identical observations, real SDK serialization, no external traffic."""

import json
from contextlib import AsyncExitStack

import httpx2
import pytest
from test_decision2 import answers, packet

from canary_brain.analytics import Analytics
from canary_brain.decision2 import ALIAS, GOOGLE_MODEL
from canary_brain.llm.router import build_routes
from canary_brain.protocol import Observation
from canary_brain.provider import LUNA_PRICES, MODEL
from canary_brain.runtime import Configuration, read_credential
from canary_brain.store import BudgetExceeded, Store


def config(folder, proxy=False):
    credentials = folder / "keys.env"
    credentials.write_text(
        "LITELLM_API_KEY=offline\n"
        if proxy
        else "OPENAI_API_KEY=sk-offline\nGEMINI_API_KEY=offline\n"
    )
    credentials.chmod(0o600)
    fields = {
        "bots": [65001],
        "socket_directory": folder,
        "state_file": folder / "state.db",
        "credential_file": credentials,
        "decision2": {"mode": "active"},
    }
    if proxy:
        fields.update(
            provider="litellm",
            gateway={
                "alias": "canary-openai",
                "effective_model": MODEL,
                "deployment_id": "luna",
                "provider": "openai",
                "decision_api": "decisions",
                "version": "1.108.0",
                "prices": LUNA_PRICES,
                "decisions_output_nanousd": 0,
                "configuration_sha256": "a" * 64,
            },
        )
        fields["decision2"]["configuration_sha256"] = "b" * 64
    return Configuration(**fields)


def routes(cfg, store, stack):
    return build_routes(
        cfg, store, None, stack, read_credential, fast_slots=1, planning_slots=1
    )


def google_response():
    return {
        "usage": {"total_input_tokens": 20, "total_cached_tokens": 1},
        "answers": {
            **{
                key: {"type": "noul", "noul": prob, "confidence": 0.9}
                for key, prob in (("plan", 0.1), ("sequence", 0.1), ("actionable", 0.9))
            },
            "action": {
                "type": "choice",
                "choice": "follow",
                "confidence": 0.9,
                "probabilities": {"hold": 0.04, "follow": 0.9, "resupply": 0.06},
            },
        },
    }


@pytest.mark.parametrize("proxy", [False, True], ids=["sdk", "litellm"])
async def test_replay_same_orders_and_decisions(tmp_path, monkeypatch, proxy):
    cfg = config(tmp_path, proxy)
    store = Store(cfg.state_file)
    calls = []
    monkeypatch.setenv("CANARY_GRANT_DIR", str(tmp_path / "grants"))

    async def send(self, request, **kwargs):
        body = json.loads(request.content)
        calls.append((request.url.host, body))
        assert store.budget()["reserved"] > 0
        if request.url.host == "generativelanguage.googleapis.com":
            return httpx2.Response(200, request=request, json=google_response())
        command = body["model"] == ALIAS
        data = (
            answers()
            if command
            else {
                "answers": [{"name": "action", "type": "choice", "choice": "resupply"}]
            }
        )
        data.update(model=body["model"], usage={"input_tokens": 20 if command else 10})
        return httpx2.Response(
            200,
            request=request,
            json=data,
            headers={
                "x-litellm-model-id": ALIAS if command else "luna",
            },
        )

    monkeypatch.setattr(httpx2.AsyncClient, "send", send)
    obs = Observation.model_validate(packet())
    async with AsyncExitStack() as stack:
        primary, orders = routes(cfg, store, stack)
        assert await primary.decide(obs) == "resupply"
        route = await orders.classifier.classify(obs, obs.messages[0])
        assert route.candidate_id == "follow"
    assert len(calls) == 2
    assert "PRIVATE" not in json.dumps(calls[1])
    assert [host for host, _ in calls] == (
        ["litellm", "litellm-decisions"]
        if proxy
        else ["api.openai.com", "generativelanguage.googleapis.com"]
    )
    if not proxy:
        body = calls[1][1]
        assert body["model"] == GOOGLE_MODEL
        assert set(json.loads(body["input"])) == {"message", "offered"}
        assert body["questions"]["actionable"]["type"] == "noul"
        assert set(body["questions"]["action"]["criteria"]) == {
            "hold",
            "follow",
            "resupply",
        }
    assert store.budget()["spent"] == 3000 and not store.budget()["reserved"]
    usage = Analytics(store.path).overview()["usage"]
    suffix = "LiteLLM" if proxy else "SDK"
    assert {row["route"] for row in usage["models"]} == {
        f"{m} · {suffix}" for m in (MODEL, GOOGLE_MODEL)
    }
    assert usage["totals"]["input_tokens"] == 30
    assert usage["totals"]["attempts"] == 2
    assert usage["totals"]["avg_latency_ms"] is not None
    assert not list(tmp_path.rglob("*.grant"))


@pytest.mark.parametrize("failure", ["missing_usage", "wrong_model", "busy", "budget"])
async def test_google_failures(tmp_path, monkeypatch, failure):
    cfg = config(tmp_path)
    store = Store(cfg.state_file, cap=1 if failure == "budget" else 1000000000)
    calls = []

    async def send(self, request, **kwargs):
        calls.append(request.url.host)
        data = google_response()
        if failure == "missing_usage":
            del data["usage"]
        if failure == "wrong_model":
            data["model"] = "unexpected"
        return httpx2.Response(
            503 if failure == "busy" else 200, request=request, json=data
        )

    monkeypatch.setattr(httpx2.AsyncClient, "send", send)
    obs = Observation.model_validate(packet())
    async with AsyncExitStack() as stack:
        _, orders = routes(cfg, store, stack)
        if failure == "budget":
            with pytest.raises(BudgetExceeded):
                await orders.consult(obs, obs.messages[0])
            assert not calls
            return
        assert await orders.consult(obs, obs.messages[0]) is None
    assert calls == ["generativelanguage.googleapis.com"]
    assert (store.budget()["reserved"] > 0) == (failure != "wrong_model")
    assert store.budget()["spent"] == (2000 if failure == "wrong_model" else 0)
    row = Analytics(store.path).overview()["usage"]["models"][0]
    assert row["recorded_errors"] == 1


async def test_no_implicit_proxy_fallback(tmp_path):
    cfg = config(tmp_path)
    cfg.credential_file.write_text(
        "OPENAI_API_KEY=sk-offline\nLITELLM_API_KEY=offline\n"
    )
    async with AsyncExitStack() as stack:
        with pytest.raises(ValueError, match="configured key"):
            routes(cfg, Store(cfg.state_file), stack)
    for proxy in [False, True]:
        fields = config(tmp_path, proxy).model_dump()
        fields["decision2"]["configuration_sha256"] = None if proxy else "a" * 64
        with pytest.raises(ValueError, match="Decision 2"):
            Configuration(**fields)


@pytest.mark.parametrize("fault", ["low_confidence", "extra", "unknown", "plan"])
async def test_google_ambiguous_orders_never_move(tmp_path, monkeypatch, fault):
    cfg = config(tmp_path)
    store = Store(cfg.state_file)
    data = google_response()
    answers = data["answers"]
    if fault == "low_confidence":
        answers["action"]["confidence"] = 0.3
    elif fault == "extra":
        answers["unrequested"] = {"type": "other"}
    elif fault == "unknown":
        answers["action"]["choice"] = "teleport"
    else:
        answers["plan"]["noul"] = 0.8

    async def send(self, request, **kwargs):
        return httpx2.Response(200, request=request, json=data)

    monkeypatch.setattr(httpx2.AsyncClient, "send", send)
    obs = Observation.model_validate(packet())
    async with AsyncExitStack() as stack:
        _, orders = routes(cfg, store, stack)
        assert await orders.consult(obs, obs.messages[0]) is None
    assert store.budget()["spent"] == 2000
