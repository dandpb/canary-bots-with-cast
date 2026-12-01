"""Decision-to-receipt behavior through the worker's real packet entry point."""

import asyncio
import time
from copy import deepcopy
from types import SimpleNamespace

import pytest
from test_protocol import observation
from test_recording import recorder
from test_supervision import console

from canary_brain.controller import Controller
from canary_brain.protocol import Observation, intent_for
from canary_brain.provider import Proposal
from canary_brain.recording import ReplayReader
from canary_brain.store import Store
from canary_brain.testing import FakeProvider


def hunt_observation():
    packet = observation() | {"mode": "active"}
    packet["actions"].extend(
        {"id": route, "action": "hunt", "description": route, "ttl_ms": 5000}
        for route in ("hunt:1", "hunt:2")
    )
    return packet


def receipt(intent, status, reason="native_receipt"):
    return {
        "type": "outcome",
        "version": 1,
        "world": intent["world"],
        "bot_id": intent["bot_id"],
        "action_id": intent["action_id"],
        "status": status,
        "reason": reason,
        "metrics": {},
    }


@pytest.fixture
def journal(tmp_path):
    recording = recorder(tmp_path)
    try:
        yield recording
    finally:
        recording.close()


def admissions(journal):
    journal.flush()
    return [
        row["data"]
        for row in ReplayReader(journal.config.path).all_events("qa:7")
        if row["kind"] == "decision" and row["data"]["phase"] == "admission"
    ]


class HuntModel(FakeProvider):
    async def decide(self, snapshot, memory):
        return "hunt:1"


class DelayedHunt(HuntModel):
    def __init__(self):
        self.started = asyncio.Event()
        self.resume = asyncio.Event()

    async def decide(self, snapshot, memory):
        self.started.set()
        await self.resume.wait()
        return await super().decide(snapshot, memory)


@pytest.mark.parametrize("change", ["removed", "stale"])
async def test_operator_chat_records_one_veto_when_the_snapshot_expires(
    tmp_path, monkeypatch, journal, change
):
    started, resume = asyncio.Event(), asyncio.Event()

    class OperatorModel(FakeProvider):
        async def converse(self, *args, **kwargs):
            started.set()
            await resume.wait()
            return Proposal("hunt:2", "Posso tentar outra rota.", "low")

    worker, _, sent, clock = console(tmp_path, monkeypatch)
    worker.recorder = journal
    worker.model = OperatorModel()
    task = asyncio.create_task(worker.supervisor.chat(7, "Mude a caça", True))
    await asyncio.wait_for(started.wait(), 2)
    if change == "removed":
        worker.latest.pop(7)
    else:
        clock[0] += 60
    resume.set()
    with pytest.raises(ValueError):
        await task
    [decision] = admissions(journal)
    assert decision["source"] == "operator_chat" and decision["candidate"] == "hunt:2"
    assert (decision["status"], decision["reason"]) == (
        "vetoed",
        "operator_context_changed",
    )
    assert not sent and not worker.store.records("pending")


@pytest.mark.parametrize("change", ["hunt_withdrawn", "retreat_started"])
async def test_policy_substitution_rechecks_the_final_candidate(
    tmp_path, journal, change
):
    model, sent = DelayedHunt(), []
    store = Store(tmp_path / "state.db")
    worker = Controller(
        store,
        model,
        sent.append,
        "active",
        learning=True,
        exploration=0,
        recorder=journal,
    )
    packet = hunt_observation()
    context = worker.context(Observation.model_validate(packet))
    for _ in range(3):
        worker.policy.learn(7, context, "hunt:2", 1.0)
    await worker.handle(packet)
    await asyncio.wait_for(model.started.wait(), 2)
    latest = deepcopy(packet)
    latest["sequence"] += 1
    latest["captured_ms"] += 20
    if change == "hunt_withdrawn":
        latest["actions"] = [a for a in latest["actions"] if a["id"] != "hunt:2"]
    else:
        latest["bot"].update(objective="retreat", objective_running=True)
    await worker.handle(latest)
    model.resume.set()
    await worker.drain()

    assert not [p for p in sent if p["type"] == "intent"]
    assert not store.records("episode") and not store.records("pending")
    assert store.get("recent", "7") is None
    [decision] = admissions(journal)
    assert decision["status"] == "vetoed"
    assert decision["reason"] == "candidate_no_longer_eligible"
    assert decision["candidate"] == "hunt:2" and decision["source"] == "policy"
    assert decision["observation_sequence"] == 10 and decision["latest_sequence"] == 11


