"""Drain the two TCP listeners of one Canary instance, without evicting users.

On Ubuntu WSL (no registry needed), build once and pin the resulting image::

    export RELEASE_GUARD_IMAGE=$(python3 -B deployment/wsl/release_guard.py)
    python3 -B deployment/wsl/test_release_guard.py --lab

From the release controller, under the deployment lock, after checking that
the game has no human players or spectators, pass the *internal* ports::

    with barrier(game_id, 17171, 17172, ttl=120) as guard:
        # Wait for a new native census, check both viewer systems and SQL.
        guard.assert_drained()
        # Immediately request graceful shutdown of this exact container ID.

A nonzero result, missing evidence or an exception cancels admission to the
shutdown step. A stopped container loses its namespace. A replacement needs
its own barrier before any subsequent shutdown. The previous barrier cannot
be inherited across restarts. TTL bounds closure even on operator failure.
"""

from __future__ import annotations

import json
import os
import re
import secrets
import shutil
import subprocess
import tempfile
import time
from collections.abc import Iterator
from contextlib import contextmanager
from dataclasses import dataclass
from pathlib import Path

PROJECT = "canary-bots-wsl"
IMAGE_VAR = "RELEASE_GUARD_IMAGE"
HEX = r"[a-f0-9]{64}"


def _docker(*args: str, stdin: str | None = None, timeout: int = 20) -> str:
    return subprocess.run(
        ["docker", *args],
        check=True,
        text=True,
        input=stdin,
        stdout=subprocess.PIPE,
        timeout=timeout,
    ).stdout.strip()


def build_helper() -> str:
    """Package the installed Ubuntu nft and its shared libraries offline."""
    nft = Path("/usr/sbin/nft")
    deps = subprocess.check_output(["ldd", str(nft)], text=True)
    if "not found" in deps:
        raise RuntimeError("Missing nft runtime library")
    files = [nft] + [Path(word) for word in deps.split() if word.startswith("/")]
    with tempfile.TemporaryDirectory(prefix="canary-nft-") as scratch:
        context = Path(scratch)
        for src in files:
            dst = context / "rootfs" / src.relative_to("/")
            dst.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(src, dst)
            dst.chmod(0o755)
        (context / "Dockerfile").write_text(
            'FROM scratch\nCOPY rootfs/ /\nENTRYPOINT ["/usr/sbin/nft"]\n'
        )
        result = _docker(
            "build", "--network=none", "--pull=false", "--quiet", scratch, timeout=90
        )
        if not re.fullmatch("sha256:" + HEX, result):
            raise RuntimeError("No immutable helper image ID")
        return result


# Keep secrets (environment, commands and mounts) out of inspect results.
_INSPECT = (
    "{{.Id}}|{{.State.Status}}|{{.State.StartedAt}}|{{.RestartCount}}|"
    "{{.NetworkSettings.SandboxKey}}|"
    '{{index .Config.Labels "com.docker.compose.project"}}|'
    '{{index .Config.Labels "com.docker.compose.service"}}|'
    '{{with index .Config.Labels "canary.qa.pilot"}}{{.}}{{end}}|'
    '{{with index .Config.Labels "canary.qa.role"}}{{.}}{{end}}|'
    "{{range $key, $net := .NetworkSettings.Networks}}{{$key}}={{$net.NetworkID}};{{end}}"
)


def _identity(game_id: str, ports: tuple[int, int]) -> str:
    stamp = _docker("inspect", "--type=container", "-f", _INSPECT, game_id)
    cid, state, started, restarts, sandbox, project, service, pilot, role, nets = (
        stamp.split("|")
    )
    if (
        cid != game_id
        or state != "running"
        or not sandbox
        or project != PROJECT
        or not started
        or not restarts.isdecimal()
    ):
        raise RuntimeError("Wrong container identity, namespace or state")
    if ports == (7171, 7172) and service == "game" and not pilot and not role:
        network = PROJECT + "_default"
        internal = False
    elif (
        ports == (17171, 17172)
        and re.fullmatch("[0-9a-f]{16}", pilot)
        and service == f"tibia-qa-{pilot}-game"
        and role == "game"
    ):
        network = f"tibia-qa-{pilot}"
        internal = True
    else:
        raise RuntimeError("Wrong service or internal port pair")
    match = re.fullmatch(re.escape(network) + "=(" + HEX + ");", nets)
    if not match:
        raise RuntimeError("Missing, additional or unexpected network")
    details = _docker(
        "network", "inspect", "-f", "{{.Name}} {{.Driver}} {{.Internal}}", match[1]
    )
    if details != f"{network} bridge {str(internal).lower()}":
        raise RuntimeError("Unexpected network identity or isolation")
    return stamp


def _rules(table: str, ports: tuple[int, int], ttl: int) -> str:
    # An expiring set, not a permanent drop rule. Accept established traffic,
    # including existing clients behind the Docker Desktop port forwarder.
    return f"""create table inet {table}
add set inet {table} ports {{ type inet_service; flags timeout; timeout {ttl}s; }}
add element inet {table} ports {{ {ports[0]} timeout {ttl}s, {ports[1]} timeout {ttl}s }}
add chain inet {table} inlet {{ type filter hook input priority -10; policy accept; }}
add rule inet {table} inlet tcp dport @ports tcp flags & (syn | ack) == syn counter drop
"""


