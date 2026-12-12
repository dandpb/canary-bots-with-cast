"""Run the read-only game monitor without starting the Brain or a recorder."""

import argparse
import asyncio
import json
import sqlite3
from pathlib import Path
from typing import Any
from urllib.parse import urlsplit

from .analytics import Analytics
from .operator_http import OperatorServer, monitor_details
from .recording import ReplayReader
from .store import USD


def arguments() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        description="Monitor local de Canary em modo leitura"
    )
    parser.add_argument("--state", type=Path, required=True, help="SQLite do Brain")
    parser.add_argument("--ledger", type=Path, help="SQLite de uso, se separado")
    parser.add_argument(
        "--history",
        type=Path,
        help="SQLite gravável e separado para guardar trajetórias",
    )
    parser.add_argument(
        "--worker-config", type=Path, help="Identidade pública do Brain"
    )
    parser.add_argument("--game-config", type=Path, help="Configuração do rodízio")
    parser.add_argument("--hunt-catalog", type=Path, help="CSV de caças do jogo")
    parser.add_argument(
        "--snapshot-max-age", type=int, help="Prazo em segundos para um snapshot atual"
    )
    parser.add_argument("--budget-usd", type=int, help="Teto mensal usado pelo Brain")
    parser.add_argument("--host", choices=("127.0.0.1", "0.0.0.0"), default="127.0.0.1")
    parser.add_argument("--port", type=int, default=8092)
    parser.add_argument(
        "--game-status-host", choices=("127.0.0.1", "localhost", "game")
    )
    parser.add_argument("--game-status-port", type=int, default=7173)
    parser.add_argument("--world-map-url", help="URL local do World Map do MyAAC")
    parser.add_argument(
        "--game-logs", type=Path, help="Diretório legível dos logs Canary"
    )
    parser.add_argument("--cast-endpoint", help="URL local do login.php do MyAAC")
    parser.add_argument("--replay", type=Path, help="SQLite de replays já gravados")
    parser.add_argument("--supervision-url", help="URL loopback da supervisão")
    return parser


def load_configuration(path: Path | None) -> dict[str, Any]:
    if path is None:
        return {}
    with path.open("rb") as infile:
        raw = infile.read(65537)
    if len(raw) > 65536:
        raise ValueError("configuration too large")
    data = json.loads(raw)
    if not isinstance(data, dict):
        raise TypeError("configuration must be an object")
    return data


def local_supervision_url(value: str | None) -> str | None:
    if value is None:
        return None
    url = urlsplit(value)
    if (
        url.scheme != "http"
        or url.hostname not in {"127.0.0.1", "localhost"}
        or url.path not in {"", "/"}
        or url.username is not None
        or url.password is not None
        or url.query
        or url.fragment
        or not url.port
        or any(ord(char) <= 32 or ord(char) >= 127 or char == "\\" for char in value)
    ):
        raise ValueError("supervision URL must be a local HTTP endpoint")
    return f"http://{url.hostname}:{url.port}/"


def configured_server(args: argparse.Namespace) -> OperatorServer:
    if not (1024 <= args.port <= 65535 and 1 <= args.game_status_port <= 65535):
        raise ValueError("port out of range")
    # A separate ledger can arrive later or be withdrawn by the collector.
    # Keep its explicit path so Analytics can report a gap and recover in place.
    if not args.state.is_file():
        raise FileNotFoundError("monitor database unavailable")
    worker = load_configuration(args.worker_config)
    game = load_configuration(args.game_config)
    budget_usd = (
        args.budget_usd if args.budget_usd is not None else worker.get("monthly_usd")
    )
    if budget_usd is not None and (
        type(budget_usd) is not int or not 1 <= budget_usd <= 50
    ):
        raise ValueError("invalid monitor budget")
    cap = budget_usd * USD if budget_usd is not None else None
    address = (
        (args.game_status_host, args.game_status_port)
        if args.game_status_host
        else None
    )
    return OperatorServer(
        None,
        args.port,
        ReplayReader(args.replay) if args.replay else None,
        monitor=Analytics(
            args.state,
            args.ledger,
            cap_nanousd=cap,
            status_address=address,
            world_map_url=args.world_map_url,
            game_logs=args.game_logs,
            history_path=args.history,
            hunt_catalog=args.hunt_catalog,
            snapshot_max_age=args.snapshot_max_age,
        ),
        cast_endpoint=args.cast_endpoint,
        monitor_configuration=monitor_details(worker, game),
        supervision_url=local_supervision_url(args.supervision_url),
    )


async def serve(server: OperatorServer, host: str) -> None:
    await server.start(host)
    try:
        print(
            f"Observatório Canary em http://127.0.0.1:{server.port}/monitor", flush=True
        )
        assert server.server is not None
        await server.server.serve_forever()
    finally:
        await server.close()


def main() -> None:
    parser = arguments()
    args = parser.parse_args()
    try:
        asyncio.run(serve(configured_server(args), args.host))
    except KeyboardInterrupt:
        pass
    except (OSError, sqlite3.Error, TypeError, ValueError) as error:
        parser.exit(1, f"Monitor indisponível ({type(error).__name__}).\n")


if __name__ == "__main__":
    main()
