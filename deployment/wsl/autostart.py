"""Recover the existing Canary containers after Docker Desktop boots."""

import json
import logging
import socket
import subprocess
import time
from logging.handlers import RotatingFileHandler
from pathlib import Path
from urllib.request import urlopen

log = logging.getLogger(__name__)
PROJECT = "canary-bots-wsl"
DOCKER = ("/usr/bin/docker", "--host", "unix:///var/run/docker.sock")
DEPENDENCIES = {
    "database": (),
    "litellm-db": (),
    "litellm-redis": (),
    "game": ("database",),
    "web": ("database",),
    "litellm": ("litellm-db", "litellm-redis"),
    "litellm-decisions": (),
    "brain": ("game",),
    "monitor-snapshot": ("brain",),
    "monitor": ("monitor-snapshot",),
    "eve": ("monitor",),
}


def docker(*args):
    return subprocess.run(
        [*DOCKER, *args], capture_output=True, text=True, timeout=35, check=False
    )


def inspect_project():
    result = docker(
        "ps",
        "-aq",
        "--filter",
        f"label=com.docker.compose.project={PROJECT}",
        "--filter",
        "label=com.docker.compose.oneoff=False",
    )
    if result.returncode:
        return {}
    ids = result.stdout.split()
    if not ids:
        return {}
    result = docker(
        "inspect",
        "--format",
        '[{{json (index .Config.Labels "com.docker.compose.service")}},'
        "{{json .Id}},{{json .HostConfig.RestartPolicy.Name}},{{json .State}}]",
        *ids,
    )
    if result.returncode:
        return {}
    containers = {}
    for line in result.stdout.splitlines():
        service, identifier, policy, state = json.loads(line)
        if service in DEPENDENCIES:
            if service in containers:
                raise ValueError("Ambiguous Compose service")
            containers[service] = (identifier, policy, state)
    return containers


GATEWAYS = {"litellm", "litellm-db", "litellm-redis", "litellm-decisions"}
LENS_SERVICES = {"lens", "clickhouse"}


def lens_enabled(services):
    """Monitor the pair when either optional container is active."""
    return any(
        service["service"] in LENS_SERVICES
        and service["state"] not in {"created", "exited"}
        for service in services
    )


# Both supported images install canary-brain. Only the rollback image has
# python; its older CLI does not implement the read-only Rust subcommands.
# Select before executing so an error cannot silently switch data sources.
WORKER_CONFIG = "/etc/canary-brain/worker.json"
# Positional arguments are the Python script followed by the Rust CLI arguments.
# Pass only the config path ($4) and optional bot id ($6) to the Python script.
WORKER_PROBE = (
    'if command -v python >/dev/null 2>&1; then exec python -IB -c "$1" "$4" "$6"; fi; '
    'shift; exec canary-brain "$@"'
)
WORKER_ROUTE = """
import json, sys
with open(sys.argv[1], "rb") as source:
    w = json.load(source)
provider = w.get("provider", "openai")
if provider not in ("openai", "native", "fake", "litellm"):
    sys.exit(1)
decisions = bool(w.get("decision2")) or any(
    "litellm-decisions" in (w.get(k) or {}).get("base_url", "")
    for k in ("gateway", "responses_gateway")
)
print(provider, int(decisions))
"""
WORKER_STATUS = """
import json, sqlite3, sys
from pathlib import Path
with open(sys.argv[1], "rb") as source:
    state = Path(json.load(source)["state_file"]).absolute()
wal, shm, journal = (Path(str(state) + suffix) for suffix in ("-wal", "-shm", "-journal"))

def version():
    if state.is_symlink() or not state.is_file() or journal.exists():
        sys.exit(1)
    stat = state.stat()
    return stat.st_dev, stat.st_ino, stat.st_ctime_ns, stat.st_size

before = version()
live = wal.exists()
if live != shm.exists():
    sys.exit(1)
# Closed WAL databases need immutable mode to avoid creating sidecars.
# A live writer may have committed records visible only through the WAL.
uri = state.as_uri() + "?mode=ro" + ("" if live else "&immutable=1")
db = sqlite3.connect(uri, uri=True, timeout=0.2)
db.executescript("PRAGMA query_only=ON; PRAGMA trusted_schema=OFF; PRAGMA temp_store=MEMORY")
row = db.execute(
    "SELECT data FROM records WHERE kind='status' AND key=?", (sys.argv[2],)
).fetchone()
db.close()
if not live and (wal.exists() or shm.exists() or version() != before):
    sys.exit(1)
item = json.loads(row[0]) if row else dict()
if not isinstance(item, dict):
    sys.exit(1)
keys = {fields!r}
print(json.dumps({{k: item[k] for k in keys if k in item}}))
"""
MONITOR_FIELDS = (
    "position",
    "objective",
    "state",
    "health",
    "potions",
    "xp",
    "level",
    "objective_defeats",
    "last_observation",
    "eligible",
)
DIGEST_FIELDS = MONITOR_FIELDS + ("kills", "target", "waypoint", "script")


