"""Exercise both worker CLIs with private Unix datagrams and the fake provider."""

import json
import socket
import sqlite3
import subprocess
import sys
import tempfile
import time
from contextlib import closing, contextmanager
from pathlib import Path

from benchmark import HERE
from parity import match, packet

from canary_brain.protocol import Observation, intent_for

PYTHON = [sys.executable, "-B", "-m", "canary_brain.cli"]
RUST = [str(HERE / "target/release/canary-brain")]
HELLO = {"version": 1, "type": "hello", "world": "lab"}
HEARTBEAT = dict(HELLO, type="heartbeat")
TRAVEL_HEARTBEAT = dict(HEARTBEAT, travel_v1=True)
LIMIT = 32768


@contextmanager
def serve(command, root):
    """A fresh fake game socket on each boot prevents stale replies crossing boots."""
    endpoint = root / "worker.sock"
    with socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM) as server:
        server.bind(str(root / "server.sock"))
        server.settimeout(3)
        process = subprocess.Popen(
            [*command, "serve", "--config", str(root / "worker.json")],
            cwd=root,
            env={"PYTHONPATH": str(HERE.parent / "src"), "HOME": str(root)},
            stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
        )
        try:
            deadline = time.monotonic() + 15
            while not endpoint.is_socket():
                if process.poll() is not None or time.monotonic() > deadline:
                    raise AssertionError(f"{command}: worker socket unavailable")
                time.sleep(0.02)
            yield server
            assert process.poll() is None, "worker exited prematurely"
        finally:
            process.terminate()
            try:
                process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()
                raise
            (root / "server.sock").unlink()
        assert process.returncode == 0, (command, process.returncode)
        assert not endpoint.exists(), "worker socket not removed on SIGTERM"


def send(server, frame, size=0):
    endpoint = Path(server.getsockname()).with_name("worker.sock")
    payload = json.dumps(frame).encode()
    assert not size or len(payload) <= size
    server.sendto(payload.ljust(size), str(endpoint))


def receive(server, kind):
    deadline = time.monotonic() + 4
    while time.monotonic() < deadline:
        payload, sender = server.recvfrom(LIMIT + 1)
        assert len(payload) <= LIMIT and sender == str(
            Path(server.getsockname()).with_name("worker.sock")
        )
        frame = json.loads(payload)
        if frame["type"] == "heartbeat":
            assert frame == HEARTBEAT or (
                frame == TRAVEL_HEARTBEAT and frame["travel_v1"] is True
            ), frame
            if kind != "heartbeat":
                continue
        assert frame["type"] == kind, (kind, frame)
        return frame
    raise AssertionError(f"missing {kind}")


