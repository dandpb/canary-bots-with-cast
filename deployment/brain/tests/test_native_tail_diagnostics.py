"""A late native fence may record its own gap before the supervisor wakes."""

import asyncio

import pytest

from canary_brain import runtime
from canary_brain.recording import (
    Manifest,
    Recorder,
    RecordingConfiguration,
    ReplayReader,
)
from canary_brain.store import Store


@pytest.mark.parametrize(
    "extra, expected",
    [
        (None, "native_transport_unconfirmed"),
        ("storage_limit", "recording_gap"),
        ("native_transport_unconfirmed", "recording_gap"),
        ("close_failed", "recorder_error"),
    ],
)
async def test_late_fence_preserves_only_its_own_gap(
    tmp_path, monkeypatch, extra, expected
):
    config = runtime.Configuration(
        provider="native",
        mode="shadow",
        bots=[7],
        socket_directory=tmp_path,
        state_file=tmp_path / "state.db",
        run_seconds=10,
        benchmark_supervision=True,
        native_source_revision="a" * 40,
        recording={"path": tmp_path / "replay.db", "namespace": "late-fence"},
    )

    class Controller(runtime.Controller):
        def __init__(self, *args, **kwargs):
            super().__init__(*args, **kwargs)
            # Force packet handling to win the deadline race, without sleeping.
            self.native_run.abort("native_transport_unconfirmed")
            self.recorder.flush()

    class Recorder(runtime.Recorder):
        def close(self):
            if extra and extra != "close_failed":
                assert self.emit(7, "gap", {"reason": extra})
            assert super().close()
            return extra != "close_failed"

    monkeypatch.setattr(runtime, "Controller", Controller)
    monkeypatch.setattr(runtime, "Recorder", Recorder)
    await runtime.run(config, asyncio.Event())
    assert Store(config.state_file).get("run_stop", "end")["reason"] == expected
    reader = ReplayReader(config.recording.path)
    run = reader.runs()[0]
    assert run["incomplete"]
    events = list(reader.all_events(run["id"]))
    assert any(
        e["kind"] == "gap" and e["data"]["reason"] == "native_transport_unconfirmed"
        for e in events
    )
    stops = [
        e["data"]["reason"]
        for e in events
        if e["data"].get("phase") == "run_supervisor_stop"
    ]
    assert stops == ["native_transport_unconfirmed", expected]
    assert not any(e["key"] == "supervisor-native-qualified" for e in events)


def test_independent_gap_in_second_manifest_wins(tmp_path):
    config = RecordingConfiguration(path=tmp_path / "replay.db", namespace="pair")
    recorder = Recorder(
        config,
        [Manifest(run_id=f"pair:{bot}", bot_id=bot, lineage="pair") for bot in (7, 8)],
    )
    try:
        controller = runtime.Controller(
            Store(tmp_path / "state.db"),
            runtime.FakeProvider(),
            lambda packet: None,
            roster={7, 8},
            recorder=recorder,
            native_source_revision="a" * 40,
        )
        native = controller.native_run
        native.abort("native_transport_unconfirmed")
        recorder.flush()
        assert (
            runtime.recording_failure(recorder, native)
            == "native_transport_unconfirmed"
        )
        assert recorder.emit(8, "gap", {"reason": "storage_limit"})
        recorder.flush()
        assert runtime.recording_failure(recorder, native) == "recording_gap"
    finally:
        recorder.close()