def route_probe():
    return [
        "sh",
        "-c",
        WORKER_PROBE,
        "sh",
        WORKER_ROUTE,
        "route",
        "--config",
        WORKER_CONFIG,
    ]


def status_probe(bot, fields):
    return [
        "sh",
        "-c",
        WORKER_PROBE,
        "sh",
        WORKER_STATUS.format(fields=fields),
        "bot-status",
        "--config",
        WORKER_CONFIG,
        "--bot",
        str(bot),
    ]


def monitored_services(services, run):
    """Leave unknown routes under supervision. Only omit inactive optional proxies."""
    brains = [
        s for s in services if s["service"] == "brain" and s["state"] == "running"
    ]
    if len(brains) != 1:
        return services, True
    out, _, code = run(
        ["docker", "exec", brains[0]["container"], *route_probe()],
        timeout=5,
    )
    if code or out.strip() not in {
        "openai 0",
        "openai 1",
        "native 0",
        "fake 0",
        "litellm 0",
    }:
        return services, True
    probe = out.strip() == "litellm 0"
    optional = {"litellm-decisions"} if probe else GATEWAYS
    return [
        s
        for s in services
        if s["service"] not in optional or s["state"] not in {"created", "exited"}
    ], probe


def required_services(containers):
    required = set(DEPENDENCIES)
    if "brain" not in containers:
        return required
    identifier, _, state = containers["brain"]
    if state["Status"] != "running":
        return required - GATEWAYS
    # The worker may use a cutover override. Inspect its actual mounted config
    # without copying credentials, bot rosters or endpoint URLs into the logs.
    result = docker("exec", identifier, *route_probe())
    if result.returncode:
        raise ValueError("Worker configuration unavailable")
    provider, decisions = result.stdout.split()
    if decisions not in ("0", "1"):
        raise ValueError("Unknown worker route")
    if provider in ("openai", "native", "fake"):
        return required - GATEWAYS
    if provider != "litellm":
        raise ValueError("Unknown worker provider")
    return required if decisions == "1" else required - {"litellm-decisions"}


def recover_boot_failure(identifier, policy, state):
    # Docker records a start error for failed mounts and runtime setup. A clean
    # manual stop has no start error and stays stopped under unless-stopped.
    if policy not in ("unless-stopped", "always"):
        return False
    if state["Status"] not in ("created", "exited") or not state["Error"]:
        return False
    result = docker("start", identifier)
    if result.returncode:
        log.warning("Docker start failed with exit %d", result.returncode)
    return result.returncode == 0


def endpoints_ready():
    try:
        with urlopen("http://127.0.0.1:8080/login.php", timeout=5) as response:
            if response.status != 200:
                return False
        with socket.create_connection(("127.0.0.1", 7172), timeout=5) as connection:
            return bool(connection.recv(1024))
    except OSError:
        return False


def main():
    log_file = Path(__file__).with_name("startup.log")
    logging.basicConfig(
        level=logging.INFO,
        format="%(asctime)s %(levelname)s %(message)s",
        handlers=[RotatingFileHandler(log_file, maxBytes=256_000, backupCount=2)],
    )
    return wait_until_ready()


def wait_until_ready(timeout=30 * 60):
    log.info("Waiting for Docker Desktop and %s", PROJECT)
    deadline = time.monotonic() + timeout
    previous = None
    states = {}
    while time.monotonic() < deadline:
        try:
            containers = inspect_project()
            required = required_services(containers)
            ready = set()
            for service, dependencies in DEPENDENCIES.items():
                if service not in containers or service not in required:
                    continue
                identifier, policy, state = containers[service]
                healthy = state["Health"]["Status"] if "Health" in state else "ready"
                if state["Status"] == "running" and healthy in ("healthy", "ready"):
                    ready.add(service)
                elif all(
                    dependency in ready for dependency in dependencies
                ) and recover_boot_failure(identifier, policy, state):
                    log.info(
                        "Started %s after Docker reported a startup error", service
                    )
            states = {
                service: container[2]["Status"] if service not in ready else "ready"
                for service, container in containers.items()
            }
            if previous != states:
                missing = sorted(required - ready)
                log.info("Waiting for %s", missing or "protocol checks")
                previous = states
            if ready == required and endpoints_ready():
                with urlopen("http://127.0.0.1:8091/", timeout=5) as response:
                    if response.status == 200:
                        log.info(
                            "All %d services ready. Login and game protocol responded.",
                            len(ready),
                        )
                        return 0
        except (OSError, subprocess.TimeoutExpired, ValueError) as error:
            if previous != type(error):
                log.warning("Transient check failed: %s", type(error).__name__)
                previous = type(error)
        time.sleep(5)
    log.error("Startup deadline reached. Last service states: %s", states)
    return 1


if __name__ == "__main__":
    raise SystemExit(main())
