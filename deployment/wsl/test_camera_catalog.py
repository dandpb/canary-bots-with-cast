"""Offline contract checks for the camera catalog and release smoke test."""

import json
import os
import shutil
import subprocess
from io import BytesIO
from pathlib import Path
from unittest.mock import MagicMock, Mock

import pytest
import smoke


def test_compose_shares_only_the_camera_volume_between_game_and_web():
    if not shutil.which("docker"):
        pytest.skip("Docker Compose CLI unavailable")
    # 'config' resolves the candidate file without starting or inspecting services.
    rendered = subprocess.check_output(
        [
            "docker",
            "compose",
            "--env-file",
            os.devnull,
            "-f",
            str(Path(__file__).with_name("compose.yaml")),
            "--profile",
            "ai",
            "config",
            "--format",
            "json",
        ],
        env={
            "PATH": os.environ["PATH"],
            "HOME": os.environ.get("HOME", ""),
            "MARIADB_PASSWORD": "qa-only",
            "MARIADB_ROOT_PASSWORD": "qa-only",
        },
        timeout=20,
    )
    config = json.loads(rendered)
    catalog = "/run/canary-public/cameras.json"
    consumers = {}
    for service, settings in config["services"].items():
        for mount in settings.get("volumes", []):
            if mount["source"] == "camera-catalog":
                assert settings["environment"]["CANARY_CAMERA_CATALOG"] == catalog
                assert mount["type"] == "volume"
                assert mount["target"] == "/run/canary-public"
                consumers[service] = mount.get("read_only", False)
    assert consumers == {"game": False, "web": True}
    volume = config["volumes"]["camera-catalog"]
    assert volume["driver"] == "local" and not volume.get("external")
    options = volume["driver_opts"]
    assert options["type"] == options["device"] == "tmpfs"
    assert {"mode=0755", "uid=0", "gid=0"} <= set(options["o"].split(","))


def test_smoke_queries_both_lists_without_connecting_the_viewer(monkeypatch):
    events = []

    def respond(request, timeout):
        data = json.loads(request.data)
        descriptor = data["accountname"]
        assert data == {"type": "login", "accountname": descriptor, "password": ""}
        assert request.full_url == "http://127.0.0.1:18080/login.php"
        events.append(descriptor)
        return BytesIO(json.dumps(viewer_reply(descriptor)).encode())

    monkeypatch.setattr(smoke.time, "sleep", lambda delay: events.append(delay))
    smoke.check_viewers(Mock(open=respond), "http://127.0.0.1:18080", 17172)
    assert events == ["@cast", 1, "@livestream"]


def viewer_reply(descriptor):
    return {
        "session": {"sessionkey": descriptor + "\n"},
        "playdata": {
            "worlds": [
                {
                    "externaladdress" + suffix: "127.0.0.1"
                    for suffix in ("", "protected", "unprotected")
                }
                | {
                    "externalport" + suffix: 17172
                    for suffix in ("", "protected", "unprotected")
                }
            ],
            "characters": [{"name": "Bot"}],
        },
    }


@pytest.mark.parametrize("problem", ["stale", "empty", "session", "address", "port"])
def test_smoke_rejects_invalid_or_misrouted_livestream(monkeypatch, problem):
    reply = viewer_reply("@livestream")
    if problem == "stale":
        reply = {"errorCode": 3, "errorMessage": "unavailable"}
    elif problem == "empty":
        reply["playdata"]["characters"] = []
    elif problem == "session":
        reply["session"]["sessionkey"] = "@cast\n"
    elif problem == "address":
        reply["playdata"]["worlds"][0]["externaladdressprotected"] = "example.org"
    else:
        reply["playdata"]["worlds"][0]["externalportunprotected"] = 7172
    opener = Mock()
    opener.open.side_effect = [
        BytesIO(json.dumps(viewer_reply("@cast")).encode()),
        BytesIO(json.dumps(reply).encode()),
    ]
    monkeypatch.setattr(smoke.time, "sleep", lambda delay: None)
    with pytest.raises(RuntimeError, match="@livestream"):
        smoke.check_viewers(opener, "http://127.0.0.1:18080", 17172)


@pytest.mark.parametrize("port", ["8080", "7171", "7172", "7173", "18080", "65536"])
def test_pilot_rejects_production_duplicate_and_invalid_ports_before_network(port):
    with pytest.raises(SystemExit) as error:
        smoke.ports(["--pilot-ports", "18080", "17171", port, "17173"])
    assert error.value.code == 2


def test_pilot_uses_only_the_declared_ports_and_spaces_native_probes(
    monkeypatch, tmp_path
):
    monkeypatch.setenv("HOME", str(tmp_path))
    web = BytesIO()
    web.status = 200
    opener = Mock()
    opener.open.side_effect = [
        web,
        *(
            BytesIO(body)
            for _ in range(2)
            for body in (
                b'window.WORLDMAP_CFG = {"dataUrl":"/local-markers"};',
                b'{"markers":[1]}',
            )
        ),
        BytesIO(json.dumps(viewer_reply("@cast")).encode()),
        BytesIO(json.dumps(viewer_reply("@livestream")).encode()),
    ]
    monkeypatch.setattr(smoke.urllib.request, "build_opener", lambda *args: opener)
    events = []

    def connect(address, timeout):
        events.append(address)
        connection = MagicMock()
        connection.__enter__.return_value = connection
        connection.recv.side_effect = [
            b'<tsqp><serverinfo client="15.25"/><players online="2"/></tsqp>',
            b"",
        ]
        return connection

    monkeypatch.setattr(smoke.socket, "create_connection", connect)
    monkeypatch.setattr(smoke.time, "sleep", lambda seconds: events.append(seconds))
    smoke.main(["--pilot-ports", "18080", "17171", "17172", "17173"])
    assert events == [
        1,
        1,
        ("127.0.0.1", 17171),
        1,
        ("127.0.0.1", 17172),
        1,
        ("127.0.0.1", 17173),
    ]
    assert all(
        ":18080/" in (request if isinstance(request, str) else request.full_url) + "/"
        for (request,), _ in opener.open.call_args_list
    )
