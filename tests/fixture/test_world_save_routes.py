"""Exercise world save and route primitives independently of the game binary."""

from pathlib import Path
import shutil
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
    subprocess.run([exe], check=True, timeout=15)
