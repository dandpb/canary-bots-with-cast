#!/usr/bin/env python3
"""Boot a disposable bots Compose stack, exercise its services, and verify persistence."""

import argparse
import json
import math
import os
from pathlib import Path
import re
import socket
import statistics
import subprocess
import tempfile
import time
from urllib.error import URLError
from urllib.request import Request, urlopen
from uuid import uuid4

from manifest import ROOT, compatibility, digest


LEGACY_REVISION = "de1d06f4bef0e65982cd8e49f0127ad3bc743c22"
GAME_PORT = 17172
WEB_URL = "http://127.0.0.1:18080"
LOGIN_URL = "http://127.0.0.1:18088/login"
PLAYER = "Rook Noob 1"
LOAD_POLL_SECONDS = 5


def wait_for(label, probe, timeout=180):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        try:
            result = probe()
            if result:
                return result
        except (OSError, URLError, KeyError, ValueError):
            pass
        time.sleep(2)
    raise RuntimeError(f"Timed out waiting for {label}")


def http_login(url, email, password, protocol):
    request = Request(
        url,
        data=json.dumps({"type": "login", "email": email, "password": password, "clientversion": str(protocol)}).encode(),
        headers={"Content-Type": "application/json"},
    )
    with urlopen(request, timeout=5) as response:
        return json.load(response)["playdata"]


def validate_world(payload):
    assert {(world["externaladdress"], world["externalport"]) for world in payload["worlds"]} == {
        ("127.0.0.1", GAME_PORT)
    }, "Login advertises the wrong game endpoint"


def latency_summary(samples):
    ordered = sorted(samples)
    return {
        "samples": len(ordered),
        "p50_ms": statistics.median(ordered),
        "p95_ms": ordered[math.ceil(len(ordered) * .95) - 1],
        "max_ms": ordered[-1],
    } if ordered else None


def last_player_save(log):
    saves = re.findall(r"Server saved (\d+) players in (\d+(?:\.\d+)?) milliseconds", log)
    assert saves and "SHUTDOWN_SAVE_FAILED" not in log, "Canary did not finish saving"
    players, milliseconds = saves[-1]
    return {"saved_players": int(players), "player_save_ms": float(milliseconds)}


def player_latency(trace, start_ms, end_ms):
    samples = []
    with trace.open(encoding="utf-8") as stream:
        for line in stream:
            if not line.endswith("\n"):
                break  # The client may still be writing its last event.
            event = json.loads(line)
            if not start_ms <= event["ts"] <= end_ms:
                continue
            if event["k"] in {"game_end", "conn_error"}:
                raise RuntimeError(f"Player connection ended during the load window: {event['k']}")
            ping = event.get("ping")
            if event["k"] == "stat" and type(ping) in (int, float) and ping >= 0:
                samples.append(ping)
    if not samples:
        raise RuntimeError(f"No in-game ping samples in the load window: {trace}")
    return latency_summary(samples)


def legacy_schema(path):
    def old_source(name):
        return subprocess.check_output(["git", "show", f"{LEGACY_REVISION}:{name}"], cwd=ROOT)

    migration = """
logger = {info = function() end, error = function() end}
db = {query = function(sql) io.write(sql, ';\\n'); return true end}
assert(loadfile(arg[1]))()
assert(onUpdateDatabase() ~= false)
"""
    path.write_bytes(old_source("schema.sql"))
    with path.open("ab") as output:
        for version in (62, 63, 64):
            script = path.parent / f"legacy-{version}.lua"
            script.write_bytes(old_source(f"data-otservbr-global/migrations/{version}.lua"))
            subprocess.run(["lua5.1", "-", str(script)], input=migration.encode(), stdout=output, check=True)
        output.write(b"\nUPDATE server_config SET value='64' WHERE config='db_version';\n")


