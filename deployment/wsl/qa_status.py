"""Measure the isolated WSL pilot's status. Exit nonzero on any missing or invalid sample.

Run separately from smoke.py. See QA_STATUS.md for command examples.
"""

import argparse
import json
import math
import signal
import statistics
import subprocess
from pathlib import Path

import qa_tsqp
from release_pilot import Pilot, docker, docker_env, read, require


def identity(pilot):
    """Resolve the game again after sampling, never a service name or host port."""
    game = pilot.ids().get("game")
    require(game, "Missing QA game")
    require(len(pilot.check_resources()) == 1, "Missing isolated network")
    info = json.loads(docker("inspect", game))[0]
    networks = info["NetworkSettings"]["Networks"]
    require(
        info["State"]["Running"] and networks.keys() == {pilot.prefix},
        "Expected running isolated game",
    )
    ports = [
        entry.removeprefix("GAME_STATUS_PORT=")
        for entry in info["Config"]["Env"]
        if entry.startswith("GAME_STATUS_PORT=")
    ]
    require(
        len(ports) == 1 and ports[0] in {"7173", "17173"},
        "Unexpected pilot status port",
    )
    return {
        "internal_port": int(ports[0]),
        "container": game,
        "image": info["Image"],
        "game_started_at": info["State"]["StartedAt"],
        "restart_count": info["RestartCount"],
        "network_id": networks[pilot.prefix]["NetworkID"],
    }


def internal(game, port, count, journal):
    # Feed the shared reader to the existing QA game. No mounts, copies or
    # installed packages. Preserve completed rows if the process stops early.
    source = (
        Path(qa_tsqp.__file__).read_text(encoding="utf-8")
        + """
import json
import sys
for row in measure(int(sys.argv[1]),int(sys.argv[2])):
    print(json.dumps(row),flush=True)
"""
    )
    # Docker writes each flushed record straight to the exclusive JSONL file,
    # without relying on the parent process to drain a pipe before it exits.
    previous = signal.signal(signal.SIGTERM, signal.default_int_handler)
    try:
        job = subprocess.run(
            [
                "docker",
                "exec",
                "-i",
                game,
                "python3",
                "-IB",
                "-",
                str(port),
                str(count),
            ],
            input=source.encode(),
            stdout=journal,
            stderr=subprocess.PIPE,
            check=False,
            env=docker_env(),
            timeout=count * qa_tsqp.INTERVAL + 30,
        )
        problem = "collector_exit" if job.returncode else None
    except subprocess.TimeoutExpired:
        problem = "collector_timeout"
    except KeyboardInterrupt:
        problem = "collector_interrupted"
    except OSError:
        problem = "collector_unavailable"
    finally:
        signal.signal(signal.SIGTERM, previous)
    journal.seek(0)
    rows = []
    for line in journal:
        try:
            row = json.loads(line)
        except ValueError:
            return rows, problem or "invalid_collector_output"
        if not isinstance(row, dict) or row.get("sample") != len(rows) + 1:
            return rows, problem or "invalid_sample_order"
        rows.append(row)
    return rows, problem


def report(rows, expected):
    times = sorted(
        row["rtt_ms"]
        for row in rows
        if row.get("stage") == "complete" and row.get("error") is None
    )

    def quantile(q):
        return times[math.ceil(q * len(times)) - 1] if times else None

    return {
        "expected": expected,
        "attempted": len(rows),
        "successful": len(times),
        "failures": len(rows) - len(times),
        "unattempted": max(0, expected - len(rows)),
        "rtt_ms": {
            "n": len(times),
            "median": statistics.median(times) if times else None,
            "p95": quantile(0.95) if len(times) >= 20 else None,
            "p99": quantile(0.99) if len(times) >= 100 else None,
            "max": max(times, default=None),
        },
    }


def run(pilot, count, journal):
    before = identity(pilot)
    rows, problem = internal(
        before["container"], before["internal_port"], count, journal
    )
    problems = [problem] if problem else []
    try:
        if identity(pilot) != before:
            problems.append("game_changed")
    except (KeyError, OSError, RuntimeError, ValueError, subprocess.SubprocessError):
        problems.append("game_unconfirmed")
    summary = report(rows, count)
    passed = not problems and len(rows) == summary["successful"] == count
    return {
        "version": 1,
        **before,
        "expected_protocol": qa_tsqp.PROTOCOL,
        "interval_s": qa_tsqp.INTERVAL,
        "timeout_s": qa_tsqp.TIMEOUT,
        "status_7173": summary,
        "samples": rows,
        "issues": problems,
        "passed": passed,
    }


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--pilot-root", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--samples", type=int, default=120)
    args = parser.parse_args(argv)
    if not 1 <= args.samples <= 120:
        parser.error("--samples must be between 1 and 120")
    root = args.pilot_root
    if (
        not root.is_absolute()
        or root != root.resolve()
        or not root.is_relative_to(Path.home() / ".local/state")
    ):
        parser.error("Use the private WSL root created by release_pilot.py")
    with qa_tsqp.exclusive():
        pilot = Pilot(root, read(root / "state.json"))
        samples = args.output.with_suffix(".samples.jsonl")
        if samples.exists():
            raise FileExistsError(samples)
        with (
            args.output.open("x", encoding="utf-8") as out,
            samples.open("x+b", buffering=0) as journal,
        ):
            result = run(pilot, args.samples, journal)
            json.dump(result, out, indent=2)
            out.write("\n")
    print(json.dumps({k: result[k] for k in ("passed", "status_7173", "issues")}))
    return 0 if result["passed"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
