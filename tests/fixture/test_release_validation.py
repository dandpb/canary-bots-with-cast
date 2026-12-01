import importlib
import json
from pathlib import Path

import pytest


@pytest.fixture
def release_tools(monkeypatch):
    directory = Path(__file__).resolve().parents[2] / "deployment/release-validation"
    monkeypatch.syspath_prepend(str(directory))
    return importlib.import_module("manifest"), importlib.import_module("validate_stack")


def test_source_contract_matches_the_deployment_profiles(release_tools):
    manifest, _ = release_tools
    data = manifest.compatibility()
    assert data["protocol"] == 1525
    assert data["schema"]["db_version"] >= 59
    assert data["schema"]["bot_schema_version"] >= 3
    assert data["profiles"]["bots-compose"]["default_bots"] == 10


def test_player_ping_is_taken_from_the_observation_window(release_tools, tmp_path):
    _, validation = release_tools
    trace = tmp_path / "cli-p1.ndjson"
    events = [
        {"ts": 0, "k": "stat", "ping": 99},
        {"ts": 12, "k": "stat", "ping": -1},
        {"ts": 15, "k": "stat", "ping": 20},
        {"ts": 20, "k": "stat", "ping": 30},
        {"ts": 30, "k": "game_end"},
    ]
    trace.write_text("".join(json.dumps(event) + "\n" for event in events), encoding="utf-8")
    assert validation.player_latency(trace, 10, 20) == {
        "samples": 2, "p50_ms": 25, "p95_ms": 30, "max_ms": 30,
    }
    with pytest.raises(RuntimeError, match="game_end"):
        validation.player_latency(trace, 10, 30)
    with pytest.raises(RuntimeError, match="No in-game ping samples"):
        validation.player_latency(trace, 10, 14)


def test_shutdown_save_preserves_fractional_milliseconds(release_tools):
    _, validation = release_tools
    log = "Server saved 1 players in 10 milliseconds\nServer saved 10 players in 778.245 milliseconds"
    assert validation.last_player_save(log) == {"saved_players": 10, "player_save_ms": 778.245}
    with pytest.raises(AssertionError, match="did not finish saving"):
        validation.last_player_save(log + "\nSHUTDOWN_SAVE_FAILED")


def test_player_presence_follows_the_latest_game_event(release_tools, monkeypatch):
    _, validation = release_tools
    log = ["canary | [info] Another Rook Noob 1 has logged in. (Protocol: 1525)"]
    stack = object.__new__(validation.Stack)
    monkeypatch.setattr(stack, "server_log", lambda: "\n".join(log))

    assert not stack.online_player()
    log.append("canary | [info] Rook Noob 1 has logged in. (Protocol: 1525, Profile: current)")
    assert stack.online_player()
    log.append("canary | [info] Rook Noob 1 has logged out")
    assert not stack.online_player()


def test_restart_waits_for_another_complete_bot_batch(release_tools, monkeypatch):
    _, validation = release_tools
    stack = object.__new__(validation.Stack)
    stack.population = 500
    marker = "[BOT_BATCH] completed 500/500; loaded=500"
    prior_log = f"{marker}\nServer saved 500 players"
    logs = iter([f"Different compose prefix {prior_log}\nLoaded bot 60/500", f"{prior_log}\n{marker}"])
    monkeypatch.setattr(stack, "server_log", lambda: next(logs))

    class BatchReady(Exception):
        pass

    def check_wait(label, ready, timeout):
        assert not ready(), "An old completion marker cannot prove the restart is ready"
        assert ready()
        raise BatchReady

    monkeypatch.setattr(validation, "wait_for", check_wait)
    with pytest.raises(BatchReady):
        stack.ready(prior_log)


def test_manifest_refuses_to_pair_mismatched_binaries(release_tools, tmp_path, monkeypatch):
    manifest, _ = release_tools
    map_path = tmp_path / "otservbr.otbm"
    map_path.write_bytes(b"test map")
    monkeypatch.setattr(manifest, "compatibility", lambda: {"map": {"sha256": manifest.digest(map_path)}})
    revision = manifest.subprocess.check_output(
        ["git", "rev-parse", "HEAD"], cwd=manifest.ROOT,
    ).strip()
    abi_tag = b"a" * 64
    engine = tmp_path / "libbot_engine.so"
    engine.write_bytes(revision + b" BOTENGINE_ABI_TAG=" + abi_tag)
    server = tmp_path / "canary"
    server.write_bytes(b"invalid tag")
    with pytest.raises(ValueError, match="different ABI tags"):
        manifest.build_manifest(tmp_path, map_path)
    server.write_bytes(abi_tag)
    result = manifest.build_manifest(tmp_path, map_path)
    assert result["canary_revision"] == revision.decode()
    assert result["artifacts"]["abi_tag"] == abi_tag.decode()
