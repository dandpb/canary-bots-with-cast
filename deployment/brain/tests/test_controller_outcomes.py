"""Exercise native results, policy updates and billable requests independently."""

import asyncio
from types import SimpleNamespace

import pytest
from test_final_admission import HuntModel, admissions, hunt_observation, receipt
from test_protocol import observation
from test_provider import APIResult
from test_recording import recorder

from canary_brain.controller import Controller
from canary_brain.provider import Provider
from canary_brain.store import Store, month_now


async def tracked_hunt(tmp_path):
    store, sent = Store(tmp_path / "state.db"), []
    worker = Controller(
        store, HuntModel(), sent.append, "active", learning=True, exploration=0
    )
    await worker.handle(hunt_observation())
    await worker.drain()
    [intent] = [item for item in sent if item["type"] == "intent"]
    assert intent["candidate_id"] == "hunt:1"
    store.put(
        "plan",
        "7",
        {
            "id": "hunt-plan",
            "action_id": intent["action_id"],
            "outcomes": [],
            "remaining": 1,
            "failures": 0,
            "phase": "waiting",
        },
    )
    worker.supervisor.state(7).update(
        world=intent["world"], action_id=intent["action_id"], phase="waiting_action"
    )
    worker.supervisor.save(7)
    return worker, intent


@pytest.mark.parametrize(
    "status,metrics,mode,reward",
    [
        (
            "completed",
            {"progress": 1, "elapsed_seconds": 60, "defeats_delta": 1},
            "existing",
            0.95,
        ),
        ("completed", {"progress": 1, "elapsed_seconds": 60}, "existing", None),
        ("failed", {}, "existing", 0.1),
        ("failed", {"deaths": 1}, "existing", 0.0),
        ("rejected", {"deaths": 1}, "existing", None),
        ("expired", {}, "existing", None),
        ("cancelled", {}, "existing", None),
        (
            "completed",
            {"progress": 1, "elapsed_seconds": 60, "defeats_delta": 1},
            "frozen",
            None,
        ),
    ],
)
async def test_terminal_receipt_separates_game_result_and_policy_after_restart(
    tmp_path, status, metrics, mode, reward
):
    worker, intent = await tracked_hunt(tmp_path)
    await worker.close()
    store = Store(worker.store.path)
    restarted = Controller(
        store, HuntModel(), lambda _: None, "active", memory_mode=mode
    )
    packet = receipt(intent, status) | {"metrics": metrics}
    await restarted.handle(packet)
    await restarted.handle(packet)
    await restarted.handle(receipt(intent, "running"))
    episode = store.get("episode", intent["action_id"])
    assert episode["status"] == status and episode["terminal"]
    assert not store.records("pending")
    if reward is None:
        assert "reward" not in episode and not store.records("policy")
    else:
        assert episode["reward"] == pytest.approx(reward)
        action = restarted.policy.statistics(7, episode["context"])["hunt:1"]
        assert action["count"] == 1 and action["mean"] == pytest.approx(reward)
    if status == "completed" and mode != "frozen":
        assert store.get("recent", "7")["actions"] == ["hunt:1"]
    else:
        assert not store.records("recent")
    interrupted = status in {"cancelled", "expired", "rejected"}
    assert bool(store.records("activity_recent")) is not interrupted
    plan = (
        store.get("plan_history", "hunt-plan")
        if interrupted
        else store.get("plan", "7")
    )
    assert plan["phase"] == ("paused" if interrupted else "ready")
    assert [step["status"] for step in plan["outcomes"]] == [status]
    assert plan["failures"] == int(status == "failed")
    assert store.get("supervision", "7")["phase"] == (
        "idle" if status == "completed" else "failed"
    )
    await restarted.close()


async def test_unmatched_or_in_progress_receipts_cannot_finish_the_plan_or_train(
    tmp_path,
):
    worker, intent = await tracked_hunt(tmp_path)
    store = worker.store
    action = intent["action_id"]
    before = store.get("episode", action)
    for mismatch in ({"world": "elsewhere"}, {"bot_id": 8}, {"action_id": "unknown"}):
        await worker.handle(receipt(intent, "failed") | mismatch)
    assert store.get("episode", action) == before
    assert store.get("supervision", "7")["phase"] == "waiting_action"
    assert not store.records("recent")
    for status in ("accepted", "running", "running"):
        await worker.handle(receipt(intent, status) | {"metrics": {"deaths": 1}})
        assert not store.get("episode", action)["terminal"]
        assert store.get("pending", action)["status"] == status
        assert store.get("recent", "7")["actions"] == ["hunt:1"]
        assert not store.records("policy")
        assert not store.get("plan", "7")["outcomes"]
    await worker.close()


