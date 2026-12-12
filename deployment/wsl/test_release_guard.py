"""S5.7 offline tests. Opt in to the isolated WSL lab with --lab."""

from __future__ import annotations

import json
import os
import re
import secrets
import subprocess
import sys
import time
import unittest
from contextlib import contextmanager
from pathlib import Path
from unittest.mock import patch

import release_guard as rg

PORTS = (17171, 17172)
SAMPLE = """/proc/net/tcp local_address st
4313 0A
4314 0A
/proc/net/tcp6 local_address st
"""
GAME = "a" * 64
IMAGE = "sha256:" + "b" * 64
TOKEN = "1" * 16
PILOT = f"tibia-qa-{TOKEN}"
NET = "c" * 64
STAMP = f"{GAME}|running|start|0|sandbox|{rg.PROJECT}|{PILOT}-game|{TOKEN}|game|{PILOT}={NET};"


class OfflineTests(unittest.TestCase):
    def test_incomplete_observation_cannot_clear_sessions(self):
        for missing in SAMPLE.splitlines(True):
            with self.assertRaises(RuntimeError):
                rg._sessions(SAMPLE.replace(missing, ""), PORTS)

    def test_only_listen_and_time_wait_are_quiescent(self):
        self.assertEqual(rg._sessions(SAMPLE + "4314 06", PORTS), 0)
        for port in ("4313", "4314"):
            for state in ("01", "02", "03", "04", "05", "07", "08", "09", "0B", "0C"):
                self.assertEqual(rg._sessions(SAMPLE + f"{port} {state}", PORTS), 1)

    def test_bad_target_never_starts_helper(self):
        with (
            patch.dict(os.environ, {rg.IMAGE_VAR: IMAGE}),
            patch.object(rg, "_docker") as cli,
        ):
            for stamp in (
                STAMP.replace("running", "paused"),
                STAMP.replace(TOKEN, "9", 1),
                STAMP.replace("sandbox", ""),
                STAMP.replace(rg.PROJECT, "another"),
                STAMP.replace("|game|", "|web|"),
                STAMP.replace(GAME, "d" * 64),
                STAMP + f"second={NET};",
            ):
                cli.return_value = stamp
                with self.assertRaises(RuntimeError), rg.barrier(GAME, *PORTS):
                    self.fail("unexpected admission")
            cli.return_value = STAMP
            with self.assertRaises(RuntimeError), rg.barrier(GAME, 7171, 7172):
                self.fail("QA and production mixed")
            self.assertTrue(
                all(call.args[0] == "inspect" for call in cli.call_args_list)
            )

    def test_restart_or_network_change_cancels_shutdown(self):
        guard = rg.Guard(GAME, PORTS, IMAGE, STAMP, "test", 0)
        with patch.object(rg, "_identity") as identity:
            for change in (
                STAMP.replace("|0|", "|1|"),
                STAMP.replace("|start|", "|new|"),
                STAMP.replace(NET, "d" * 64),
            ):
                identity.return_value = change
                with self.assertRaisesRegex(RuntimeError, "restarted"):
                    guard.check()

    def test_production_requires_its_dedicated_network_and_ports(self):
        live = f"{GAME}|running|start|0|sandbox|{rg.PROJECT}|game|||{rg.PROJECT}_default={NET};"
        with patch.object(rg, "_docker") as cli:
            cli.side_effect = [live, f"{rg.PROJECT}_default bridge false"]
            self.assertEqual(rg._identity(GAME, (7171, 7172)), live)
            cli.side_effect = [live, f"{rg.PROJECT}_default bridge true"]
            with self.assertRaises(RuntimeError):
                rg._identity(GAME, (7171, 7172))

    def test_missing_ids_and_invalid_timeouts(self):
        with patch.dict(os.environ, {rg.IMAGE_VAR: IMAGE}):
            for name, ttl in (("game", 120), (GAME, -1), (GAME, 301), (GAME, True)):
                with self.assertRaises(ValueError), rg.barrier(name, *PORTS, ttl):
                    self.fail("bad input")

    def test_abort_while_applying_closes_only_this_guard(self):
        with (
            patch.dict(os.environ, {rg.IMAGE_VAR: IMAGE}),
            patch.object(rg, "_identity", return_value=STAMP),
            patch.object(rg.Guard, "_connections", return_value=0),
            patch.object(rg, "_docker", return_value=GAME),
            patch.object(
                rg.Guard, "_nft", side_effect=[KeyboardInterrupt(), ""]
            ) as nft,
            self.assertRaises(KeyboardInterrupt),
            rg.barrier(GAME, *PORTS),
        ):
            self.fail("interrupted operator must abort the shutdown")
        install, cleanup = nft.call_args_list
        table = install.args[0].splitlines()[0].split()[-1]
        self.assertRegex(table, "^canary_drain_[a-f0-9]{20}$")
        self.assertEqual(cleanup.args[0], f"destroy table inet {table}")

    def test_no_cleanup_against_a_successor(self):
        guard = rg.Guard(GAME, PORTS, IMAGE, STAMP, "test", 0)
        with patch.object(rg, "_docker", return_value="") as cli:
            guard._release()
        cli.assert_called_once()
        self.assertEqual(cli.call_args.args[0], "ps")


