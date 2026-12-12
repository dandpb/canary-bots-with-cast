"""Private, in-memory MariaDB for one canary_it invocation."""

import os
import secrets
import shutil
import signal
import subprocess
import tempfile
import time
from contextlib import contextmanager
from pathlib import Path

# MariaDB 11.4. Use the same image for local QA and the hosted Linux runner.
IMAGE = (
    "mariadb@sha256:a794d9eb009e20de605858a11f32f63b4075cbd197c650436f0e3b457e4caed7"
)


def docker(*args: str, **options) -> str:
    return subprocess.check_output(
        ["docker", *args], text=True, timeout=180, **options
    ).strip()


@contextmanager
def test_database(root: Path):
    """Never load a developer's test.env or grant reset access to an existing DB."""
    client = shutil.which("mysql") or shutil.which("mariadb")
    if not client:
        raise RuntimeError("Install mariadb-client to load schema.sql")
    # On Windows-mounted WSL drives, MariaDB refuses the transient .cnf as
    # world-writable. Keep it on the private Linux filesystem and avoid loading
    # config.lua or tests/test.env from the operator's installation.
    with tempfile.TemporaryDirectory(prefix="canary-it-", dir="/tmp") as tmp:
        directory = Path(tmp)
        for entry in (
            "config.lua.dist",
            "data",
            "data-otservbr-global",
            "data-canary",
            "schema.sql",
        ):
            (directory / entry).symlink_to(root / entry)
        migration = Path("database/bots/25_bot_hunt_danger.sql")
        (directory / migration).parent.mkdir(parents=True)
        shutil.copyfile(root / migration, directory / migration)
        # Event scheduler tests temporarily rewrite their fixture.
        for entry in ("config", "core", "security"):
            fixture = Path("tests/fixture") / entry
            shutil.copytree(root / fixture, directory / fixture)
        with database_settings(client, root) as settings:
            yield directory, {**settings, "HOME": tmp}


def terminate(signum, frame):
    raise SystemExit(128 + signum)


@contextmanager
def database_settings(client: str, root: Path):
    password = secrets.token_hex(24)
    name = "canary-it-" + secrets.token_hex(8)
    env = dict(
        os.environ,
        MARIADB_PASSWORD=password,
        MARIADB_ROOT_PASSWORD=secrets.token_hex(24),
    )
    label = f"canary.qa.instance={name}"
    previous = signal.signal(signal.SIGTERM, terminate)
    try:
        cid = docker(
            "create",
            "--rm",
            "--name",
            name,
            "--label",
            label,
            "--label",
            "com.docker.compose.project=canary-bots-wsl",
            "--label",
            "com.docker.compose.oneoff=True",
            "--label",
            "com.docker.compose.service=quality-it",
            "--tmpfs",
            "/var/lib/mysql:rw,size=1g",
            "--publish",
            "127.0.0.1::3306",
            "-e",
            "MARIADB_USER=qa",
            "-e",
            "MARIADB_DATABASE=canary_test",
            "-e",
            "MARIADB_PASSWORD",
            "-e",
            "MARIADB_ROOT_PASSWORD",
            IMAGE,
            env=env,
        )
        docker("start", cid)
        print(f"Temporary MariaDB {name} ({cid[:12]})", flush=True)
        address = docker("port", cid, "3306/tcp")
        host, port = address.split(":")
        if host != "127.0.0.1" or not port.isdigit() or not 0 < int(port) <= 65535:
            raise RuntimeError(f"Unexpected QA port mapping: {address!r}")
        for _ in range(60):
            probe = subprocess.run(
                [
                    "docker",
                    "exec",
                    cid,
                    "healthcheck.sh",
                    "--connect",
                    "--innodb_initialized",
                ],
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
                check=False,
                timeout=10,
            )
            if probe.returncode == 0:
                break
            time.sleep(1)
        else:
            raise RuntimeError("Disposable MariaDB did not become ready")
        yield {
            "TEST_ENV_FILE": os.devnull,
            "TEST_DB_SOCKET": "",
            "TEST_DB_CLIENT": client,
            "TEST_DB_HOST": host,
            "TEST_DB_PORT": port,
            "TEST_DB_NAME": "canary_test",
            "TEST_DB_USER": "qa",
            "TEST_DB_PASSWORD": password,
            "TEST_DB_SCHEMA": str(root / "schema.sql"),
            "TEST_DB_ALLOW_RESET": "1",
        }
    finally:
        signal.signal(signal.SIGTERM, previous)
        selection = (
            "ps",
            "-aq",
            "--no-trunc",
            "--filter",
            f"label={label}",
            "--filter",
            f"name=^/{name}$",
        )
        owned = docker(*selection)
        if owned:
            docker("rm", "-f", owned)
        if docker(*selection):
            raise RuntimeError(f"Temporary database still present: {name}")
        print(f"Removed {name}", flush=True)
