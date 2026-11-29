"""Publish consistent, read-only SQLite snapshots for the operator monitor."""

import argparse
import os
import sqlite3
import tempfile
import time
from contextlib import closing, suppress
from pathlib import Path

INTERVAL = 8


def snapshot(source: Path, target: Path) -> None:
    if source.resolve() == target.resolve():
        raise ValueError("snapshot target must differ from source")
    with tempfile.NamedTemporaryFile(dir=target.parent, delete=False) as output:
        temporary = Path(output.name)
    deadline = time.monotonic() + 3

    def progress(status: int, remaining: int, total: int) -> None:
        if status != sqlite3.SQLITE_DONE and time.monotonic() > deadline:
            raise TimeoutError("snapshot timed out")

    source_uri = source.resolve().as_uri() + "?mode=ro"
    try:
        with (
            closing(sqlite3.connect(source_uri, uri=True, timeout=0.5)) as reader,
            closing(sqlite3.connect(temporary)) as copy,
        ):
            reader.execute("PRAGMA query_only=ON")
            reader.backup(copy, pages=256, progress=progress, sleep=0.05)
            # A read-only mount can open the snapshot without WAL sidecars.
            copy.execute("PRAGMA journal_mode=DELETE")
        os.replace(temporary, target)
    finally:
        with suppress(FileNotFoundError):
            temporary.unlink()


def main() -> None:
    parser = argparse.ArgumentParser(
        description="Publicar uma cópia SQLite para o monitor"
    )
    parser.add_argument("source", type=Path)
    parser.add_argument("target", type=Path)
    args = parser.parse_args()
    healthy = False
    while True:
        try:
            snapshot(args.source, args.target)
            if not healthy:
                print("Cópia do Brain disponível.", flush=True)
            healthy = True
        except (OSError, sqlite3.Error) as error:
            if healthy or not args.target.exists():
                print(
                    f"Cópia do Brain indisponível ({type(error).__name__}).", flush=True
                )
            healthy = False
        time.sleep(INTERVAL)


if __name__ == "__main__":
    main()
