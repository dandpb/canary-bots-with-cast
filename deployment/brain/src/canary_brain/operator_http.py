"""Optional same-origin local console; no provider or game credentials are exposed."""

import asyncio
import json
import re
import secrets
import sqlite3
from collections.abc import Mapping
from pathlib import Path
from typing import Any
from urllib.parse import parse_qs, urlsplit

from .analytics import Analytics
from .monitor_media import (
    CastDirectoryUnavailable,
    cast_directory,
    validate_cast_endpoint,
)
from .provider import MODEL
from .recording import ReplayReader
from .replay import summary
from .supervision import Supervisor

_DASHBOARD = Path(__file__).parent / "dashboard"
_ASSETS = {
    "/": ("index.html", "text/html"),
    "/app.js": ("app.js", "text/javascript"),
    "/style.css": ("style.css", "text/css"),
    "/replay": ("replay.html", "text/html"),
    "/replay.js": ("replay.js", "text/javascript"),
    "/replay.css": ("replay.css", "text/css"),
    "/monitor": ("monitor.html", "text/html"),
    "/monitor.js": ("monitor.js", "text/javascript"),
    "/monitor-track.js": ("monitor-track.js", "text/javascript"),
    "/monitor-lesson-image.js": ("monitor-lesson-image.js", "text/javascript"),
    "/monitor.css": ("monitor.css", "text/css"),
    "/monitor-grizzle.png": ("monitor-grizzle.png", "image/png"),
    **{
        f"/monitor-scene-{scene}.webp": (f"monitor-scene-{scene}.webp", "image/webp")
        for scene in (
            "farmine",
            "hunt",
            "supplies",
            "farmine-still",
            "hunt-still",
            "supplies-still",
        )
    },
}


def query_value(query: dict[str, list[str]], name: str, default: str = "") -> str:
    values = query.get(name, [default])
    if len(values) != 1 or len(values[0]) > 128:
        raise ValueError("invalid query value")
    return values[0]


def monitor_details(
    worker: Mapping[str, Any], game: Mapping[str, Any] | None = None
) -> dict[str, Any]:
    """Project only the operating mode, model identity and rollout settings."""
    public: dict[str, Any] = {}
    mode, provider = worker.get("mode"), worker.get("provider")
    if mode in ("active", "shadow"):
        public["mode"] = mode
    if provider in ("openai", "litellm", "native", "fake"):
        public["provider"] = provider
    if provider == "openai":
        public.update(
            model=MODEL,
            upstream_provider="openai",
            decision_api="decisions",
        )
    gateway = worker.get("gateway")
    if provider == "litellm" and isinstance(gateway, dict):
        for target, field in (
            ("model", "effective_model"),
            ("upstream_provider", "provider"),
            ("decision_api", "decision_api"),
        ):
            value = gateway.get(field)
            if isinstance(value, str) and 0 < len(value) <= 96 and value.isprintable():
                public[target] = value
    for field in ("max_awake_bots", "awake_model_interval_seconds"):
        if (value := worker.get(field)) is not None and type(value) is int:
            public[field] = value
    if type(value := worker.get("awake_autonomy")) is bool:
        public["awake_autonomy"] = value
    if (
        game is not None
        and type(percent := game.get("awake_autonomy_percent")) is int
        and 0 <= percent <= 100
    ):
        public["awake_autonomy_percent"] = percent
    return public


