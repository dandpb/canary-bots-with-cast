import json
from http.server import BaseHTTPRequestHandler, HTTPServer
from threading import Thread

import pytest

from canary_brain.monitor_media import (
    CastDirectoryUnavailable,
    cast_directory,
    validate_cast_endpoint,
)


@pytest.mark.parametrize(
    "endpoint",
    [
        "file:///login.php",
        "http://web.example/login.php",
        "http://manager:password@web/login.php",
        "http://web/admin.php",
        "http://web/login.php?debug=1",
        "http://web:99999/login.php",
    ],
)
def test_cast_endpoint_only_accepts_local_login(endpoint):
    with pytest.raises(ValueError):
        validate_cast_endpoint(endpoint)


@pytest.fixture
def myaac():
    requests = []
    options = {
        "status": 200,
        "body": {
            "session": {"sessionkey": "private login material"},
            "playdata": {
                "worlds": [{"name": "Canary", "externaladdress": "private-address"}],
                "characters": [
                    {"name": "Grizzle", "level": 127, "vocation": "Elite Knight"},
                    {"name": "World Guardian", "level": False, "vocation": {}},
                    {"name": "Invalid\nname", "level": 1},
                ],
            },
        },
    }

    class Handler(BaseHTTPRequestHandler):
        def do_POST(self):
            body = self.rfile.read(int(self.headers["Content-Length"]))
            requests.append((self.path, json.loads(body)))
            self.send_response(options["status"])
            if options["status"] == 302:
                self.send_header("Location", "/redirected")
            self.end_headers()
            self.wfile.write(json.dumps(options["body"]).encode())

        def do_GET(self):
            requests.append((self.path, None))
            self.send_response(200)
            self.end_headers()

        def log_message(self, *_):
            pass

    with HTTPServer(("127.0.0.1", 0), Handler) as server:
        thread = Thread(target=server.serve_forever, kwargs={"poll_interval": 0.05})
        thread.start()
        try:
            yield f"http://127.0.0.1:{server.server_port}/login.php", options, requests
        finally:
            server.shutdown()
            thread.join(timeout=2)


def test_cast_projection_uses_public_account_and_preserves_names(myaac):
    endpoint, _, requests = myaac
    assert cast_directory(endpoint) == {
        "account": "@cast",
        "world": "Canary",
        "characters": [
            {"name": "Grizzle", "level": 127, "vocation": "Elite Knight"},
            {"name": "World Guardian", "level": None, "vocation": None},
        ],
    }
    assert requests == [
        ("/login.php", {"type": "login", "accountname": "@cast", "password": ""})
    ]


def test_cast_catalog_does_not_follow_upstream_redirects(myaac):
    endpoint, options, requests = myaac
    options["status"] = 302
    with pytest.raises(CastDirectoryUnavailable, match="indisponível"):
        cast_directory(endpoint)
    assert [path for path, _ in requests] == ["/login.php"]


def test_cast_catalog_distinguishes_empty_from_unavailable(myaac):
    endpoint, options, _ = myaac
    options["body"] = {"playdata": {"characters": []}}
    assert cast_directory(endpoint)["characters"] == []
    options["body"] = {"errorMessage": "Private backend error"}
    with pytest.raises(CastDirectoryUnavailable) as error:
        cast_directory(endpoint)
    assert str(error.value) == "Catálogo de cast indisponível."
