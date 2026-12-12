"""Publish consistent, read-only SQLite snapshots for the operator monitor."""

import argparse
import json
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


def volume_source(root: Path, name: object) -> Path | None:
    if not isinstance(name, str) or not name or "\0" in name:
        return None
    relative = Path(name)
    if relative.is_absolute() or ".." in relative.parts or not relative.parts:
        return None
    source = root / relative
    try:
        if source.is_symlink() or not source.resolve().is_relative_to(root):
            return None
    except (OSError, RuntimeError):
        return None
    return source


def configured_sources(root: Path, manifest: Path) -> tuple[Path | None, Path | None]:
    try:
        with manifest.open("rb") as infile:
            raw = infile.read(65537)
        data = json.loads(raw) if len(raw) <= 65536 else None
    except (ValueError, OSError):
        return None, None
    if not isinstance(data, dict) or data.get("version") != 1:
        return None, None
    return (
        volume_source(root, data.get("state_file")),
        volume_source(root, data.get("budget_file")),
    )


def publish_snapshots(source: Path, target: Path, manifest: Path, ledger: Path) -> None:
    """Publish gameplay first. Withdraw any previous ledger on a failed refresh."""
    root = source.parent.resolve()
    if (
        ledger.parent.resolve() != target.parent.resolve()
        or ledger.resolve() == target.resolve()
        or target.parent.resolve().is_relative_to(root)
    ):
        raise ValueError("use distinct files on a separate snapshot volume")
    state, budget = configured_sources(root, manifest)
    try:
        # Legacy installations can still show gameplay before --prepare runs.
        # Only an explicit pair from the current manifest can supply spending.
        snapshot(state or source, target)
        if state is None or budget is None:
            raise ValueError("missing monitor database mapping")
        if state == budget:
            # An atomic link shares the exact same read-only copy, including WAL.
            with tempfile.TemporaryDirectory(dir=ledger.parent) as directory:
                link = Path(directory) / "ledger"
                link.hardlink_to(target)
                os.replace(link, ledger)
        else:
            snapshot(budget, ledger)
    except (OSError, ValueError, sqlite3.Error):
        ledger.unlink(missing_ok=True)
        raise


def main() -> None:
    parser = argparse.ArgumentParser(
        description="Publicar uma cópia SQLite para o monitor"
    )
    parser.add_argument("source", type=Path)
    parser.add_argument("target", type=Path)
    parser.add_argument(
        "--sources", type=Path, help="Mapa de arquivos preparado no WSL"
    )
    parser.add_argument("--ledger", type=Path, help="Destino da cópia de gastos")
    args = parser.parse_args()
    if (args.sources is None) != (args.ledger is None):
        parser.error("--sources e --ledger devem ser informados juntos")
    healthy = None
    while True:
        try:
            if args.sources is None:
                snapshot(args.source, args.target)
            else:
                publish_snapshots(args.source, args.target, args.sources, args.ledger)
            if not healthy:
                print("Cópia do Brain disponível.", flush=True)
            healthy = True
        except (OSError, ValueError, sqlite3.Error) as error:
            if healthy is not False:
                print(
                    f"Cópia do Brain incompleta ({type(error).__name__}).", flush=True
                )
            healthy = False
        time.sleep(INTERVAL)


if __name__ == "__main__":
    main()
