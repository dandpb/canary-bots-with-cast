"""The mutation command must distinguish weak tests from unrelated failures."""

import shutil
import subprocess
import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
COMMAND = Path("tools/qa/check_mutations.py")
TEST = Path("deployment/wsl/test_release_checks.py")


def test_current_suite_detects_progress_loss():
    result = subprocess.run(
        [sys.executable, str(COMMAND)],
        check=True,
        cwd=ROOT,
        capture_output=True,
        text=True,
        timeout=45,
    )
    assert "allow level loss: detected by" in result.stdout
    assert "allow XP loss: detected by" in result.stdout


@pytest.mark.parametrize(
    "body,expected",
    [
        ("", "baseline"),
        ("def test_passes(): pass", "survived"),
        ("def test_skipped(): pytest.skip()", "unexpected error or skip"),
        (
            """
def test_require_progress_and_normal_exit():
    try:
        final_save(SAVED, **(EXIT | {"persisted": (154, 60689466)}))
    except ValueError:
        return
    raise RuntimeError("different failure")
""",
            "unexpected",
        ),
    ],
)
def test_rejects_invalid_mutation_evidence(tmp_path, body, expected):
    for path in (
        COMMAND,
        Path("deployment/wsl/release_checks.py"),
        Path("deployment/brain/src/canary_brain/population_census.py"),
    ):
        target = tmp_path / path
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(ROOT / path, target)
    setup = (ROOT / TEST).read_text(encoding="utf-8").split("\ndef test_", 1)[0]
    (tmp_path / TEST).write_text(setup + "\n" + body, encoding="utf-8")
    result = subprocess.run(
        [sys.executable, str(COMMAND)],
        check=False,
        cwd=tmp_path,
        capture_output=True,
        text=True,
        timeout=30,
    )
    assert result.returncode != 0
    assert expected in result.stderr, result.stderr