class OperatorServer:
    def __init__(
        self,
        supervisor: Supervisor | None,
        port: int,
        replay: ReplayReader | None = None,
        *,
        monitor: Analytics | None = None,
        cast_endpoint: str | None = None,
        monitor_configuration: dict[str, Any] | None = None,
        supervision_url: str | None = None,
        replay_port: str | None = None,
    ) -> None:
        self.supervisor, self.port = supervisor, port
        self.token = secrets.token_urlsafe(32)
        self.server: asyncio.Server | None = None
        self.busy: set[int] = set()
        self.connections = 0
        self.replay = replay
        self.replay_port = replay_port
        self.monitor = monitor
        self.monitor_configuration = monitor_configuration or {}
        self.cast_endpoint = (
            validate_cast_endpoint(cast_endpoint) if cast_endpoint else None
        )
        self.supervision_url = supervision_url or ("/" if supervisor else None)
        self.sampler: asyncio.Task[None] | None = None

    def replay_link(self) -> bytes:
        """Link to a local reader without proxying requests or forwarding tokens."""
        label = "Replays e comparação de modelos"
        if self.replay is not None:
            href = "/replay"
        elif (
            self.replay_port
            and re.fullmatch(r"[1-9][0-9]{3,4}", self.replay_port)
            and 1024 <= int(self.replay_port) <= 65535
            and int(self.replay_port) != self.port
        ):
            href = f"http://127.0.0.1:{self.replay_port}/replay"
        else:
            return f'<span class="muted">{label} · Leitor indisponível</span>'.encode()
        return f'<a href="{href}">{label} →</a>'.encode()

    async def start(self, host: str = "127.0.0.1") -> None:
        self.server = await asyncio.start_server(
            self.handle, host, self.port, limit=8192
        )
        self.port = int(self.server.sockets[0].getsockname()[1])
        if self.monitor is not None:
            self.sampler = asyncio.create_task(self.sample_monitor(self.monitor))

    async def close(self) -> None:
        if self.sampler is not None:
            self.sampler.cancel()
            await asyncio.gather(self.sampler, return_exceptions=True)
            self.sampler = None
        if self.server:
            self.server.close()
            await self.server.wait_closed()

    @staticmethod
    async def sample_monitor(monitor: Analytics) -> None:
        while True:
            try:
                await asyncio.to_thread(monitor.sample)
            except (OSError, sqlite3.Error):
                # A temporary failure reading a source must not stop later samples.
                pass
            await asyncio.sleep(5)

    async def handle(
        self, reader: asyncio.StreamReader, writer: asyncio.StreamWriter
    ) -> None:
        self.connections += 1
        try:
            if self.connections > 16:
                await self.respond(
                    writer, 429, {"error": "Muitas conexões; tente novamente."}
                )
                return
            async with asyncio.timeout(50):
                await self.request(reader, writer)
        except (TimeoutError, ConnectionError, asyncio.IncompleteReadError):
            pass
        except (ValueError, UnicodeError, asyncio.LimitOverrunError):
            await self.respond(writer, 400, {"error": "Requisição inválida."})
        except Exception:  # noqa: BLE001 - redact provider/configuration errors at the HTTP boundary
            # Never return exception text that might contain provider/configuration data.
            await self.respond(
                writer, 500, {"error": "O painel não concluiu a solicitação."}
            )
        finally:
            self.connections -= 1
            writer.close()
            try:
                await writer.wait_closed()
            except ConnectionError:
                pass

    async def request(
        self, reader: asyncio.StreamReader, writer: asyncio.StreamWriter
    ) -> None:
        header = await asyncio.wait_for(reader.readuntil(b"\r\n\r\n"), 3)
        if len(header) > 8192:
            raise ValueError("headers too large")
        lines = header.decode("ascii").split("\r\n")
        method, path, version = lines[0].split(" ")
        if version != "HTTP/1.1":
            raise ValueError("HTTP/1.1 required")
        headers = {}
        for line in lines[1:]:
            if not line:
                continue
            key, value = line.split(":", 1)
            key = key.lower()
            if key in headers:
                raise ValueError("duplicate header")
            headers[key] = value.strip()
        hosts = {f"127.0.0.1:{self.port}", f"localhost:{self.port}"}
        if headers.get("host") not in hosts:
            await self.respond(
                writer, 403, {"error": "Use o endereço local do painel."}
            )
            return
        if "transfer-encoding" in headers:
            raise ValueError("chunked requests not supported")
        if method == "GET":
            parsed = urlsplit(path)
            route = parsed.path
            if route == "/favicon.ico":
                await self.respond(writer, 204, b"", "image/x-icon")
            elif route.startswith("/api/replay"):
                await self.replay_request(
                    writer, route, parse_qs(parsed.query, max_num_fields=12)
                )
            elif route in {
                "/api/monitor",
                "/api/monitor/casts",
                "/api/monitor/track",
                "/api/monitor/learning",
                "/api/monitor/learning/lesson",
                "/api/monitor/live",
            }:
                await self.monitor_request(
                    writer,
                    route,
                    parse_qs(parsed.query, keep_blank_values=True, max_num_fields=12),
                )
            elif route == "/api/state" and self.supervisor is not None:
                await self.respond(
                    writer,
                    200,
                    {
                        **self.supervisor.view(),
                        "token": self.token,
                        "chat_busy": sorted(self.busy),
                    },
                )
            elif route in _ASSETS and (
                self.monitor is not None or not route.startswith("/monitor")
            ):
                if route == "/" and self.supervisor is None:
                    route = "/monitor" if self.monitor is not None else "/replay"
                filename, content_type = _ASSETS[route]
                page = (_DASHBOARD / filename).read_bytes()
                if route == "/":
                    page = page.replace(b"<!-- replay-link -->", self.replay_link())
                await self.respond(writer, 200, page, content_type)
            else:
                await self.respond(writer, 404, {"error": "Página não encontrada."})
            return
        if method != "POST" or path != "/api/command" or self.supervisor is None:
            await self.respond(writer, 405, {"error": "Método não permitido."})
            return
        origins = {f"http://{host}" for host in hosts}
        if headers.get("origin") not in origins or not secrets.compare_digest(
            headers.get("x-operator-token", ""), self.token
        ):
            await self.respond(
                writer, 403, {"error": "Atualize o painel e tente novamente."}
            )
            return
        length = int(headers.get("content-length", "0"))
        if (
            not 0 < length <= 4096
            or headers.get("content-type", "").split(";")[0] != "application/json"
        ):
            raise ValueError("bounded JSON required")
        data = json.loads(await asyncio.wait_for(reader.readexactly(length), 3))
        if (
            not isinstance(data, dict)
            or type(data.get("bot")) is not int
            or not isinstance(data.get("operation"), str)
        ):
            raise ValueError("invalid command")
        bot, operation = data["bot"], data["operation"]
        try:
            if operation == "chat":
                if bot in self.busy:
                    await self.respond(
                        writer, 409, {"error": "O bot já está respondendo; aguarde."}
                    )
                    return
                if type(data.get("act", False)) is not bool or not isinstance(
                    data.get("text"), str
                ):
                    raise ValueError("Mensagem inválida.")
                self.busy.add(bot)
                try:
                    result = await self.supervisor.chat(
                        bot, data["text"], data.get("act", False)
                    )
                finally:
                    self.busy.discard(bot)
            else:
                result = self.supervisor.command(bot, operation, data)
            await self.respond(writer, 200, result)
        except ValueError as error:
            await self.respond(writer, 409, {"error": str(error)})

    async def monitor_request(
        self, writer: asyncio.StreamWriter, path: str, query: dict[str, list[str]]
    ) -> None:
        monitor = self.monitor
        if monitor is None:
            await self.respond(writer, 404, {"error": "Monitor indisponível."})
            return
        if path == "/api/monitor/live":
            health = await asyncio.to_thread(monitor.live_status)
            await self.respond(writer, 200, {"data": health})
            return
        if path == "/api/monitor/learning/lesson":
            bot = query_value(query, "bot")
            if not bot.isascii() or not bot.isdecimal():
                raise ValueError("invalid learning bot")
            report = await asyncio.to_thread(
                monitor.lesson,
                int(bot),
                query_value(query, "context"),
                query_value(query, "action"),
            )
            if report is None:
                await self.respond(writer, 404, {"error": "Aprendizado indisponível."})
                return
            await self.respond(writer, 200, {"data": report})
            return
        if path == "/api/monitor/casts":
            if self.cast_endpoint is None:
                await self.respond(
                    writer, 404, {"error": "Catálogo de cast não configurado."}
                )
                return
            try:
                directory = await asyncio.to_thread(cast_directory, self.cast_endpoint)
            except CastDirectoryUnavailable:
                await self.respond(
                    writer, 503, {"error": "Catálogo de cast indisponível."}
                )
                return
            await self.respond(writer, 200, {"data": directory})
            return
        if path == "/api/monitor/track":
            bot = query_value(query, "bot")
            samples: tuple[dict[str, Any], ...] = ()
            source, _, identifier = bot.partition(":")
            if (
                source == "brain"
                and identifier.isdecimal()
                and self.supervisor is not None
            ):
                samples = tuple(self.supervisor.samples.get(int(identifier), ()))
            track = await asyncio.to_thread(monitor.trajectory, bot, samples)
            await self.respond(writer, 200, {"data": track})
            return
        window = int(query_value(query, "window", "3600"))
        if path == "/api/monitor/learning":
            bot = query_value(query, "bot")
            if "bot" in query and (not bot.isascii() or not bot.isdecimal()):
                raise ValueError("invalid learning bot")
            report = await asyncio.to_thread(
                monitor.learning, window, int(bot) if bot else None
            )
            await self.respond(writer, 200, {"data": report})
            return
        overview = await asyncio.to_thread(monitor.overview, window)
        await self.respond(
            writer,
            200,
            {
                "data": {
                    **overview,
                    "configuration": self.monitor_configuration,
                    "links": {"supervision": self.supervision_url},
                    "sources": {
                        "casts": self.cast_endpoint is not None,
                        "replays": self.replay is not None,
                    },
                }
            },
        )

    async def replay_request(
        self, writer: asyncio.StreamWriter, path: str, query: dict[str, list[str]]
    ) -> None:
        if self.replay is None:
            await self.respond(writer, 404, {"error": "Gravação não habilitada."})
            return

        def value(name: str, default: str = "") -> str:
            return query_value(query, name, default)

        reader = self.replay
        try:
            if path == "/api/replays":
                result: Any = await asyncio.to_thread(
                    reader.runs, int(value("limit", "100"))
                )
            else:
                run = value("run")
                if path == "/api/replay":
                    result = await asyncio.to_thread(reader.run, run)
                elif path == "/api/replay/events":
                    result = await asyncio.to_thread(
                        reader.events,
                        run,
                        int(value("after", "0")),
                        int(value("limit", "500")),
                    )
                elif path == "/api/replay/seek":
                    result = await asyncio.to_thread(
                        reader.seek, run, int(value("at", "0"))
                    )
                elif path == "/api/replay/track":
                    result = await asyncio.to_thread(reader.track, run)
                elif path == "/api/replay/timeline":
                    result = await asyncio.to_thread(
                        reader.timeline, run, int(value("at", "0"))
                    )
                elif path == "/api/replay/summary":
                    result = await asyncio.to_thread(summary, reader, run)
                else:
                    await self.respond(writer, 404, {"error": "Página não encontrada."})
                    return
            await self.respond(writer, 200, {"data": result})
        except ValueError:
            await self.respond(
                writer, 400, {"error": "Gravação ou intervalo inválido."}
            )

    async def respond(
        self,
        writer: asyncio.StreamWriter,
        status: int,
        body: dict[str, Any] | bytes,
        content_type: str = "application/json",
    ) -> None:
        payload = (
            body
            if isinstance(body, bytes)
            else json.dumps(body, ensure_ascii=False).encode()
        )
        if content_type.startswith("text/") or content_type == "application/json":
            content_type += "; charset=utf-8"
        headers = (
            f"HTTP/1.1 {status} Response\r\nContent-Type: {content_type}\r\n"
            f"Content-Length: {len(payload)}\r\nConnection: close\r\nCache-Control: no-store\r\n"
            "X-Content-Type-Options: nosniff\r\nX-Frame-Options: DENY\r\n"
            "Referrer-Policy: no-referrer\r\n"
            "Content-Security-Policy: default-src 'self'; img-src 'self' blob:; style-src 'self'; script-src 'self'; "
            "connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'\r\n\r\n"
        )
        writer.write(headers.encode() + payload)
        await writer.drain()
