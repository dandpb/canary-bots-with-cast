"""WSL QA status — no Docker, network, clock delays or live credentials."""

import json
import signal
import socket
import subprocess
from io import BytesIO
from types import SimpleNamespace
from unittest.mock import MagicMock, Mock

import pytest
import qa_status
import qa_tsqp
import smoke

XML = b'<?xml version="1.0"?><tsqp><serverinfo client="15.25"/><players online="100"/></tsqp>'


def fake_socket(monkeypatch, *parts):
    conn = MagicMock()
    conn.__enter__.return_value = conn
    conn.recv.side_effect = parts
    connect = Mock(return_value=conn)
    monkeypatch.setattr(socket, "create_connection", connect)
    return connect, conn


def test_fragmented_xml_without_eof(monkeypatch):
    connect, conn = fake_socket(monkeypatch, XML[:38], XML[38:-4], XML[-4:])
    sample = qa_tsqp.probe(17173)
    assert sample["stage"] == "complete"
    assert sample["online"] == 100
    assert sample["bytes"] == len(XML)
    assert sample["first_byte_ms"] is not None
    assert connect.call_count == 1
    conn.sendall.assert_called_once_with(b"\x06\x00\xff\xffinfo")
    assert conn.recv.call_count == 3


@pytest.mark.parametrize(
    ("parts", "error", "stage"),
    [
        ([b""], "empty", "receive"),
        ([XML[:-1], b""], "truncated", "receive"),
        ([TimeoutError()], "timeout", "receive"),
        ([XML[:5], TimeoutError()], "timeout", "receive"),
        ([ConnectionResetError()], "socket", "receive"),
        ([b"<tsqp><broken></tsqp>"], "invalid_xml", "xml"),
        ([XML.replace(b"15.25", b"15.24")], "unexpected_protocol", "validate"),
        ([XML.replace(b' online="100"', b"")], "invalid_online", "validate"),
        ([XML.replace(b"100", b"-1")], "invalid_online", "validate"),
        ([b"x" * 8192] * 32 + [b"y"], "oversize", "receive"),
    ],
)
def test_classifies_each_miss_without_retry(monkeypatch, parts, error, stage):
    connect, _ = fake_socket(monkeypatch, *parts)
    sample = qa_tsqp.probe(17173)
    assert (sample["stage"], sample["error"], sample["online"]) == (stage, error, None)
    assert sample["bytes"] == sum(len(x) for x in parts if isinstance(x, bytes))
    assert "serverinfo" not in json.dumps(sample)
    assert connect.call_count == 1


@pytest.mark.parametrize("stage", ["connect", "send"])
def test_connection_and_write_failures_are_distinct(monkeypatch, stage):
    connect, conn = fake_socket(monkeypatch)
    if stage == "connect":
        connect.side_effect = TimeoutError()
    else:
        conn.sendall.side_effect = TimeoutError()
    outcome = qa_tsqp.probe(17173)
    assert outcome["stage"] == stage and outcome["error"] == "timeout"
    assert outcome["first_byte_ms"] is None and not outcome["bytes"]


def test_socket_chunks_share_one_deadline(monkeypatch):
    _, conn = fake_socket(monkeypatch)
    now = [0.0]
    monkeypatch.setattr(qa_tsqp, "time", SimpleNamespace(monotonic=lambda: now[0]))

    def late_chunk(_size):
        now[0] += 0.7
        return b"half"

    conn.recv.side_effect = late_chunk
    sample = qa_tsqp.probe(17173)
    assert sample["error"] == "timeout" and sample["first_byte_ms"] == 700.0
    assert conn.settimeout.call_args.args[0] == pytest.approx(0.5)
    assert conn.recv.call_count == 2


def test_measure_keeps_three_consecutive_losses(monkeypatch):
    now = [0.0]

    def sleep(seconds):
        now[0] += seconds

    monkeypatch.setattr(
        qa_tsqp, "time", SimpleNamespace(monotonic=lambda: now[0], sleep=sleep)
    )
    good = {"rtt_ms": 0.5, "stage": "complete", "error": None, "online": 100}
    bad = {"elapsed_ms": 1200, "stage": "receive", "error": "timeout", "online": None}
    probe = Mock(side_effect=[good] * 33 + [bad] * 3 + [good] * 84)
    monkeypatch.setattr(qa_tsqp, "probe", probe)
    monkeypatch.setattr(
        qa_status,
        "identity",
        lambda *_: {"container": "c" * 64, "internal_port": 17173},
    )
    monkeypatch.setattr(
        qa_status,
        "internal",
        lambda _game, port, count, _journal: (list(qa_tsqp.measure(port, count)), None),
    )
    evidence = qa_status.run(None, 120, BytesIO())
    summary = evidence["status_7173"]
    assert (
        not evidence["passed"]
        and summary["successful"] == 117
        and summary["failures"] == 3
    )
    assert summary["rtt_ms"]["n"] == 117 and summary["rtt_ms"]["p99"] == 0.5
    assert probe.call_count == 120
    assert {c.args[0] for c in probe.call_args_list} == {17173}
    assert [s["offset_s"] for s in evidence["samples"] if s["error"]] == [
        49.5,
        51.0,
        52.5,
    ]


