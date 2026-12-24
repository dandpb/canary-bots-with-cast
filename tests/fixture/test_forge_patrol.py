"""Compile the production forge and navigation helpers independently."""

from pathlib import Path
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