class Stack:
    def __init__(self, directory, image, map_path, population):
        self.directory = directory
        self.population = population
        self.protocol = compatibility()["protocol"]
        self.project = f"canary-release-qa-{uuid4().hex[:12]}"
        self.env = {
            key: value for key, value in os.environ.items()
            if not key.startswith(("COMPOSE_", "CANARY_", "LOGIN_", "MYAAC_"))
        }
        settings = {
            "CANARY_BOTS_IMAGE": image, "CANARY_BOT_PLAYERS_ONLINE": str(population),
            "CANARY_TEST_ACCOUNTS": "true", "CANARY_SERVER_IP": "127.0.0.1",
            "CANARY_GAME_PORT": str(GAME_PORT), "LOGIN_HTTP_PORT": "18088",
            "MYAAC_HTTP_PORT": "18080", "MYAAC_SITE_URL": WEB_URL, "CANARY_QA_MAP": str(map_path),
        }
        self.env.update(settings)
        env_file = directory / ".env"
        env_file.touch()
        self.command = [
            "docker", "compose", "-p", self.project, "--env-file", str(env_file),
            "-f", str(ROOT / "docker/docker-compose.yml"),
            "-f", str(ROOT / "docker/compose.bots.yml"), "-f", str(ROOT / "deployment/release-validation/compose.qa.yml"),
        ]

    def run(self, *args, capture=False, check=True, timeout=240):
        return subprocess.run(
            [*self.command, *args], cwd=ROOT, env=self.env, check=check,
            text=True, stdout=subprocess.PIPE if capture else None, timeout=timeout,
        ).stdout

    def sql(self, statement):
        return self.run(
            "exec", "-T", "db", "sh", "-ec",
            'MYSQL_PWD="$MARIADB_PASSWORD" mariadb -u "$MARIADB_USER" -D "$MARIADB_DATABASE" -NB -e "$1"',
            "canary-qa", statement, capture=True,
        ).strip()

    def boot(self, upgrade):
        if upgrade:
            path = self.directory / "legacy.sql"
            legacy_schema(path)
            override = self.directory / "upgrade.json"
            override.write_text(json.dumps({"services": {"db": {"volumes": [
                f"{path}:/canary-db-init/00-schema.sql:ro",
            ]}}}), encoding="utf-8")
            self.command.extend(("-f", str(override)))
        self.run("config", "--quiet")
        self.run("up", "-d", "--wait", "--wait-timeout", "180", "db")
        if upgrade:
            assert self.sql("SELECT value FROM server_config WHERE config='db_version'") == "64"
            assert self.sql("SELECT COUNT(*) FROM information_schema.COLUMNS WHERE TABLE_SCHEMA=DATABASE() "
                            "AND TABLE_NAME='players' AND COLUMN_NAME='expert_pvp_mode'") == "0"
        # The fresh seed has a position of (0, 0, 0), which the server resolves to the temple.
        # Give the checkpoint a real tile on the pinned map and a nonzero bank balance.
        self.sql(f"UPDATE players SET posx=32069, posy=31901, posz=6, balance=12345 WHERE name='{PLAYER}'")
        checkpoint = self.player()
        assert checkpoint, "Expected the ordinary test character before starting Canary"
        self.run("up", "-d", "--build", timeout=600)
        self.ready()
        current = self.player()
        assert current == checkpoint, f"Player changed during startup or schema migration: {checkpoint!r} -> {current!r}"

    def player(self):
        return self.sql(
            f"SELECT id,experience,balance,posx,posy,posz FROM players WHERE name='{PLAYER}'"
        )

    def online_player(self):
        # The website's players_online table is synchronized periodically.
        # A short load test needs the game's immediate login and logout events.
        events = re.findall(
            rf"\] {re.escape(PLAYER)} has logged (in|out)\b", self.server_log()
        )
        return bool(events) and events[-1] == "in"

    def server_log(self):
        return self.run("logs", "--no-color", "server", capture=True)

    def roster(self):
        return self.sql(
            "SELECT p.name FROM bot_active_players b JOIN players p ON p.id=b.player_id ORDER BY p.name"
        ).splitlines()

    def ready(self, prior_log=""):
        marker = f"[BOT_BATCH] completed {self.population}/{self.population}; loaded={self.population}"
        prior_completions = prior_log.count(marker)
        wait_for(
            f"all {self.population} bots", lambda: self.server_log().count(marker) > prior_completions,
            timeout=max(300, self.population * 2),
        )
        schema = compatibility()["schema"]
        assert self.sql("SELECT value FROM server_config WHERE config='bot_schema_version'") == str(schema["bot_schema_version"])
        assert self.sql("SELECT value FROM server_config WHERE config='db_version'") == str(schema["db_version"])
        roster = self.roster()
        assert len(roster) == len(set(roster)) == self.population, roster
        wait_for("regular login", self.login)
        wait_for("cast directory", lambda: self.cast(roster))
        with socket.create_connection(("127.0.0.1", GAME_PORT), timeout=5) as connection:
            assert connection.recv(128), "No challenge from the game connection"
        print(f"Ready: regular HTTP login, TCP challenge and the same {len(roster)} bots in SQL and MyAAC", flush=True)
        return roster

    def login(self):
        payload = http_login(LOGIN_URL, "@test1", "test", self.protocol)
        validate_world(payload)
        return PLAYER in (entry["name"] for entry in payload["characters"])

    def cast(self, roster):
        payload = http_login(WEB_URL + "/login.php", "@cast", "", self.protocol)
        validate_world(payload)
        return sorted(entry["name"] for entry in payload["characters"]) == sorted(roster)

    def bot_command(self, command):
        assert command in {"reload", "perfstat", "perfreset"}
        command_id = self.sql(
            f"INSERT INTO bot_commands (bot_name,command) VALUES ('_global','{command}'); SELECT LAST_INSERT_ID()"
        )
        assert command_id.isdecimal()
        result = wait_for(command, lambda: self.sql(
            f"SELECT HEX(result) FROM bot_commands WHERE id={command_id} AND processed=1"
        ))
        return bytes.fromhex(result).decode("utf-8")

    def reload(self, roster):
        start = time.monotonic()
        result = self.bot_command("reload")
        assert result == f"reload complete; preserved {self.population} roster entries", result
        assert self.roster() == roster and self.cast(roster), "Reload changed the roster"
        return round((time.monotonic() - start) * 1000, 2)

    def stop_and_restart(self, roster):
        checkpoint = self.player()
        assert int(self.sql("SELECT COUNT(*) FROM tile_store")) > 0
        start = time.monotonic()
        self.run("stop", "server")
        elapsed = round((time.monotonic() - start) * 1000, 2)
        container = self.run("ps", "--all", "--quiet", "server", capture=True).strip()
        exit_code = subprocess.check_output(
            ["docker", "inspect", "--format", "{{.State.ExitCode}}", container], env=self.env, text=True,
        ).strip()
        assert exit_code == "0", "Canary did not finish its normal shutdown"
        prior_log = self.server_log()
        save = last_player_save(prior_log)
        assert self.player() == checkpoint, "Save changed the player checkpoint"
        # In-game activity may legitimately change house tiles before shutdown.
        house_snapshot = "SELECT COUNT(*), BIT_XOR(CRC32(CONCAT(house_id, ':', HEX(data)))) FROM tile_store"
        saved_tiles = self.sql(house_snapshot)
        tile_count = int(saved_tiles.split("\t")[0])
        assert tile_count > 0, "No house tile rows remained after save"
        self.run("start", "server")
        assert self.ready(prior_log) == roster
        assert self.player() == checkpoint and self.sql(house_snapshot) == saved_tiles, "Restart changed the saved checkpoint"
        return {"graceful_stop_ms": elapsed, "saved_house_tiles": tile_count, **save}

    def measure(self, seconds, client_trace):
        if client_trace:
            print(f"Sign in and play on {LOGIN_URL} before the {self.population}-bot sample", flush=True)
            wait_for("the ordinary test player in the world", self.online_player, timeout=600)
        assert json.loads(self.bot_command("perfreset"))["ok"]
        elapsed = time.monotonic()
        start_ms = time.time() * 1000
        observations = []
        while time.monotonic() - elapsed < seconds:
            start = time.monotonic()
            assert self.login(), "Ordinary login stopped working during load"
            login_ms = round((time.monotonic() - start) * 1000, 2)
            stats = json.loads(self.bot_command("perfstat"))
            observations.append({"http_login_ms": login_ms, **stats})
            if client_trace and not stats["gauges"]["real_players"]:
                raise RuntimeError("No human player was connected during the sample")
            time.sleep(LOAD_POLL_SECONDS)
        assert observations and observations[-1]["ticks"] > 0
        result = {
            "seconds": round(time.monotonic() - elapsed, 2), "samples": observations,
            "window_start_epoch_ms": round(start_ms),
            "http_login": latency_summary([point["http_login_ms"] for point in observations]),
            "in_game_ping": player_latency(client_trace, start_ms, time.time() * 1000) if client_trace else None,
        }
        if client_trace:
            print("Log out before the save and restart checkpoint", flush=True)
            wait_for("player logout", lambda: not self.online_player(), timeout=600)
        return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--image", required=True, help="locally built Canary image")
    parser.add_argument("--map", required=True, type=Path)
    parser.add_argument("--output", required=True, type=Path, help="directory for JSON results and diagnostic logs")
    parser.add_argument("--scenario", choices=("fresh", "upgrade", "load"), required=True)
    parser.add_argument("--populations", type=int, nargs="+", default=[10, 50, 500])
    parser.add_argument("--seconds", type=int, default=120)
    parser.add_argument("--client-trace", type=Path, help="live tools/bottest cli-p1.ndjson for in-game ping")
    args = parser.parse_args()
    if args.seconds < 30 or not all(0 < n <= 997 for n in args.populations):
        parser.error("Use at least 30 seconds per sample and populations from 1 to 997")
    if args.client_trace and args.scenario != "load":
        parser.error("--client-trace requires the load scenario")
    if digest(args.map) != compatibility()["map"]["sha256"]:
        parser.error("Map does not match the release SHA-256")
    args.output.mkdir(parents=True, exist_ok=True)
    populations = args.populations if args.scenario == "load" else [10]
    for population in populations:
        label = f"{args.scenario}-{population}"
        with tempfile.TemporaryDirectory(prefix="canary-release-qa-") as temporary:
            stack = Stack(Path(temporary), args.image, args.map.resolve(), population)
            try:
                stack.boot(upgrade=args.scenario == "upgrade")
                roster = stack.roster()
                measurements = stack.measure(args.seconds, args.client_trace) if args.scenario == "load" else None
                result = {
                    "scenario": args.scenario, "bots": population, "roster": roster,
                    "measurements": measurements, "reload_command_round_trip_ms": stack.reload(roster),
                    **stack.stop_and_restart(roster),
                }
                (args.output / f"{label}.json").write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
            finally:
                try:
                    (args.output / f"{label}.log").write_text(
                        stack.run("logs", "--no-color", capture=True, check=False) or "", encoding="utf-8"
                    )
                finally:
                    stack.run("down", "-v", check=False)


if __name__ == "__main__":
    main()
