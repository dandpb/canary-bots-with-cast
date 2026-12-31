"""Exercise world save and route primitives independently of the game binary."""

from pathlib import Path
import shutil
import sqlite3
import subprocess

import pytest

ROOT = Path(__file__).resolve().parents[2]


@pytest.mark.parametrize("source", ["reach_grid.cpp", "world_save.cpp"])
def test_world_save_routes(tmp_path, source):
    compiler = shutil.which("g++")
    if not compiler:
        pytest.skip("needs g++ (Linux CI)")
    exe = tmp_path / "reach"
    subprocess.run(
        [compiler, "-std=c++20", "-O2", "-I", ROOT / "src", Path(__file__).with_name(source), "-o", exe],
        check=True,
    )
    run = subprocess.run([exe], check=True, timeout=15, capture_output=True, text=True)
    if source == "world_save.cpp":
        check_prefix_queries(run.stdout.splitlines())


def check_prefix_queries(queries):
    """Execute the actual two generated statements against an isolated key table."""
    assert len(queries) == 2
    expected = {f"player.{guid}.weapon-proficiency.{item}" for guid in range(1, 101) for item in ("1", "bad.id", "")}
    unrelated = {"player.101.weapon-proficiency.1", "player.1.spells.2", "player.1.weapon-proficiency-other.1"}
    with sqlite3.connect(":memory:") as db:
        db.execute("CREATE TABLE kv_store (key_name TEXT PRIMARY KEY)")
        db.executemany("INSERT INTO kv_store VALUES (?)", [(key,) for key in expected | unrelated])
        names = [name for query in queries for name, in db.execute(query)]
    assert len(names) == len(expected)
    assert set(names) == expected
