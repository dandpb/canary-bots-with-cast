#!/usr/bin/env python3
"""Resolve the deployment contract into an artifact manifest for this build."""

import argparse
import hashlib
import json
import mmap
from pathlib import Path
import re
import subprocess


ROOT = Path(__file__).resolve().parents[2]
COMPATIBILITY = Path(__file__).with_name("compatibility.json")


def read(path):
    return (ROOT / path).read_text(encoding="utf-8")


def match(pattern, text, label):
    result = re.search(pattern, text, re.MULTILINE)
    if result is None:
        raise ValueError(f"Could not read {label}")
    return result.group(1)


def digest(path):
    with path.open("rb") as data:
        return hashlib.file_digest(data, "sha256").hexdigest()


def compatibility():
    spec = json.loads(COMPATIBILITY.read_text(encoding="utf-8"))
    core = read("src/core.hpp")
    protocol = int(match(r"CLIENT_VERSION\s*=\s*(\d+)", core, "client protocol"))
    schema = int(match(r"\('db_version',\s*'(\d+)'\)", read("schema.sql"), "base schema version"))
    fork = sorted(int(path.stem) for path in (ROOT / "data/migrations").glob("[0-9]*.lua"))
    if fork != list(range(1, len(fork) + 1)) or not fork:
        raise ValueError("Fork migrations must form a nonempty consecutive sequence")
    if not re.fullmatch(r"[0-9a-f]{40}", spec["otclient"]["revision"]):
        raise ValueError("OTClient must be pinned to a full commit")
    if not re.fullmatch(r"[0-9a-f]{64}", spec["map"]["sha256"]):
        raise ValueError("The map requires a SHA-256 digest")
    for file in ("config.lua.dist", "docker/.env.dist", "docker/data/start.sh"):
        if spec["map"]["url"] not in read(file):
            raise ValueError(f"Release map differs in {file}")
    overlay = read("docker/compose.bots.yml")
    wsl = read("deployment/wsl/compose.yaml")
    if f"${{MYAAC_CLIENT_VERSION:-{protocol}}}" not in overlay or not re.search(
        rf"^\s+MYAAC_CLIENT_VERSION:\s+{protocol}$", wsl, re.MULTILINE
    ):
        raise ValueError("Compose and WSL must advertise the server protocol")
    for profile, text in (("bots-compose", overlay), ("wsl", wsl)):
        population = spec["profiles"][profile]["default_bots"]
        if not re.search(rf"BOT_PLAYERS_ONLINE:-{population}\}}", text):
            raise ValueError(f"{profile} population differs from the release manifest")
    return {
        **spec,
        "protocol": protocol,
        "server_version": match(r'SERVER_RELEASE_VERSION\s*=\s*"([^"]+)"', core, "server version"),
        "schema": {"db_version": schema, "bot_schema_version": fork[-1]},
    }


def build_manifest(bin_dir, map_path):
    result = compatibility()
    revision = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip()
    map_hash = digest(map_path)
    if map_hash != result["map"]["sha256"]:
        raise ValueError(f"Map SHA-256 mismatch: {map_path}")
    engine = bin_dir / "libbot_engine.so"
    with engine.open("rb") as binary, mmap.mmap(binary.fileno(), 0, access=mmap.ACCESS_READ) as data:
        tags = set(re.findall(rb"BOTENGINE_ABI_TAG=([0-9a-f]{64})", data))
        if data.find(revision.encode("ascii")) == -1:
            raise ValueError("Bot engine was built from a different checkout")
    if len(tags) != 1:
        raise ValueError("Expected one ABI tag in libbot_engine.so")
    tag = tags.pop()
    server = bin_dir / "canary"
    with server.open("rb") as binary, mmap.mmap(binary.fileno(), 0, access=mmap.ACCESS_READ) as data:
        if data.find(tag) == -1:
            raise ValueError("Canary and libbot_engine.so have different ABI tags")
    result["canary_revision"] = revision
    result["artifacts"] = {
        "abi_tag": tag.decode("ascii"),
        "canary_sha256": digest(server),
        "bot_engine_sha256": digest(engine),
    }
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin-dir", type=Path, help="directory containing canary and libbot_engine.so")
    parser.add_argument("--map", type=Path, help="map artifact to verify")
    parser.add_argument("--output", type=Path)
    args = parser.parse_args()
    if bool(args.bin_dir) != bool(args.map):
        parser.error("--bin-dir and --map are required together")
    manifest = build_manifest(args.bin_dir, args.map) if args.bin_dir else compatibility()
    encoded = json.dumps(manifest, indent=2) + "\n"
    if args.output:
        args.output.write_text(encoded, encoding="utf-8")
    else:
        print(encoded, end="")


if __name__ == "__main__":
    main()
