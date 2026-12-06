"""Offline gate for the Lua datapack property tests (tests/lua/property_*.lua).

Each property file is a standalone Lua script that states one invariant over
the live datapack (monster/loot/shop/quest/spell registries, bank and
gamestore tables, Storage keys, table serialization) and exits non-zero on a
violation. This wrapper runs every file under LuaJIT, the interpreter the
server embeds and the one the datapack is written for, and fails on the first
non-zero exit, echoing the interpreter and the script's output so a violation
can be replayed exactly.

The interpreter is discovered on PATH, the same way the other fixture tests
invoke `luajit` directly; a missing one skips the slice. Setting
SPIKE_PROPERTY_TIMEOUT overrides the per-file timeout in seconds (default
300, matching the Lua gate's per-test timeout).
"""

from __future__ import annotations

import os
import shutil
import subprocess
from pathlib import Path

import pytest

REPO_ROOT = Path(__file__).resolve().parents[2]
PROPERTY_DIR = REPO_ROOT / "tests" / "lua"
INTERPRETERS = ("luajit",)
DEFAULT_TIMEOUT = 300

PROPERTY_FILES = sorted(PROPERTY_DIR.glob("property_*.lua"))


def _timeout() -> float:
    raw = os.environ.get("SPIKE_PROPERTY_TIMEOUT")
    return float(raw) if raw else DEFAULT_TIMEOUT


def pytest_generate_tests(metafunc: pytest.Metafunc) -> None:
    if "datapack_property" not in metafunc.fixturenames:
        return
    cases = [(interpreter, lua_file) for interpreter in INTERPRETERS for lua_file in PROPERTY_FILES]
    ids = [f"{interpreter}-{lua_file.stem}" for interpreter, lua_file in cases]
    metafunc.parametrize("datapack_property", cases, ids=ids)


def test_datapack_property(datapack_property: tuple[str, Path]) -> None:
    if not PROPERTY_FILES:
        pytest.fail("no property files matched tests/lua/property_*.lua")
    interpreter, lua_file = datapack_property
    binary = shutil.which(interpreter)
    if binary is None:
        pytest.skip(f"{interpreter} is not installed")
    result = subprocess.run(
        [binary, str(lua_file)],
        cwd=REPO_ROOT,
        capture_output=True,
        text=True,
        timeout=_timeout(),
    )
    assert result.returncode == 0, (
        f"{interpreter} {lua_file.relative_to(REPO_ROOT)} exited {result.returncode}\n"
        f"{result.stdout}\n{result.stderr}"
    )