# This is only an echo server in a temporary, private bridge. Never install
# any test code in the real game or give the laboratory external ports.
_SERVER = """
import socketserver, threading

class Echo(socketserver.StreamRequestHandler):
    def handle(self):
        for line in self.rfile:
            self.wfile.write(line)

for port in (17171, 17172, 7173):
    server = socketserver.ThreadingTCPServer(('0.0.0.0', port), Echo)
    threading.Thread(target=server.serve_forever, daemon=True).start()
threading.Event().wait()
"""

_PROBE = """
import socket, sys
host, port = sys.argv[1], int(sys.argv[2])
try:
    link = socket.create_connection((host, port), timeout=0.6)
except TimeoutError:
    print('BLOCKED')
    sys.exit(0)
with link:
    link.sendall(b'ping\\n')
    if link.recv(32) != b'ping\\n':
        raise RuntimeError('missing echo')
    print('OPEN')
"""


@contextmanager
def _lab():
    token = secrets.token_hex(8)
    network = f"tibia-qa-{token}"
    name = network + "-game"
    # Local QA image containing Python, with its entrypoint and healthcheck
    # disabled. No database, credentials, binds, production network or ports.
    image = "sha256:6dff97bef17de78d75c4e0a01fbb3434307cd6341ea1d32253d3f752ff01893f"
    compose = json.dumps(
        {
            "name": rg.PROJECT,
            "networks": {
                network: {"name": network, "internal": True, "driver": "bridge"}
            },
            "services": {
                name: {
                    "image": image,
                    "pull_policy": "never",
                    "networks": [network],
                    "labels": {"canary.qa.pilot": token, "canary.qa.role": "game"},
                    "read_only": True,
                    "cap_drop": ["ALL"],
                    "security_opt": ["no-new-privileges:true"],
                    "healthcheck": {"disable": True},
                    "entrypoint": ["python3", "-IBuc", _SERVER],
                    "command": [],
                }
            },
        }
    )
    if rg._docker("ps", "-aq", "--filter", f"name={name}") or rg._docker(
        "network", "ls", "-q", "--filter", f"name={network}"
    ):
        raise RuntimeError("Unexpected existing lab")
    target = ""
    print(f"Lab {network}", flush=True)
    try:
        with patch.dict(
            os.environ,
            {
                "COMPOSE_IGNORE_ORPHANS": "true",
                "COMPOSE_REMOVE_ORPHANS": "false",
                "COMPOSE_DISABLE_ENV_FILE": "true",
            },
        ):
            rg._docker(
                "compose",
                "-p",
                rg.PROJECT,
                "-f",
                "-",
                "run",
                "--rm",
                "-d",
                "--no-deps",
                "--name",
                name,
                name,
                stdin=compose,
            )
        target = rg._docker("inspect", "-f", "{{.Id}}", name)
        rg._identity(target, PORTS)
        yield target
    finally:
        owned = (
            "--filter",
            f"label=canary.qa.pilot={token}",
            "--filter",
            f"name={name}",
        )
        found = rg._docker("ps", "-aq", "--no-trunc", *owned)
        if re.fullmatch(rg.HEX, found):
            rg._docker("rm", "-f", found)
        if rg._docker(
            "network",
            "ls",
            "-q",
            "--filter",
            f"name=^{network}$",
            "--filter",
            f"label=com.docker.compose.network={network}",
        ):
            rg._docker("network", "rm", network)
        if rg._docker(
            "ps", "-aq", "--filter", f"label=canary.qa.pilot={token}"
        ) or rg._docker("network", "ls", "-q", "--filter", f"name=^{network}$"):
            raise RuntimeError("Lab cleanup incomplete")
        if target and rg._docker(
            "ps", "-aq", "--filter", f"label=canary.release.guard.target={target}"
        ):
            raise RuntimeError("Guard helper left behind")
        print("Lab container and private bridge removed", flush=True)


