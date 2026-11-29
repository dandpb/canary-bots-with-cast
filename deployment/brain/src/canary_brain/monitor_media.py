"""Read-only discovery of casts through the local MyAAC viewer directory."""

import json
from http.client import HTTPException, HTTPMessage
from typing import IO, TypedDict
from urllib.parse import urlsplit
from urllib.request import HTTPRedirectHandler, ProxyHandler, Request, build_opener

_CAST_LOGIN = b'{"type":"login","accountname":"@cast","password":""}'
_MAX_RESPONSE_BYTES = 1024 * 1024
_MAX_CHARACTERS = 2048


class CastDirectoryUnavailable(RuntimeError):
    """The upstream directory could not provide its public listing."""

    def __init__(self) -> None:
        super().__init__("Catálogo de cast indisponível.")


class CastCharacter(TypedDict):
    name: str
    level: int | None
    vocation: str | None


class CastDirectory(TypedDict):
    account: str
    world: str | None
    characters: list[CastCharacter]


class _NoRedirect(HTTPRedirectHandler):
    def redirect_request(
        self,
        req: Request,
        fp: IO[bytes],
        code: int,
        msg: str,
        headers: HTTPMessage,
        newurl: str,
    ) -> None:
        return None


def validate_cast_endpoint(endpoint: str) -> str:
    url = urlsplit(endpoint)
    if (
        any(ord(c) <= 32 or ord(c) >= 127 or c == "\\" for c in endpoint)
        or url.scheme not in {"http", "https"}
        or url.hostname not in {"127.0.0.1", "::1", "localhost", "web"}
        or url.username is not None
        or url.password is not None
        or url.path != "/login.php"
        or url.query
        or url.fragment
        or url.port == 0
    ):
        raise ValueError("cast endpoint must be the local MyAAC login.php")
    return endpoint


def _text(value: object) -> str | None:
    if isinstance(value, str) and 0 < len(value) <= 96 and value.isprintable():
        return value
    return None


def cast_directory(endpoint: str) -> CastDirectory:
    """List characters without connecting a spectator or forwarding the login session."""
    request = Request(
        validate_cast_endpoint(endpoint),
        data=_CAST_LOGIN,
        headers={"Content-Type": "application/json", "Accept": "application/json"},
    )
    try:
        opener = build_opener(ProxyHandler({}), _NoRedirect())
        with opener.open(request, timeout=2.0) as response:
            raw = response.read(_MAX_RESPONSE_BYTES + 1)
        if len(raw) > _MAX_RESPONSE_BYTES:
            raise CastDirectoryUnavailable
        data = json.loads(raw)
        playdata = data.get("playdata") if isinstance(data, dict) else None
        if not isinstance(playdata, dict):
            raise CastDirectoryUnavailable
        rows = playdata.get("characters")
        if not isinstance(rows, list) or len(rows) > _MAX_CHARACTERS:
            raise CastDirectoryUnavailable
        characters: list[CastCharacter] = []
        for row in rows:
            if not isinstance(row, dict) or not (name := _text(row.get("name"))):
                continue
            level = row.get("level")
            characters.append(
                {
                    "name": name,
                    "level": level if type(level) is int and level > 0 else None,
                    "vocation": _text(row.get("vocation")),
                }
            )
        worlds = playdata.get("worlds")
        world = (
            _text(worlds[0].get("name"))
            if isinstance(worlds, list) and worlds and isinstance(worlds[0], dict)
            else None
        )
        return {"account": "@cast", "world": world, "characters": characters}
    except (OSError, HTTPException, ValueError):
        raise CastDirectoryUnavailable from None