@pytest.mark.parametrize("mode", ["existing", "frozen"])
async def test_hold_can_trigger_reflection_once_without_training(tmp_path, mode):
    calls = []

    class Model(HuntModel):
        async def reflect(self, tool_call, result):
            calls.append((tool_call["id"], result["action_id"]))
            return "The bot held its position."

    store = Store(tmp_path / "state.db")
    intent = {"bot_id": 7, "world": "world-a", "action_id": "hold-1"}
    store.put(
        "episode",
        "hold-1",
        {
            "bot": 7,
            "world": "world-a",
            "candidate": "hold",
            "context": "party",
            "terminal": False,
            "tool_call": {"id": "call-1"},
        },
    )
    packet = receipt(intent, "completed") | {
        "metrics": {"progress": 1, "elapsed_seconds": 20}
    }
    for _ in range(2):
        worker = Controller(
            Store(store.path), Model(), lambda _: None, "active", memory_mode=mode
        )
        await worker.handle(packet)
        await worker.drain()
        await worker.close()
    episode = store.get("episode", "hold-1")
    assert episode["terminal"] and episode["status"] == "completed"
    assert "reward" not in episode and not store.records("policy")
    assert calls == ([] if mode == "frozen" else [("call-1", "hold-1")])
    assert len(store.records("reflection")) == len(calls)


async def test_episode_write_failure_rolls_back_recency_and_policy(
    tmp_path, monkeypatch
):
    worker, intent = await tracked_hunt(tmp_path)
    store = worker.store
    packet = receipt(intent, "completed") | {
        "metrics": {"progress": 1, "elapsed_seconds": 60, "defeats_delta": 1}
    }
    put = store.put

    def fail_episode(kind, key, data):
        if kind == "episode" and data["terminal"]:
            assert store.records("recent") and store.records("policy")
            raise RuntimeError("interrupted episode write")
        put(kind, key, data)

    with monkeypatch.context() as patch:
        patch.setattr(store, "put", fail_episode)
        with pytest.raises(RuntimeError, match="interrupted episode write"):
            await worker.handle(packet)
    restored = Store(store.path)
    assert not restored.records("policy") and not restored.records("recent")
    assert not restored.get("episode", intent["action_id"])["terminal"]
    assert restored.get("pending", intent["action_id"])
    assert restored.get("plan", "7")["outcomes"] == []
    assert restored.get("supervision", "7")["phase"] == "waiting_action"
    await worker.handle(packet)
    assert len(restored.get("plan", "7")["outcomes"]) == 1
    assert restored.get("recent", "7")["actions"] == ["hunt:1"]
    await worker.close()


@pytest.mark.parametrize("separate_ledger", [False, True])
@pytest.mark.parametrize("veto", [False, True])
async def test_paid_decision_survives_veto_receipt_replay_and_restart(
    tmp_path, separate_ledger, veto
):
    state = Store(tmp_path / "state.db")
    ledger = Store(tmp_path / "budget.db") if separate_ledger else state
    ledger.reserve("unresolved", 77, month_now(), "decisions")
    started, release = asyncio.Event(), asyncio.Event()
    calls, sent = [], []

    async def create(**body):
        calls.append(body)
        started.set()
        await release.wait()
        return APIResult()

    provider = Provider(
        ledger, SimpleNamespace(decisions=SimpleNamespace(create=create))
    )
    journal = recorder(tmp_path)
    worker = Controller(state, provider, sent.append, "active", recorder=journal)
    try:
        snapshot = observation() | {"mode": "active"}
        await worker.handle(snapshot)
        await asyncio.wait_for(started.wait(), 2)
        assert ledger.budget()["reserved"] > 77
        if veto:
            await worker.handle(
                snapshot | {"sequence": 11, "actions": snapshot["actions"][:1]}
            )
        release.set()
        await worker.drain()
        [decision] = admissions(journal)
        if veto:
            assert (decision["status"], decision["reason"]) == (
                "vetoed",
                "candidate_no_longer_eligible",
            )
            assert not [p for p in sent if p["type"] == "intent"]
            assert not state.records("episode") and not state.records("pending")
        else:
            [intent] = [p for p in sent if p["type"] == "intent"]
            result = receipt(intent, "completed") | {
                "metrics": {"progress": 1, "elapsed_seconds": 20}
            }
            await worker.handle(result)
    finally:
        release.set()
        await worker.close()
        journal.close()

    reopened = Controller(Store(state.path), provider, sent.append, "active")
    if veto:
        assert not reopened.store.records("policy")
    else:
        await reopened.handle(result)
        await reopened.handle(result)
        [(_, policy)] = reopened.store.records("policy")
        assert policy["actions"]["resupply"]["count"] == 1
    await reopened.close()
    assert len(calls) == 1
    budget = Store(ledger.path).budget()
    assert budget["spent"] == 10000 and budget["reserved"] == 77
    if separate_ledger:
        assert state.budget()["spent"] == state.budget()["reserved"] == 0