def observation(bot, candidate):
    data = packet(0, bot)
    data.update(mode="active", captured_ms=time.monotonic_ns() // 1_000_000)
    data["actions"] = [
        offer for offer in data["actions"] if offer["id"] in {"continue", candidate}
    ]
    if bot == 7:
        data.update(
            autonomous=False,
            lease="lab:7:0",
            party={"leader_id": 9, "members": [9, 7]},
            messages=[
                {
                    "id": "order",
                    "channel": "brain",
                    "player_id": 9,
                    "text": "Fique aqui.",
                }
            ],
        )
    return data


def intent(server, data, candidate):
    actual = receive(server, "intent")
    expected = intent_for(
        Observation.model_validate(data), candidate, actual["action_id"]
    )
    assert actual == expected.model_dump(), actual
    return actual


def outcome(proposal):
    return {
        "version": 1,
        "type": "outcome",
        "world": "lab",
        "action_id": proposal["action_id"],
        "bot_id": proposal["bot_id"],
        "status": "completed",
        "reason": "ok",
        "metrics": {"progress": 1, "elapsed_seconds": 60, "defeats_delta": 2},
    }


def data_rows(root, *kinds):
    state = root / "state.db"
    placeholders = ", ".join("?" for _ in kinds)
    with closing(sqlite3.connect(f"{state.as_uri()}?mode=ro", uri=True)) as db:
        assert not db.execute("SELECT count(*) FROM requests").fetchone()[0]
        return {
            (kind, key): json.loads(data)
            for kind, key, data in db.execute(
                f"SELECT kind,key,data FROM records WHERE kind IN ({placeholders})",
                kinds,
            )
        }


def snapshot(root, proposals):
    """Compare closed v1 episodes and learned state independently of wall time."""
    rows = data_rows(root, "episode", "recent", "policy", "pending")
    assert not any(kind == "pending" for kind, _ in rows)
    assert sum(kind == "episode" for kind, _ in rows) == len(proposals)
    episodes = {}
    for proposal in proposals:
        data = rows["episode", proposal["action_id"]]
        assert data["bot"] == proposal["bot_id"] and data["world"] == "lab"
        assert data["candidate"] == proposal["candidate_id"]
        assert data["terminal"] and data["status"] == "completed"
        episodes[data["candidate"]] = {
            "context": data["context"],
            "reward": data.get("reward"),
        }
    assert rows["recent", "8"]["actions"] == ["hunt:1"]
    context = episodes["hunt:1"]["context"]
    policy = rows["policy", f"8:{context}"]
    assert policy["version"] == "bandit-v1"
    actions = policy["actions"]
    assert list(actions) == ["hunt:1"]
    stat = actions["hunt:1"]
    assert stat["count"] == 1 and stat["mean"] == episodes["hunt:1"]["reward"] > 0
    return episodes


def check(command):
    expected = TRAVEL_HEARTBEAT if command == RUST else HEARTBEAT
    with tempfile.TemporaryDirectory(prefix="worker-") as folder:
        root = Path(folder)
        config = {
            "provider": "fake",
            "mode": "active",
            "socket_directory": folder,
            "state_file": str(root / "state.db"),
            "bots": [7],
            "awake_autonomy": True,
        }
        (root / "worker.json").write_text(json.dumps(config))
        with serve(command, root) as server:
            # Truncating the oversized hello at 32 KiB leaves valid JSON.
            # Accepting it would emit a heartbeat for the wrong world.
            send(server, dict(HELLO, world="oversize"), LIMIT + 1)
            send(server, HELLO, LIMIT)
            assert receive(server, "heartbeat") == expected
            busy = observation(10, "hunt:2")
            busy["bot"]["objective_running"] = True
            send(server, busy)
            awake = observation(8, "hunt:1")
            send(server, awake)
            hunt = intent(server, awake, "hunt:1")
            pending = data_rows(root, "pending")["pending", hunt["action_id"]]
            assert pending["status"] == "proposed" and pending["intent"] == hunt
            completed = outcome(hunt)
            # Only a receipt from the configured peer may suppress retries.
            with socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM) as other:
                other.bind(str(root / "other.sock"))
                other.settimeout(3)
                send(other, completed)
            assert receive(server, "intent") == hunt
            send(server, dict(completed, status="accepted", metrics={}))
            send(server, completed)
            send(server, completed)
            assert receive(server, "heartbeat") == expected
        first = snapshot(root, [hunt])
        with serve(command, root) as server:
            send(server, HELLO)
            assert receive(server, "heartbeat") == expected
            send(server, completed)
            order = observation(7, "hold")
            send(server, order)
            reply = receive(server, "reply")
            assert reply["message_id"] == "order" and reply["text"]
            hold = intent(server, order, "hold")
            assert hold["action_id"] != hunt["action_id"]
            send(server, outcome(hold))
            assert receive(server, "heartbeat") == expected
        final = snapshot(root, [hunt, hold])
        assert final["hunt:1"] == first["hunt:1"]
        return {"reply": reply, "episodes": final}


if __name__ == "__main__":
    reference = check(PYTHON)
    match(check(RUST), reference, "worker")
    print("Worker parity passed (private datagrams, fake provider, two boots).")