def _sessions(sample: str, ports: tuple[int, int]) -> int:
    """Require evidence from both proc files and both listening endpoints."""
    headers = []
    active = 0
    expected = {f"{port:04X}" for port in ports}
    listeners = set()
    for line in sample.splitlines():
        if line.startswith("/"):
            headers.append(line)
            continue
        port, state = line.split()
        if port not in expected or not re.fullmatch("[0-9A-F]{2}", state):
            raise RuntimeError("Malformed TCP sample")
        if state == "0A":
            listeners.add(port)
        elif state != "06":  # Even a half-open session blocks the cutover.
            active += 1
    if headers != ["/proc/net/tcp local_address st", "/proc/net/tcp6 local_address st"]:
        raise RuntimeError("TCP evidence incomplete")
    if listeners != expected:
        raise RuntimeError("Listener missing on login or game port")
    return active


@dataclass(frozen=True)
class Guard:
    game_id: str
    ports: tuple[int, int]
    image: str
    stamp: str
    table: str
    deadline: float

    def _check_identity(self) -> None:
        if _identity(self.game_id, self.ports) != self.stamp:
            raise RuntimeError("Game restarted or network changed during release")

    def _nft(self, command: str) -> str:
        # No host mounts, published ports, host PID, docker socket or privileged mode.
        # The immutable container ID excludes following a replacement by name.
        name = self.table + "_" + secrets.token_hex(4)
        return _docker(
            "run",
            "--rm",
            "--name",
            name,
            "--pull=never",
            "--label",
            f"com.docker.compose.project={PROJECT}",
            "--label",
            f"com.docker.compose.service={self.table}",
            "--label",
            "com.docker.compose.oneoff=True",
            "--label",
            "canary.release.guard.target=" + self.game_id,
            "--network",
            "container:" + self.game_id,
            "--cap-drop=ALL",
            "--cap-add=NET_ADMIN",
            "--read-only",
            "--security-opt=no-new-privileges",
            self.image,
            "-nn",
            "-j",
            command,
        )

    def _connections(self) -> int:
        # Emit only local port and state. Never collect remote addresses.
        data = _docker(
            "exec",
            self.game_id,
            "awk",
            "-v",
            f"login={self.ports[0]:04X}",
            "-v",
            f"world={self.ports[1]:04X}",
            "FNR==1 {print FILENAME,$2,$4;next} "
            'NF<4 {exit 1} {split($2,a,":");if(a[2]==login || a[2]==world)print a[2],$4}',
            "/proc/net/tcp",
            "/proc/net/tcp6",
        )
        return _sessions(data, self.ports)

    def check(self, min_remaining: int = 5) -> int:
        """Return blocked SYNs only while this exact guard is still effective."""
        self._check_identity()
        queried = time.monotonic()
        rules = json.loads(self._nft(f"list table inet {self.table}"))["nftables"]
        (chain,) = (item["chain"] for item in rules if "chain" in item)
        (ports,) = (item["set"] for item in rules if "set" in item)
        (rule,) = (item["rule"] for item in rules if "rule" in item)
        elements = {e["elem"]["val"]: e["elem"]["expires"] for e in ports["elem"]}
        destination, syn_only, counter, verdict = rule["expr"]
        tcp_port = {"payload": {"protocol": "tcp", "field": "dport"}}
        tcp_flags = {"payload": {"protocol": "tcp", "field": "flags"}}
        if (
            chain["hook"] != "input"
            or chain["policy"] != "accept"
            or chain["name"] != "inlet"
            or ports["name"] != "ports"
            or set(elements) != set(self.ports)
            or rule["chain"] != "inlet"
            or destination
            != {"match": {"op": "==", "left": tcp_port, "right": "@ports"}}
            or syn_only
            != {"match": {"op": "==", "left": {"&": [tcp_flags, [2, 16]]}, "right": 2}}
            or verdict != {"drop": None}
        ):
            raise RuntimeError("Guard not intact")
        self._check_identity()
        earliest = min(self.deadline, queried + min(elements.values()))
        if not 1 <= min_remaining <= earliest - time.monotonic():
            raise RuntimeError("Barrier expired or near expiry")
        return int(counter["counter"]["packets"])

    def assert_drained(self, min_remaining: int = 10) -> None:
        """Recheck immediately before signaling shutdown. Never kick a session."""
        if self._connections() or self._connections():
            raise RuntimeError("Game or login connections in progress")
        self.check(min_remaining)

    def _release(self) -> None:
        # Normal shutdown removes the network namespace. Never join a successor.
        running = _docker("ps", "--no-trunc", "--filter", "id=" + self.game_id, "-q")
        if running == self.game_id:
            self._check_identity()
            self._nft(f"destroy table inet {self.table}")


@contextmanager
def barrier(
    game_id: str, login_port: int, game_port: int, ttl: int = 120
) -> Iterator[Guard]:
    """Close admissions on the expected QA or live game until exit or TTL."""
    image = os.environ.get(IMAGE_VAR, "")
    if not re.fullmatch("sha256:" + HEX, image) or not re.fullmatch(HEX, game_id):
        raise ValueError("Need exact helper and container IDs")
    if type(ttl) is not int or not 8 <= ttl <= 300:
        raise ValueError("TTL must be between 8 and 300 seconds")
    ports = (login_port, game_port)
    stamp = _identity(game_id, ports)
    table = "canary_drain_" + secrets.token_hex(10)
    guard = Guard(game_id, ports, image, stamp, table, time.monotonic() + ttl)
    guard._connections()
    try:
        guard._nft(_rules(table, ports, ttl))
        guard.check(min_remaining=2)
        yield guard
    finally:
        guard._release()


if __name__ == "__main__":
    print(build_helper())
