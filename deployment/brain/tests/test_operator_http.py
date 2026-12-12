import json
from unittest.mock import Mock

import pytest
from test_monitor_http import request

from canary_brain.operator_http import OperatorServer
from canary_brain.recording import RecordingStore, ReplayReader
from canary_brain.supervision import Supervisor


async def supervision_page(server):
    status, page = await request(server.port, "/")
    assert status == 200
    html = page.decode()
    assert "Supervisão do Grizzle" in html
    assert "Replays e comparação de modelos" in html
    assert not server.supervisor.mock_calls
    return html


async def test_supervision_prefers_its_own_reader_even_with_no_recordings(tmp_path):
    path = tmp_path / "empty.db"
    RecordingStore(path)
    server = OperatorServer(
        Mock(spec=Supervisor), 0, ReplayReader(path), replay_port="8092"
    )
    await server.start()
    try:
        page = await supervision_page(server)
        assert 'href="/replay"' in page
        assert "8092/replay" not in page
        status, data = await request(server.port, "/api/replays")
        assert status == 200 and json.loads(data)["data"] == []
    finally:
        await server.close()


@pytest.mark.parametrize("port", ["8092", "18092"])
async def test_supervision_links_to_configured_loopback_reader(port):
    server = OperatorServer(Mock(spec=Supervisor), 0, replay_port=port)
    await server.start()
    try:
        page = await supervision_page(server)
        assert f'href="http://127.0.0.1:{port}/replay"' in page
        assert 'href="/replay"' not in page
        assert (await request(server.port, "/api/replays"))[0] == 404
    finally:
        await server.close()


def test_port_of_supervision_without_reader_cannot_link_back_to_itself():
    server = OperatorServer(Mock(spec=Supervisor), 8091, replay_port="8091")
    assert b"href=" not in server.replay_link()


@pytest.mark.parametrize(
    "port",
    [
        None,
        "",
        "0",
        "1023",
        "65536",
        "example.org",
        "http://127.0.0.1:8092",
        "8092/path",
        "8092\n",
    ],
)
async def test_missing_or_invalid_destination_is_unavailable(port):
    server = OperatorServer(Mock(spec=Supervisor), 0, replay_port=port)
    await server.start()
    try:
        page = await supervision_page(server)
        assert "/replay" not in page
        assert "indisponível" in page.lower()
    finally:
        await server.close()