@pytest.mark.parametrize("shorter_offer", [False, True])
async def test_deadline_expires_during_model_call(
    tmp_path, journal, monkeypatch, shorter_offer
):
    clock = [100.0]
    monkeypatch.setattr(
        "canary_brain.controller.time",
        SimpleNamespace(monotonic=lambda: clock[0], time=time.time),
    )
    model, sent = DelayedHunt(), []
    store = Store(tmp_path / "state.db")
    worker = Controller(store, model, sent.append, "active", recorder=journal)
    packet = hunt_observation()
    await worker.handle(packet)
    await asyncio.wait_for(model.started.wait(), 2)
    if shorter_offer:
        packet.update(sequence=11, captured_ms=1050)
        next(a for a in packet["actions"] if a["id"] == "hunt:1")["ttl_ms"] = 100
        await worker.handle(packet)
        clock[0] += 0.2
    else:
        clock[0] += 6  # The original offer lasts five seconds.
    model.resume.set()
    await worker.drain()
    assert not [p for p in sent if p["type"] == "intent"]
    assert not store.records("pending")
    [decision] = admissions(journal)
    assert (decision["status"], decision["reason"]) == ("vetoed", "expired")


@pytest.mark.parametrize(
    "change,reason",
    [
        ("leader", "authority_changed"),
        ("floor", "floor_changed"),
        ("generation", "obsolete_generation"),
        ("pending", "pending_limit"),
    ],
)
async def test_latest_authority_and_capacity_gate_the_model_result(
    tmp_path, journal, change, reason
):
    store, sent, model = Store(tmp_path / "state.db"), [], DelayedHunt()
    worker = Controller(store, model, sent.append, "active", recorder=journal)
    packet = hunt_observation()
    await worker.handle(packet)
    await asyncio.wait_for(model.started.wait(), 2)
    if change == "pending":
        snapshot = Observation.model_validate(packet)
        for index in range(24):
            intent = intent_for(snapshot, "resupply", f"existing-{index}")
            store.put(
                "pending",
                intent.action_id,
                {
                    "intent": intent.model_dump(),
                    "status": "proposed",
                    "attempts": 1,
                    "at": time.monotonic(),
                },
            )
    else:
        packet.update(sequence=11, captured_ms=1010)
        if change == "leader":
            packet["party"] = {"leader_id": 10, "members": [10, 7]}
        elif change == "floor":
            packet["bot"]["position"][2] += 1
        else:
            packet["objective_generation"] += 1
        await worker.handle(packet)
    model.resume.set()
    await worker.drain()
    assert not [p for p in sent if p["type"] == "intent"]
    [decision] = admissions(journal)
    assert (decision["status"], decision["reason"]) == ("vetoed", reason)
    assert not store.records("episode")


async def test_continue_records_a_decision_without_an_action(tmp_path, journal):
    store, sent = Store(tmp_path / "state.db"), []
    worker = Controller(store, FakeProvider(), sent.append, "active", recorder=journal)
    await worker.handle(hunt_observation())
    await worker.drain()
    [decision] = admissions(journal)
    assert decision["status"] == "continue" and "action_id" not in decision
    assert not [p for p in sent if p["type"] == "intent"]
    assert not store.records("pending") and not store.records("episode")


@pytest.mark.parametrize("terminal", ["completed", "rejected"])
async def test_only_matching_native_execution_credits_the_hunt(tmp_path, terminal):
    store, sent = Store(tmp_path / "state.db"), []
    worker = Controller(
        store, HuntModel(), sent.append, "active", learning=True, exploration=0
    )
    await worker.handle(hunt_observation())
    await worker.drain()
    [intent] = [p for p in sent if p["type"] == "intent"]
    for mismatch in (
        {"world": "previous-world"},
        {"bot_id": 8},
        {"action_id": "other-action"},
    ):
        await worker.handle(receipt(intent, "completed") | mismatch)
    assert store.get("recent", "7") is None
    await worker.handle(receipt(intent, terminal))
    await worker.handle(receipt(intent, terminal))
    history = store.get("recent", "7")
    if terminal == "completed":
        assert history["actions"] == ["hunt:1"]
    else:
        assert history is None


@pytest.mark.parametrize(
    "worker_mode,game_mode", [("shadow", "active"), ("active", "shadow")]
)
async def test_shadow_proposal_never_updates_policy_recency(
    tmp_path, journal, worker_mode, game_mode
):
    store, sent = Store(tmp_path / "state.db"), []
    worker = Controller(
        store,
        HuntModel(),
        sent.append,
        worker_mode,
        learning=True,
        exploration=0,
        recorder=journal,
    )
    await worker.handle(hunt_observation() | {"mode": game_mode})
    await worker.drain()
    assert not [p for p in sent if p["type"] == "intent"]
    assert not store.records("pending")
    assert store.get("recent", "7") is None
    [decision] = admissions(journal)
    assert decision["status"] == "shadow" and decision["candidate"] == "hunt:1"
    assert store.get("episode", decision["action_id"])["terminal"]


