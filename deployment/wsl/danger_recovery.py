"""Render SQL for reviewed snapshots from a pre-migration bot danger archive.

Offline only. Run the resulting transaction with the game stopped, after migration 25.
Never replay raw events alongside their cumulative snapshot.
"""

import argparse
import json
from pathlib import Path

TTL = 7 * 24 * 60 * 60
LIMITS = {
    "script_id": (1, 2**32 - 1),
    "pos_x": (0, 65535),
    "pos_y": (0, 65535),
    "pos_z": (0, 15),
    "radius": (1, 255),
    "min_party": (2, 255),
    "score": (1, 100),
    "deaths": (0, 2**32 - 1),
    "near_deaths": (0, 2**32 - 1),
    "last_seen": (1, 2**63 - 1 - TTL),
}


def render(archive):
    rows = archive.get("latest") if isinstance(archive, dict) else None
    if not isinstance(rows, list) or not rows:
        raise ValueError("Expected a nonempty list of reviewed snapshots in latest")
    statements = [
        "START TRANSACTION;",
        "SET @cutoff = UNIX_TIMESTAMP();",
        "SELECT COUNT(*) INTO @before FROM bot_hunt_danger FOR UPDATE;",
    ]
    keys = set()
    for row in rows:
        if not isinstance(row, dict) or row.keys() != LIMITS.keys():
            raise ValueError("Expected exactly the danger snapshot fields")
        for name, (low, high) in LIMITS.items():
            value = row[name]
            if type(value) is not int or not low <= value <= high:
                raise ValueError(f"Invalid {name}")
        key = tuple(row[k] for k in ("script_id", "pos_x", "pos_y", "pos_z"))
        if key in keys or not (row["deaths"] or row["near_deaths"]):
            raise ValueError("Duplicate centre or missing event")
        keys.add(key)
        script, x, y, z = key
        last = row["last_seen"]
        values = ", ".join(str(row[name]) for name in LIMITS)
        # Preserve existing centres, even if older. Nearby active zones need
        # manual reconciliation, not two cumulative records for the same area.
        statements.append(f"""INSERT INTO bot_hunt_danger ({", ".join(LIMITS)}, expires_at)
SELECT {values}, {last + TTL} FROM DUAL
WHERE {last} <= @cutoff AND {last + TTL} > @cutoff
AND NOT EXISTS (
    SELECT 1 FROM bot_hunt_danger WHERE script_id = {script} AND pos_z = {z}
    AND ((pos_x = {x} AND pos_y = {y}) OR (expires_at > @cutoff
        AND ABS(CAST(pos_x AS SIGNED) - {x}) <= GREATEST(radius, {row["radius"]}) + 4
        AND ABS(CAST(pos_y AS SIGNED) - {y}) <= GREATEST(radius, {row["radius"]}) + 4))
);""")
    statements.extend(
        ["SELECT COUNT(*) - @before AS inserted FROM bot_hunt_danger;", "COMMIT;"]
    )
    return "\n".join(statements)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    print(render(json.loads(parser.parse_args().archive.read_text(encoding="utf-8"))))
