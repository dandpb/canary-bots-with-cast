import asyncio
import json
import time

import pytest

from canary_brain import operator_http
from canary_brain.learning import VERSION
from canary_brain.monitor_cli import arguments, configured_server, local_supervision_url
from canary_brain.store import Store


async def request(port, path, *, method="GET", host=None):
    reader, writer = await asyncio.open_connection("127.0.0.1", port)
    writer.write(
        f"{method} {path} HTTP/1.1\r\nHost: {host or f'localhost:{port}'}\r\n"
        "Content-Length: 0\r\n\r\n".encode()
    )
    await writer.drain()
    response = await reader.read()
    writer.close()
    await writer.wait_closed()
    header, body = response.split(b"\r\n\r\n", 1)
    return int(header.split()[1]), body


async def test_monitor_uses_read_only_routes_and_filters_operator_data(tmp_path):
    store = Store(tmp_path / "state.sqlite3")
    store.put(
        "status",
        "65001",
        {
            "name": "Grizzle",
            "last_observation": time.time(),
            "position": [33000, 32000, 7],
            "potential_secret": "SHOULD_NOT_LEAVE_STORE",
        },
    )
    worker_config = tmp_path / "worker.json"
    worker_config.write_text(
        json.dumps(
            {
                "mode": "active",
                "provider": "litellm",
                "credential_file": "SHOULD_NOT_LEAVE_STORE",
                "gateway": {
                    "provider": "openai",
                    "effective_model": "gpt-6-luna",
                    "decision_api": "decisions",
                    "api_key": "SHOULD_NOT_LEAVE_STORE",
                },
                "monthly_usd": 25,
            }
        )
    )
    game_config = tmp_path / "server.json"
    game_config.write_text('{"awake_autonomy_percent": 10}')
    before = store.path.read_bytes()
    api = configured_server(
        arguments().parse_args(
            [
                "--state",
                str(store.path),
                "--worker-config",
                str(worker_config),
                "--game-config",
                str(game_config),
                "--supervision-url",
                "http://127.0.0.1:8091/",
            ]
        )
    )
    api.port = 0
    await api.start()
    try:
        status, body = await request(api.port, "/api/monitor?window=3600")
        assert status == 200
        result = json.loads(body)["data"]
        assert result["bots"][0]["name"] == "Grizzle"
        assert result["configuration"]["model"] == "gpt-6-luna"
        assert result["configuration"]["awake_autonomy_percent"] == 10
        assert result["usage"]["budget"]["cap"] == 25_000_000_000
        assert result["links"]["supervision"] == "http://127.0.0.1:8091/"
        assert b"SHOULD_NOT_LEAVE_STORE" not in body and b'"token"' not in body
        assert (await request(api.port, "/api/monitor?window=3600&window="))[0] == 400
        status, body = await request(api.port, "/api/monitor/track?bot=brain%3A65001")
        assert status == 200
        assert json.loads(body)["data"]["points"][0]["position"] == [33000, 32000, 7]
        assert (await request(api.port, "/api/monitor/track?bot=oops"))[0] == 400
        assert (await request(api.port, "/api/monitor/casts"))[0] == 404
        assert (await request(api.port, "/api/replays"))[0] == 404
        assert (await request(api.port, "/api/state"))[0] == 404
        assert (await request(api.port, "/api/command", method="POST"))[0] == 405
        assert (await request(api.port, "/api/monitor", host="other.example"))[0] == 403
    finally:
        await api.close()
    assert store.path.read_bytes() == before


async def test_cast_directory_surfaces_upstream_failure_without_secrets(
    tmp_path, monkeypatch
):
    store = Store(tmp_path / "state.sqlite3")
    api = configured_server(
        arguments().parse_args(
            ["--state", str(store.path), "--cast-endpoint", "http://web/login.php"]
        )
    )

    def unavailable(endpoint):
        assert endpoint == "http://web/login.php"
        raise operator_http.CastDirectoryUnavailable()

    monkeypatch.setattr(operator_http, "cast_directory", unavailable)
    api.port = 0
    await api.start()
    try:
        status, body = await request(api.port, "/api/monitor/casts")
        assert status == 503
        assert json.loads(body) == {"error": "Catálogo de cast indisponível."}
    finally:
        await api.close()


