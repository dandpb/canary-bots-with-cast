import sqlite3
from contextlib import closing
from pathlib import Path

import pytest

from canary_brain.monitor_snapshot import snapshot


def test_snapshot_includes_committed_wal_and_preserves_previous_copy(
    tmp_path: Path,
) -> None:
    source = tmp_path / "brain.sqlite3"
    target = tmp_path / "snapshot.sqlite3"
    with closing(sqlite3.connect(source)) as writer:
        writer.execute("PRAGMA journal_mode=WAL")
        writer.execute("CREATE TABLE decisions (text TEXT)")
        writer.execute("INSERT INTO decisions VALUES ('first')")
        writer.commit()
        snapshot(source, target)
        with closing(sqlite3.connect(target.as_uri() + "?mode=ro", uri=True)) as prior:
            assert prior.execute("PRAGMA journal_mode").fetchone() == ("delete",)
            assert prior.execute("SELECT text FROM decisions").fetchall() == [
                ("first",)
            ]
            writer.execute("INSERT INTO decisions VALUES ('second')")
            writer.commit()
            snapshot(source, target)
            assert prior.execute("SELECT text FROM decisions").fetchall() == [
                ("first",)
            ]
    with closing(sqlite3.connect(target.as_uri() + "?mode=ro", uri=True)) as current:
        assert current.execute("SELECT text FROM decisions").fetchall() == [
            ("first",),
            ("second",),
        ]
    with pytest.raises(sqlite3.OperationalError):
        snapshot(tmp_path / "missing.sqlite3", target)
    assert target.is_file()
