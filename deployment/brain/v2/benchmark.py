"""Linux subprocess comparison. No game, sockets, provider or private fixtures."""

import argparse
import asyncio
import json
import math
import os
import subprocess
import sys
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent


def batch(size, seq):
    actions = [
        {"id": k, "action": k, "description": k, "ttl_ms": ttl}
        for k, ttl in (
            ("hold", 500),
            ("retreat", 2000),
            ("hunt", 5000),
            ("resupply", 3000),
        )
    ]
    lines = []
    for bot in range(1, size + 1):
        case = (seq + bot) % 10
        offered = actions[:1] if case == 0 else actions[:2] if case == 1 else actions
        obs = {
            "version": 1,
            "type": "observation",
            "mode": "shadow",
            "autonomous": True,
            "world": "fixture",
            "sequence": seq,
            "captured_ms": 1000 * seq,
            "lease": f"lease-{bot}",
            "objective_generation": seq // 10,
            "actions": offered,
            "bot": {
                "id": bot,
                "name": "Pilot",
                "level": 80,
                "vocation": 1,
                "state": "awake",
                "position": [100, 100, 7],
                "health": 90,
                "mana": 60,
                "potions": 19 if case % 2 else 20,
                "xp": 1000,
                "alive": case != 2,
                "objective_running": case == 3,
            },
        }
        lines.append(json.dumps(obs, separators=(",", ":")).encode() + b"\n")
    return b"".join(lines)


def stats(samples):
    ordered = sorted(samples)
    return {
        f"p{p}_ms": round(ordered[math.ceil(p * len(ordered) / 100) - 1], 4)
        for p in [50, 95, 99]
    }


async def measure(size, rounds):
    workers = {}
    timings = {"python": [], "rust": []}
    commands = {
        "python": [sys.executable, str(HERE / "reference.py")],
        "rust": [str(HERE / "target/release/brain-v2")],
    }
    cpu = dict.fromkeys(commands, 0)

    def ticks(p):
        fields = Path(f"/proc/{p.pid}/stat").read_text().split()
        return int(fields[13]) + int(fields[14])

    try:
        for name, cmd in commands.items():
            workers[name] = await asyncio.create_subprocess_exec(
                *cmd, stdin=subprocess.PIPE, stdout=subprocess.PIPE
            )
        for seq in range(rounds + 5):
            data = batch(size, seq)
            results = {}
            order = list(workers)
            if seq % 2:
                order.reverse()
            for name in order:
                p = workers[name]
                start = time.perf_counter_ns()
                async with asyncio.timeout(10):
                    p.stdin.write(data)
                    rows = [await p.stdout.readline() for _ in range(size)]
                    await p.stdin.drain()
                elapsed = (time.perf_counter_ns() - start) / 1e6
                if seq >= 5:
                    timings[name].append(elapsed)
                if seq == 4:
                    cpu[name] = ticks(p)
                results[name] = [json.loads(line) for line in rows]
            if results["python"] != results["rust"]:
                raise RuntimeError(f"parity failed at {size=} {seq=}")
        result = {"bots": size, "matched": size * rounds}
        for name, p in workers.items():
            status = Path(f"/proc/{p.pid}/status").read_text()
            rss = int(status.split("VmHWM:")[1].split()[0])
            result[name] = {
                **stats(timings[name]),
                "cpu_ms": round(
                    (ticks(p) - cpu[name]) * 1000 / os.sysconf("SC_CLK_TCK")
                ),
                "peak_kib": rss,
            }
        return result
    finally:
        failed = False
        for p in workers.values():
            p.stdin.close()
            try:
                await asyncio.wait_for(p.wait(), timeout=5)
            except TimeoutError:
                p.kill()
                await p.communicate()
            failed |= p.returncode != 0
        if failed and sys.exc_info()[0] is None:
            raise RuntimeError("worker failed")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--rounds", type=int, default=100)
    args = parser.parse_args()
    if args.rounds < 1:
        parser.error("rounds must be positive")
    for n in (10, 50, 100, 500, 1000):
        print(json.dumps(asyncio.run(measure(n, args.rounds))), flush=True)
