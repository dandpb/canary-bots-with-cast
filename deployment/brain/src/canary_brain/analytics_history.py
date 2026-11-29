"""Dedicated, bounded observation history for the game monitor."""

import sqlite3
import threading
from collections.abc import Iterable
from contextlib import closing
from pathlib import Path
from typing import Any, Literal, NamedTuple

Source = Literal["brain", "map"]
INTERVAL: dict[Source, int] = {"brain": 10, "map": 60}
RETENTION: dict[Source, int] = {"brain": 4 * 3600, "map": 24 * 3600}
_APPLICATION_ID = 0x43414E4D  # CANM
_SCHEMA_VERSION = 1


class Sample(NamedTuple):
    bot: str
    at: float
    position: tuple[int, int, int]
    xp: int | None = None
    health: int | None = None
    objective: str | None = None
    defeats: int | None = None


class TrajectoryHistory:
    """Stores public point fields in a monitor-owned database."""

    def __init__(self, path: Path) -> None:
        if path.is_symlink():
            raise ValueError("history database must not be a symlink")
        self.path = path.resolve()
        self._lock = threading.Lock()
        self._last_map_slot = self._next_prune = 0
        with closing(self._connect()) as db, db:
            app = db.execute("PRAGMA application_id").fetchone()[0]
            version = db.execute("PRAGMA user_version").fetchone()[0]
            if app == _APPLICATION_ID and version == _SCHEMA_VERSION:
                return
            if app or version or db.execute("SELECT 1 FROM sqlite_master").fetchone():
                raise ValueError("history path is an unrelated SQLite database")
            db.execute("PRAGMA journal_mode=WAL")
            db.execute("BEGIN IMMEDIATE")
            db.execute(f"PRAGMA application_id={_APPLICATION_ID}")
            db.execute(f"PRAGMA user_version={_SCHEMA_VERSION}")
            db.execute(
                """CREATE TABLE points (
                    source TEXT NOT NULL, bot TEXT NOT NULL, slot INTEGER NOT NULL,
                    at REAL NOT NULL, x INTEGER NOT NULL, y INTEGER NOT NULL,
                    z INTEGER NOT NULL, xp INTEGER, health INTEGER, objective TEXT,
                    defeats INTEGER, PRIMARY KEY (source,bot,slot)
                ) WITHOUT ROWID"""
            )
            db.execute("CREATE INDEX points_expiration ON points (source,slot)")

    def _connect(self) -> sqlite3.Connection:
        db = sqlite3.connect(self.path, timeout=0.25)
        db.execute("PRAGMA synchronous=NORMAL")
        return db

    def capture(
        self,
        now: float,
        brain: Iterable[Sample],
        map_at: float | None,
        world_map: Iterable[Sample],
    ) -> None:
        with self._lock:
            map_slot = int(map_at) // INTERVAL["map"] if map_at is not None else 0
            with closing(self._connect()) as db, db:
                self._insert(db, "brain", brain)
                if map_slot > self._last_map_slot:
                    self._insert(db, "map", world_map)
                if now >= self._next_prune:
                    for source, lifetime in RETENTION.items():
                        expire = int(now - lifetime) // INTERVAL[source]
                        db.execute(
                            "DELETE FROM points WHERE source=? AND slot<?",
                            (source, expire),
                        )
            self._last_map_slot = max(self._last_map_slot, map_slot)
            if now >= self._next_prune:
                self._next_prune = int(now) + 300

    @staticmethod
    def _insert(
        db: sqlite3.Connection, source: Source, samples: Iterable[Sample]
    ) -> None:
        db.executemany(
            "INSERT OR IGNORE INTO points VALUES (?,?,?,?,?,?,?,?,?,?,?)",
            (
                (
                    source,
                    sample.bot,
                    int(sample.at) // INTERVAL[source],
                    sample.at,
                    *sample.position,
                    sample.xp,
                    sample.health,
                    sample.objective,
                    sample.defeats,
                )
                for sample in samples
            ),
        )

    def points(self, source: Source, bot: str, now: float) -> list[dict[str, Any]]:
        limit = RETENTION[source] // INTERVAL[source] + 1
        with closing(self._connect()) as db:
            rows = db.execute(
                """SELECT at,x,y,z,xp,health,objective,defeats FROM points
                    WHERE source=? AND bot=? AND slot>=? AND at>=? AND at<=?
                    ORDER BY slot LIMIT ?""",
                (
                    source,
                    bot,
                    int(now - RETENTION[source]) // INTERVAL[source],
                    now - RETENTION[source],
                    now + 1,
                    limit,
                ),
            ).fetchall()
        return [
            {
                "at": at,
                "position": (x, y, z),
                "xp": xp,
                "health": health,
                "objective": objective,
                "defeats": defeats,
            }
            for at, x, y, z, xp, health, objective, defeats in rows
        ]
