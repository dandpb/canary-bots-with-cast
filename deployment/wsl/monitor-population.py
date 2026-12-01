"""Publish the native hibernation census for the read-only WSL monitor."""

import argparse
import json
import os
import subprocess
import sys
import time
from datetime import UTC, datetime
from pathlib import Path

# Installed next to this script in WSL, or available in the Brain source checkout.
if not Path(__file__).with_name("population_census.py").is_file():
    sys.path.insert(
        0, str(Path(__file__).resolve().parents[1] / "brain/src/canary_brain")
    )
from population_census import choose_census

PROJECT = "canary-bots-wsl"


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


def native_census(previous: str = "") -> str:
    logs = container_call("logs", "--timestamps", "--tail", "350", f"{PROJECT}-game-1")
    samples = []
    # A busy game can rotate a still-current native sample out of the bounded tail.
    for line in [previous, *logs.splitlines()]:
        if "[BotPopulation]" not in line and "[BotHibernation]" not in line:
            continue
        stamp, _, message = line.partition(" ")
        if not stamp.endswith("Z"):
            continue
        try:
            at = datetime.fromisoformat(stamp).timestamp()
        except (ValueError, OverflowError, OSError):
            continue
        samples.append((at, message))
    latest = choose_census(samples, time.time())
    if latest is None:
        return ""
    at, _, message = latest
    stamp = datetime.fromtimestamp(at, UTC).isoformat().replace("+00:00", "Z")
    return f"{stamp} {message}\n"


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
    import fcntl

    with (args.directory / "population.lock").open("a", encoding="utf-8") as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            return
        output = args.directory / "population.log"
        temporary = args.directory / ".population.tmp"
        previous = ""
        if output.is_file():
            with output.open(encoding="utf-8", errors="replace") as prior:
                previous = prior.readline(512)
        while True:
            running = container_call(
                "inspect", "--format", "{{.State.Running}}", f"{PROJECT}-monitor-1"
            ).strip()
            if running == "true":
                previous = native_census(previous)
                temporary.write_text(previous, encoding="utf-8")
                temporary.chmod(0o644)
                temporary.replace(output)
            time.sleep(15)


if __name__ == "__main__":
    main()
