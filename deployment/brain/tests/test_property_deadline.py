"""Deadline-classification invariants (F-brain-deadline-classification): a
decision record says TimeoutError only when the outer deadline genuinely
expired; an external cancellation never masquerades as a timeout; a deadline
miss keeps its upper-bound reservation as unsettled liability; and only
genuine deadline misses open the endpoint backoff."""

import asyncio
import contextlib
import random
from types import SimpleNamespace

from test_protocol import observation

from canary_brain.protocol import Observation
from canary_brain.provider import Provider, ProviderBackoff
from canary_brain.store import Store

TIMEOUTS = (0.1, 0.15)
SLEEPS = (0.0, 0.01, 0.02, 0.4, 0.5)


class APIResult:
    def model_dump(self, **kwargs):
        return {
            "model": "gpt-6-luna",
            "answers": [{"type": "choice", "name": "action", "choice": "resupply"}],
            "usage": {"input_tokens": 100, "output_tokens": 0},
        }


def provider_with(path, seconds, timeout):
    events: list[dict] = []

    async def create(**kwargs):
        await asyncio.sleep(seconds)
        return APIResult()

    recorder = SimpleNamespace(
        manifests={}, emit=lambda bot, kind, data, key=None: events.append(data)
    )
    store = Store(path)
    provider = Provider(
        store,
        SimpleNamespace(decisions=SimpleNamespace(create=create)),
        decision_timeout=timeout,
        recorder=recorder,
    )
    return store, provider


async def test_property_recorded_failure_class_matches_the_true_cause(tmp_path):
    exercised = {"timeout": 0, "settled": 0}
    for seed in range(8):
        rng = random.Random(seed)
        timeout = rng.choice(TIMEOUTS)
        sleep = rng.choice(SLEEPS)
        store, provider = provider_with(tmp_path / f"state-{seed}.db", sleep, timeout)
        raised = ""
        try:
            await provider.decide(Observation.model_validate(observation()))
        except (TimeoutError, asyncio.CancelledError) as error:
            raised = type(error).__name__
        deadline_missed = sleep > timeout
        expected = "TimeoutError" if deadline_missed else ""
        if raised != expected:
            assert False, (
                f"raised {raised!r} != true cause {expected!r} "
                f"[seed={seed}, sleep={sleep}, timeout={timeout}]"
            )
        rows = store.records("request", 10)
        if deadline_missed:
            exercised["timeout"] += 1
            if len(rows) != 1:
                assert False, (
                    f"a missed attempt must record exactly one ledger row, "
                    f"got {len(rows)} [seed={seed}]"
                )
            row = rows[0][1]
            if (
                row.get("error") != "TimeoutError"
                or row.get("unsettled") is not True
                or row.get("deadline_ms") != round(timeout * 1000)
            ):
                assert False, (
                    f"deadline miss was not recorded as a genuine unsettled "
                    f"timeout: {row} [seed={seed}]"
                )
            budget = store.budget()
            if budget["reserved"] <= 0 or budget["spent"] != 0:
                assert False, (
                    f"a deadline miss must keep the reservation unsettled: "
                    f"{budget} [seed={seed}]"
                )
        elif raised == "":
            exercised["settled"] += 1
            if store.budget()["spent"] <= 0:
                assert False, (
                    f"a timely, valid answer must settle its actual spend [seed={seed}]"
                )
    assert sum(exercised.values()) >= 6, (
        f"classification property did not exercise both causes: {exercised}"
    )


async def test_property_external_cancellation_never_masquerades_as_a_timeout(
    tmp_path,
):
    cases = [(0.5, 0.02, 5.0), (0.5, 0.4, 5.0), (0.3, 0.1, 2.0)]
    for index, (sleep, cancel_after, timeout) in enumerate(cases):
        store, provider = provider_with(tmp_path / f"cancel-{index}.db", sleep, timeout)
        task = asyncio.create_task(
            provider.decide(Observation.model_validate(observation()))
        )
        await asyncio.sleep(cancel_after)
        task.cancel()
        raised = ""
        try:
            await task
        except asyncio.CancelledError:
            raised = "CancelledError"
        except TimeoutError:
            raised = "TimeoutError"
        if raised != "CancelledError":
            assert False, (
                f"an external cancel surfaced as {raised or 'success'} [case={index}]"
            )
        [(_, row)] = store.records("request", 10)
        if row.get("error") != "CancelledError" or row.get("unsettled") is not True:
            assert False, f"external cancel misrecorded: {row} [case={index}]"
        if store.budget()["reserved"] <= 0:
            assert False, f"cancelled attempt lost its liability [case={index}]"


async def test_property_only_genuine_deadline_misses_open_the_backoff(tmp_path):
    for index, (timeout, sleep) in enumerate(((0.15, 0.5), (0.15, 0.02))):
        _store, provider = provider_with(
            tmp_path / f"backoff-{index}.db", sleep, timeout
        )
        with contextlib.suppress(Exception):
            await provider.decide(Observation.model_validate(observation()))
        outcomes: list[str] = []
        try:
            await provider.decide(Observation.model_validate(observation()))
        except ProviderBackoff:
            outcomes.append("backoff")
        except Exception as error:  # noqa: BLE001 - record any other failure shape
            outcomes.append(type(error).__name__)
        immediate_backoff = "backoff" in outcomes
        expected_backoff = sleep > timeout
        if immediate_backoff != expected_backoff:
            assert False, (
                f"backoff open={immediate_backoff} but the deadline miss was "
                f"{expected_backoff} [sleep={sleep}, timeout={timeout}]"
            )