def test_competing_smoke_aborts_before_any_request(tmp_path, monkeypatch):
    monkeypatch.setenv("HOME", str(tmp_path))
    check = Mock()
    monkeypatch.setattr(smoke, "check_contract", check)
    with qa_tsqp.exclusive(), pytest.raises(RuntimeError, match="already"):
        smoke.main(["--pilot-ports", "18080", "17171", "17172", "17173"])
    check.assert_not_called()
    with qa_tsqp.exclusive():
        pass


@pytest.mark.parametrize(
    "problem", ["collector_exit", "collector_timeout", "sigterm", "ctrl_c"]
)
def test_partial_collection_preserved_when_collector_exits(
    tmp_path, monkeypatch, problem
):
    game = "c" * 64
    monkeypatch.setattr(
        qa_status, "identity", lambda *_: {"container": game, "internal_port": 7173}
    )
    partial = (
        b'{"sample":1,"stage":"complete","error":null,"rtt_ms":0.6,"online":100}\n'
    )
    path = tmp_path / "run.samples.jsonl"
    previous = signal.getsignal(signal.SIGTERM)

    def collect(args, **options):
        options["stdout"].write(partial)
        assert path.read_bytes() == partial
        if problem == "sigterm":
            signal.getsignal(signal.SIGTERM)(signal.SIGTERM, None)
        if problem == "ctrl_c":
            options["stdout"].write(b'{"sample":2')
            raise KeyboardInterrupt
        if problem == "collector_timeout":
            raise subprocess.TimeoutExpired(args, options["timeout"])
        return SimpleNamespace(returncode=1)

    runner = Mock(side_effect=collect)
    monkeypatch.setattr(qa_status.subprocess, "run", runner)
    with path.open("x+b", buffering=0) as journal:
        evidence = qa_status.run(None, 120, journal)
    assert signal.getsignal(signal.SIGTERM) == previous
    args = runner.call_args.args[0]
    assert args[:4] == ["docker", "exec", "-i", game] and args[-2:] == ["7173", "120"]
    assert evidence["status_7173"]["unattempted"] == 119
    assert evidence["status_7173"]["rtt_ms"]["p99"] is None
    expected = "collector_interrupted" if problem in {"sigterm", "ctrl_c"} else problem
    assert not evidence["passed"] and evidence["issues"] == [expected]
    assert evidence["samples"] == [json.loads(partial)]
    assert path.read_bytes().startswith(partial)


@pytest.mark.parametrize("port", [7173, 17173, 8080])
def test_validate_internal_status_port(monkeypatch, port):
    pilot = Mock(prefix="test-only")
    pilot.ids.return_value = {"game": "c" * 64}
    pilot.check_resources.return_value = ["qa"]
    info = {
        "State": {"Running": True, "StartedAt": "2026-12-12"},
        "Image": "i",
        "RestartCount": 0,
        "NetworkSettings": {"Networks": {"test-only": {"NetworkID": "qa"}}},
        "Config": {"Env": [f"GAME_STATUS_PORT={port}"]},
    }
    monkeypatch.setattr(qa_status, "docker", lambda *_: json.dumps([info]))
    if port == 8080:
        with pytest.raises(ValueError, match="status port"):
            qa_status.identity(pilot)
    else:
        assert qa_status.identity(pilot)["internal_port"] == port


def test_same_samples_cannot_pass_after_game_changes(monkeypatch):
    monkeypatch.setattr(
        qa_status,
        "identity",
        Mock(
            side_effect=[
                {"container": "c" * 64, "internal_port": 7173, "image": "a"},
                {"image": "b"},
            ]
        ),
    )
    monkeypatch.setattr(
        qa_status,
        "internal",
        lambda *_: ([{"stage": "complete", "rtt_ms": 0.8, "error": None}], None),
    )
    result = qa_status.run(None, 1, BytesIO())
    assert not result["passed"] and result["issues"] == ["game_changed"]


def test_cli_preserves_evidence_and_fails_on_a_miss(tmp_path, monkeypatch):
    monkeypatch.setenv("HOME", str(tmp_path))
    pilot = tmp_path / ".local/state/pilot"
    pilot.mkdir(parents=True)
    output = tmp_path / "out.json"
    monkeypatch.setattr(qa_status, "read", Mock())
    monkeypatch.setattr(qa_status, "Pilot", Mock())
    monkeypatch.setattr(
        qa_status,
        "identity",
        lambda *_: {"container": "c" * 64, "internal_port": 17173},
    )

    def simulated(*args, **kwargs):
        kwargs["stdout"].write(b'{"sample":1,"stage":"receive","error":"empty"}\n')
        return SimpleNamespace(returncode=0)

    monkeypatch.setattr(qa_status.subprocess, "run", simulated)
    argv = [
        "--pilot-root",
        str(pilot),
        "--samples",
        "1",
        "--output",
        str(output),
    ]
    assert qa_status.main(argv) == 1
    original = output.read_text()
    assert json.loads(original)["samples"][0]["error"] == "empty"
    assert (
        json.loads((tmp_path / "out.samples.jsonl").read_text())
        == json.loads(original)["samples"][0]
    )
    with pytest.raises(FileExistsError):
        qa_status.main(argv)
    assert output.read_text() == original