async def test_learning_route_forwards_filters_and_rejects_malformed_queries(
    tmp_path, monkeypatch
):
    store = Store(tmp_path / "state.sqlite3")
    api = configured_server(arguments().parse_args(["--state", str(store.path)]))
    calls = []
    view = {
        "summary": {"rewarded": 3},
        "bots": [{"id": 65001}],
        "policy": [{"context": "roam"}],
        "episodes": [{"candidate": "hunt:12"}],
        "trend": [{"rewarded": 3}],
    }

    def learning(_monitor, window_seconds, bot=None):
        calls.append((window_seconds, bot))
        if window_seconds == 0:
            raise ValueError("invalid learning window")
        return view

    monkeypatch.setattr(type(api.monitor), "learning", learning, raising=False)
    api.port = 0
    await api.start()
    try:
        route = "/api/monitor/learning"
        status, body = await request(api.port, f"{route}?window=86400&bot=65001")
        assert status == 200
        assert json.loads(body) == {"data": view}
        assert (await request(api.port, f"{route}?window=3600"))[0] == 200
        for query in (
            "bot=grizzle",
            "bot=1.5",
            "bot=65001&bot=65002",
            "window=one-day",
            "window=86400&window=3600",
            "window=0",
        ):
            assert (await request(api.port, f"{route}?{query}"))[0] == 400
        assert (await request(api.port, route, method="POST"))[0] == 405
    finally:
        await api.close()
    assert calls[:2] == [(86400, 65001), (3600, None)]


async def test_live_route_serves_source_status_without_supervision(
    tmp_path, monkeypatch
):
    store = Store(tmp_path / "state.sqlite3")
    api = configured_server(arguments().parse_args(["--state", str(store.path)]))
    view = {
        "at": 1_800_000_000,
        "sources": [
            {"id": "brain", "state": "current", "last_at": 1_800_000_000},
            {"id": "game", "state": "stale", "last_at": 1_799_999_000},
            {"id": "world_map", "state": "unavailable", "last_at": None},
            {"id": "population", "state": "unavailable", "last_at": None},
        ],
    }
    monkeypatch.setattr(type(api.monitor), "live_status", lambda _monitor: view)
    assert api.supervisor is None
    api.port = 0
    await api.start()
    try:
        route = "/api/monitor/live"
        status, body = await request(api.port, route)
        assert status == 200
        assert json.loads(body) == {"data": view}
        assert (await request(api.port, route, method="POST"))[0] == 405
    finally:
        await api.close()


async def test_learning_lesson_route_serves_selected_policy_without_supervision(
    tmp_path,
):
    store = Store(tmp_path / "state.sqlite3")
    store.put(
        "policy",
        "65001:v1:0:1:2:3:4:5",
        {"version": VERSION, "actions": {"hunt:12": {"count": 3, "mean": 0.75}}},
    )
    api = configured_server(arguments().parse_args(["--state", str(store.path)]))
    assert api.supervisor is None
    api.port = 0
    await api.start()
    try:
        route = "/api/monitor/learning/lesson"
        context = "v1%3A0%3A1%3A2%3A3%3A4%3A5"
        valid = f"{route}?bot=65001&context={context}&action=hunt%3A12"
        status, body = await request(api.port, valid)
        assert status == 200
        payload = json.loads(body)
        assert payload.keys() == {"data"}
        policy = payload["data"]["policy"]
        assert (policy["bot"], policy["context"], policy["action"]) == (
            65001,
            "v1:0:1:2:3:4:5",
            "hunt:12",
        )
        assert (policy["count"], policy["mean"]) == (3, 0.75)
        assert payload["data"]["evidence"] == []

        missing = f"{route}?bot=65001&context={context}&action=hunt%3A99"
        status, body = await request(api.port, missing)
        assert status == 404
        assert "error" in json.loads(body)

        for invalid in (
            f"{route}?bot=grizzle&context={context}&action=hunt%3A12",
            f"{route}?bot=65001&context=roam&action=hunt%3A12",
            f"{route}?bot=65001&context={context}&action=hold",
            f"{route}?bot=65001&context={context}",
            f"{valid}&bot=65002",
            f"{valid}&context={context}",
            f"{valid}&action=resupply",
        ):
            assert (await request(api.port, invalid))[0] == 400
        assert (await request(api.port, valid, method="POST"))[0] == 405
    finally:
        await api.close()


@pytest.mark.parametrize(
    "route",
    [
        "/api/monitor/learning?window=86400",
        "/api/monitor/learning/lesson",
        "/api/monitor/live",
    ],
)
async def test_monitor_subroutes_are_unavailable_without_a_monitor(route):
    api = operator_http.OperatorServer(None, 0)
    await api.start()
    try:
        status, _ = await request(api.port, route)
        assert status == 404
    finally:
        await api.close()


@pytest.mark.parametrize(
    "url",
    [
        "http://example.com:8091/",
        "http://127.0.0.1.evil:8091/",
        "http://evil@localhost:8091/",
        "http://localhost:8091/api/command",
        "javascript:alert(1)",
    ],
)
def test_supervision_links_are_limited_to_loopback(url):
    with pytest.raises(ValueError):
        local_supervision_url(url)