def _probe(target: str, port: int, expect: str) -> None:
    seen = rg._docker("exec", target, "python3", "-IBc", _PROBE, "127.0.0.1", str(port))
    if seen != expect:
        raise RuntimeError(f"{port} is {seen}, expected {expect}")


_LIVE = """
import socket, sys
with socket.create_connection(('127.0.0.1', 17172), timeout=4) as link:
    reader = link.makefile("rb")
    for ping in sys.stdin.buffer:
        link.sendall(ping)
        sys.stdout.buffer.write(reader.readline())
        sys.stdout.buffer.flush()
"""


def _ping(player: subprocess.Popen) -> None:
    import select

    payload = secrets.token_hex(8).encode() + b"\n"
    player.stdin.write(payload)
    player.stdin.flush()
    if (
        not select.select([player.stdout], [], [], 12)[0]
        or player.stdout.readline() != payload
    ):
        raise RuntimeError("An existing session was interrupted")


def _exercise(target: str) -> None:
    for port in (*PORTS, 7173):
        _probe(target, port, "OPEN")
    with subprocess.Popen(
        ["docker", "exec", "-i", target, "python3", "-IBuc", _LIVE],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
    ) as player:
        _ping(player)
        with rg.barrier(target, *PORTS, ttl=180) as guard:
            _ping(player)
            with unittest.TestCase().assertRaisesRegex(RuntimeError, "in progress"):
                guard.assert_drained()
            for port in PORTS:
                _probe(target, port, "BLOCKED")
            _probe(target, 7173, "OPEN")
            if guard.check() < 2:
                raise RuntimeError("No evidence of new SYNs")
            _ping(player)
            player.stdin.close()
            if player.wait(timeout=12) != 0:
                raise RuntimeError("Test player did not close normally")
            guard.assert_drained()
    for port in PORTS:
        _probe(target, port, "OPEN")
    print(
        "Lab: session survived, both ports protected and reopened, status available",
        flush=True,
    )
    # Force loss of the operator, bypassing Python finally, in this lab only.
    interrupted = subprocess.run(
        [
            sys.executable,
            "-B",
            "-c",
            (
                "import os, sys, release_guard as rg\n"
                "with rg.barrier(sys.argv[1], 17171, 17172, ttl=45) as guard:\n"
                "    guard.check(min_remaining=9)\n"
                "    os._exit(42)"
            ),
            target,
        ],
        cwd=Path(__file__).resolve().parent,
        timeout=70,
        check=False,
    )
    if interrupted.returncode != 42:
        raise RuntimeError("Did not exercise an interrupted operator")
    for port in PORTS:
        _probe(target, port, "BLOCKED")
    time.sleep(46)
    for port in PORTS:
        _probe(target, port, "OPEN")
    print("Lab: timed entry expiry restored access after operator loss", flush=True)


if __name__ == "__main__":
    if sys.argv[1:] == ["--lab"]:
        with _lab() as lab_id:
            _exercise(lab_id)
    else:
        unittest.main()
