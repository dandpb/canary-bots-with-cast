"""Summarize a private canary-observe run without writing to its database."""

import argparse
import json
import sqlite3
import time
from collections import Counter
from contextlib import closing
from pathlib import Path


def report(db: sqlite3.Connection, now: int) -> dict:
    version, start, stop, replay = db.execute("SELECT * FROM window").fetchone()
    if version != 1:
        raise ValueError("unknown observation format")
    slots = set()
    errors: Counter[str] = Counter()
    segments: list[dict] = []
    snapshots = 0
    last = None
    cursor = None
    final = False
    for slot, raw in db.execute("SELECT slot,data FROM samples ORDER BY slot"):
        cursor = slot
        row = json.loads(raw)
        if slot == stop:
            final = True
        else:
            slots.add(slot)
        errors.update(row["errors"].keys())
        snap = row.get("snapshot")
        if snap:
            snapshots += 1
            for field in ("matches", "ledger_ok"):
                if not snap[field]:
                    errors[field] += 1
            if snap["old_pending"]:
                errors["old_pending"] += 1
        brain = row.get("services", {}).get("brain")
        if brain:
            identity = {k: brain[k] for k in ("id", "image", "revision", "boot")}
            if (
                not segments
                or segments[-1]["brain"] != identity
                or last is None
                or slot - last > 60
            ):
                segments.append({"brain": identity, "first": slot, "samples": 0})
            segments[-1]["last"] = slot
            segments[-1]["samples"] += 1
            for name, service in row["services"].items():
                if service["health"] != "healthy":
                    errors[f"health.{name}"] += 1
        last = slot if brain else None
    missing = sorted(set(range(start, min(stop, now + 1), 60)) - slots)
    gaps: list[list[int]] = []
    for slot in missing:
        if gaps and gaps[-1][1] == slot:
            gaps[-1][1] = min(stop, slot + 60)
        else:
            gaps.append([slot, min(stop, slot + 60)])
    calls, spent, pending = db.execute(
        "SELECT count(*),coalesce(sum(spent),0),count(*)-count(spent) FROM calls"
    ).fetchone()
    return {
        "format": version,
        "start": start,
        "end": stop,
        "replay": bool(replay),
        "last_slot": cursor if not replay else None,
        "minutes_sampled": len(slots) if not replay else None,
        "gaps": gaps if not replay else None,
        "closing_sample": final,
        "complete": bool(
            not replay and final and not gaps and not errors and snapshots
        ),
        "errors": dict(errors),
        "segments": segments,
        "snapshots": snapshots,
        "archive": {"calls": calls, "spent": spent, "pending": pending}
        if snapshots
        else None,
    }


def read(directory: Path) -> dict:
    uri = (directory / "metrics.db").resolve().as_uri() + "?mode=ro"
    with closing(sqlite3.connect(uri, uri=True)) as db:
        db.execute("PRAGMA trusted_schema=OFF")
        db.execute("PRAGMA query_only=ON")
        db.execute("BEGIN")
        return report(db, int(time.time()))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    print(json.dumps(read(parser.parse_args().directory), indent=2))
