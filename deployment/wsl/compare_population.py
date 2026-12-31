"""Compare the two host collectors against one bounded input, in private temp dirs."""

import argparse
import json
import os
import runpy
import subprocess
import tempfile
from datetime import UTC, datetime, timedelta
from pathlib import Path

HERE = Path(__file__).resolve().parent
REF = runpy.run_path(str(HERE / "monitor-population.py"))
GAME = "canary-bots-wsl-game-1"
FILES = (
    "population.log",
    "progress-65001.json",
    "worker-public.json",
    "server-public.json",
    "snapshot-sources.json",
)


def capture(config):
    if config:
        started = REF["container_call"](
            "inspect",
            "--format",
            "{{if .State.Running}}{{.State.StartedAt}}{{end}}",
            GAME,
        ).strip()
        logs = REF["container_call"]("logs", "--timestamps", "--tail", "350", GAME)
        if not logs or not started:
            raise RuntimeError("live input unavailable")
        return started, logs
    now = datetime.now(UTC).replace(microsecond=0)

    def stamp(seconds):
        return (now - timedelta(seconds=seconds)).isoformat().replace("+00:00", "Z")

    return stamp(300), "\n".join(
        (
            f"{stamp(6)} [ProgressSave] guid=65001 level=50 xp=900",
            (
                f"{stamp(5)} [BotPopulation] v2 registered=5 active=4 awake=1 "
                "hibernated=3 materialized=1 humans=0 watched_bots=0 viewers=0 anchors=0"
            ),
            f"{stamp(4)} [BotHibernation] 2 bots: hibernated=1 awake=1",
            f"{stamp(3)} unrelated",
        )
    )


def contents(folder, name):
    path = folder / name
    if not path.exists():
        return None
    data = path.read_text()
    return json.loads(data) if name.endswith(".json") else data


def compare(binary, config):
    started, logs = capture(config)
    with tempfile.TemporaryDirectory(prefix="census-compare-") as tmp:
        root = Path(tmp)
        ref, candidate = root / "ref", root / "candidate"
        ref.mkdir()
        if config:
            (root / "config").symlink_to(config.resolve(), target_is_directory=True)
        else:
            (root / "config").mkdir()
            (root / "config/worker.json").write_text(
                json.dumps(
                    {
                        "mode": "shadow",
                        "state_file": "/var/lib/canary-brain/state.sqlite3",
                        "gateway": {"provider": "fake", "secret": "must stay private"},
                    }
                )
            )
            (root / "config/server.json").write_text('{"awake_autonomy_percent":10}')
        (root / "boot").write_text(started)
        (root / "tail").write_text(logs)
        # Replay one capture, even for a live comparison. Never print raw inputs.
        fake = root / "docker"
        fake.write_text("""#!/bin/sh
case "$1:$4" in
  inspect:canary-bots-wsl-monitor-1) echo true ;;
  inspect:canary-bots-wsl-game-1) cat "$CAPTURE/boot" ;;
  logs:350) cat "$CAPTURE/tail" ;;
  *) exit 2 ;;
esac
""")
        fake.chmod(0o700)
        REF["publish_settings"](ref)
        REF["publish_progress"](ref, logs, datetime.fromisoformat(started).timestamp())
        (ref / "population.log").write_text(REF["native_census"](logs=logs))
        for flag in ("--prepare", "--once"):
            subprocess.run(
                [binary, "--directory", candidate, flag],
                check=True,
                timeout=35,
                env=dict(
                    os.environ, CAPTURE=tmp, PATH=tmp + os.pathsep + os.environ["PATH"]
                ),
            )
        differences = [n for n in FILES if contents(ref, n) != contents(candidate, n)]
        if differences or not contents(ref, "population.log"):
            raise RuntimeError(f"missing census or different outputs: {differences}")
        present = sum((ref / name).exists() for name in FILES)
        print(
            f"{len(FILES)} contracts match, {present} files present, {len(FILES) - present} absent"
        )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument(
        "--live-config", type=Path, help="read live Docker logs and this config"
    )
    args = parser.parse_args()
    compare(args.binary.resolve(), args.live_config)
