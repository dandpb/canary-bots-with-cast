"""Compile the production forge and navigation helpers independently."""

from pathlib import Path
import re
import shutil
import subprocess

import pytest


def test_forge_patrol(tmp_path):
    compiler = shutil.which("g++")
    if not compiler:
        pytest.skip("requires g++")
    fixture = Path(__file__).with_name("forge_patrol.cpp")
    binary = tmp_path / "forge_patrol"
    subprocess.run(
        [compiler, "-std=c++20", "-O2", "-I", fixture.parents[2] / "src", fixture, "-o", binary],
        check=True,
    )
    subprocess.run([binary], check=True, timeout=30)


def test_native_probe_registration():
    """Keep the standalone pytest probes in the GNU CTest target list too."""
    cmake = Path(__file__).parents[1] / "CMakeLists.txt"
    probes = re.search(r"(?m)^\s*foreach\s*\(\s*PROBE\s+([^)]+)\)", cmake.read_text(encoding="utf-8"))
    assert probes, "missing GNU native probe list"
    assert {"forge_patrol", "reach_grid", "world_save"} <= set(probes[1].split())