async def test_disconnected_send_and_duplicate_receipts_across_restart(
    tmp_path, journal, monkeypatch
):
    path = tmp_path / "state.db"
    clock = [1.0]
    monkeypatch.setattr(
        "canary_brain.controller.time",
        SimpleNamespace(monotonic=lambda: clock[0], time=time.time),
    )
    attempted = []

    def disconnected(packet):
        if packet["type"] == "intent":
            attempted.append(packet)
            raise ConnectionRefusedError("offline fixture")

    first = Controller(
        Store(path),
        HuntModel(),
        disconnected,
        "active",
        learning=True,
        exploration=0,
        recorder=journal,
    )
    await first.handle(hunt_observation())
    await first.drain()
    [intent] = attempted
    action_id = intent["action_id"]
    assert first.store.get("pending", action_id)["intent"] == intent
    assert first.store.get("recent", "7") is None
    [decision] = admissions(journal)
    assert (decision["status"], decision["action_id"]) == (
        "persisted_for_send",
        action_id,
    )
    await first.close()

    sent = []
    restored = Controller(
        Store(path), HuntModel(), sent.append, "active", learning=True
    )
    await restored.handle({"type": "hello", "version": 1, "world": intent["world"]})
    clock[0] += 1
    restored.reconcile()
    assert [p for p in sent if p["type"] == "intent"] == [intent]
    await restored.handle(receipt(intent, "accepted"))
    history = restored.store.get("recent", "7")
    assert history["actions"] == ["hunt:1"]
    await restored.close()

    restarted = Controller(
        Store(path), HuntModel(), sent.append, "active", learning=True
    )
    for status in ("accepted", "running", "completed", "completed"):
        await restarted.handle(receipt(intent, status))
    assert restarted.store.get("recent", "7") == history
    assert restarted.store.get("episode", action_id)["status"] == "completed"
    assert restarted.store.get("pending", action_id) is None


@pytest.mark.parametrize(
    "next_candidate,expected_phase,expected_reason",
    [
        ("hold", "vetoed", "candidate_no_longer_eligible"),
        ("continue", "needs_clarification", "no_next_step"),
        ("hold", "paused", "shadow_mode"),
    ],
)
async def test_replan_preserves_reason_after_failed_purchase(
    tmp_path, next_candidate, expected_phase, expected_reason
):
    class Planner(FakeProvider):
        calls = 0

        async def converse(self, *args, **kwargs):
            self.calls += 1
            if self.calls == 1:
                return Proposal("resupply", "Vou tentar comprar poções.", "low")
            started.set()
            await resume.wait()
            return Proposal(next_candidate, "Preciso de orientação.", "low")

    started, resume = asyncio.Event(), asyncio.Event()
    model, sent = Planner(), []
    store = Store(tmp_path / "state.db")
    worker = Controller(store, model, sent.append, "active")
    packet = observation() | {"mode": "active"}
    packet["actions"].append(
        {"id": "hold", "action": "hold", "description": "Wait", "ttl_ms": 5000}
    )
    packet["messages"] = [
        {"id": "order", "player_id": 9, "text": "Reabasteça e depois aguarde aqui."}
    ]
    await worker.handle(packet)
    await worker.drain()
    [purchase] = [p for p in sent if p["type"] == "intent"]
    await worker.handle(receipt(purchase, "failed", "insufficient_funds"))
    packet.update(messages=[], sequence=11, captured_ms=1050)
    await worker.handle(packet)
    await asyncio.wait_for(started.wait(), 2)
    if expected_phase == "vetoed":
        packet.update(sequence=12, captured_ms=1100)
        packet["actions"] = [a for a in packet["actions"] if a["id"] != "hold"]
        await worker.handle(packet)
    elif expected_phase == "paused":
        packet.update(sequence=12, captured_ms=1100, mode="shadow")
        await worker.handle(packet)
    resume.set()
    await worker.drain()

    assert [p for p in sent if p["type"] == "intent"] == [purchase]
    saved = store.get("plan_history", "order")
    assert store.get("plan", "7") is None
    assert (saved["phase"], saved["reason"]) == (expected_phase, expected_reason)
    assert saved["outcomes"][-1]["reason"] == "insufficient_funds"
    assert model.calls == 2


async def test_plan_step_limit_keeps_only_the_matched_completion_as_evidence(tmp_path):
    store, sent = Store(tmp_path / "state.db"), []
    worker = Controller(store, FakeProvider(), sent.append, "active")
    packet = observation() | {"mode": "active"}
    packet["messages"] = [
        {"id": "bounded", "player_id": 9, "text": "Reabasteça e depois aguarde."}
    ]
    await worker.handle(packet)
    await worker.drain()
    [first] = [p for p in sent if p["type"] == "intent"]
    packet["messages"] = []
    previous = first
    for sequence in (11, 12):
        await worker.handle(receipt(previous, "completed"))
        packet.update(sequence=sequence, captured_ms=sequence * 100)
        await worker.handle(packet)
        await worker.drain()
        current = store.get("plan", "7")
        previous = next(p for p in sent if p.get("action_id") == current["action_id"])
    assert current["remaining"] == 0
    await worker.handle(receipt(previous, "completed") | {"action_id": "unrelated"})
    await worker.handle(receipt(previous, "accepted"))
    assert store.get("plan_history", "bounded") is None
    assert store.get("plan", "7")["phase"] == "waiting"
    confirmed = receipt(previous, "completed", "supplies_bought")
    await worker.handle(confirmed)
    archived = store.get("plan_history", "bounded")
    assert archived["phase"] == "step_limit"
    assert archived["last_confirmed_step"] == confirmed
    assert len(archived["outcomes"]) == 3
