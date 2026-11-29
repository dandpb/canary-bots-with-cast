"""Publish the native hibernation census for the read-only WSL monitor."""

import argparse
import fcntl
import json
import os
import re
import subprocess
import time
from pathlib import Path

PROJECT = "canary-bots-wsl"
CENSUS = re.compile(
    r"^(\d{4}-\d{2}-\d{2}T[\d:.]+Z).*?\[BotHibernation\]\s+(\d+) bots:"
    r"\s+hibernated=(\d+) awake=(\d+)(?:, (\d+) real players)?"
)


def container_call(*args: str) -> str:
    try:
        result = subprocess.run(
            ["docker", *args],
            capture_output=True,
            text=True,
            errors="replace",
            check=False,
            timeout=7,
        )
    except (OSError, subprocess.TimeoutExpired):
        return ""
    return result.stdout + result.stderr if result.returncode == 0 else ""


def native_census() -> str:
    logs = container_call("logs", "--timestamps", "--tail", "350", f"{PROJECT}-game-1")
    for line in reversed(logs.splitlines()):
        if match := CENSUS.match(line):
            at, total, hibernated, awake, players = match.groups()
            if int(total) == int(hibernated) + int(awake):
                people = f", {players} real players" if players is not None else ""
                return (
                    f"{at} [BotHibernation] {total} bots: "
                    f"hibernated={hibernated} awake={awake}{people}\n"
                )
    return ""


def publish_settings(directory: Path) -> None:
    settings = directory.parent / "config"
    worker = json.loads((settings / "worker.json").read_text(encoding="utf-8"))
    game = json.loads((settings / "server.json").read_text(encoding="utf-8"))
    fields = (
        "mode",
        "provider",
        "monthly_usd",
        "awake_autonomy",
        "max_awake_bots",
        "awake_model_interval_seconds",
    )
    public = {field: worker[field] for field in fields if field in worker}
    if isinstance(gateway := worker.get("gateway"), dict):
        public["gateway"] = {
            field: gateway[field]
            for field in ("provider", "effective_model", "decision_api")
            if field in gateway
        }
    for name, data in (
        ("worker", public),
        ("server", {"awake_autonomy_percent": game.get("awake_autonomy_percent")}),
    ):
        temporary = directory / f".{name}-public.{os.getpid()}.tmp"
        temporary.write_text(json.dumps(data) + "\n", encoding="utf-8")
        temporary.chmod(0o644)
        temporary.replace(directory / f"{name}-public.json")


def main() -> None:
    parser = argparse.ArgumentParser(
        description="Censo nativo para o Observatório Canary"
    )
    parser.add_argument("--directory", type=Path, required=True)
    parser.add_argument(
        "--prepare",
        action="store_true",
        help="Publicar apenas as configurações do painel",
    )
    args = parser.parse_args()
    args.directory.mkdir(parents=True, exist_ok=True)
    if args.prepare:
        publish_settings(args.directory)
        return
    with (args.directory / "population.lock").open("a", encoding="utf-8") as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            return
        output = args.directory / "population.log"
        temporary = args.directory / ".population.tmp"
        while True:
            running = container_call(
                "inspect", "--format", "{{.State.Running}}", f"{PROJECT}-monitor-1"
            ).strip()
            if running == "true" and (line := native_census()):
                temporary.write_text(line, encoding="utf-8")
                temporary.chmod(0o644)
                temporary.replace(output)
            time.sleep(15)


if __name__ == "__main__":
    main()
