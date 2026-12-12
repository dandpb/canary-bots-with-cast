"""Acceptance cases for the local/CI test entry point."""

import subprocess
import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tools" / "qa"))
from check import passed_cases, run_lua

sys.path.pop(0)


@pytest.mark.parametrize(
    "contents",
    [
        "",
        '<testcase classname="Other" name="A" status="run" result="completed"/>',
        '<testcase classname="BankTransfer" name="Refund" status="notrun" result="suppressed"/>',
        '<testcase classname="BankTransfer" name="Refund"><skipped/></testcase>',
        '<testcase classname="BankTransfer" name="Refund"><failure/></testcase>',
        '<testcase classname="BankTransfer" name="Refund"><error/></testcase>',
    ],
)
def test_required_scenario_must_actually_pass(tmp_path, contents):
    report = tmp_path / "cases.xml"
    report.write_text(f"<testsuites><testsuite>{contents}</testsuite></testsuites>")
    with pytest.raises(ValueError):
        passed_cases(report, {"BankTransfer.Refund"})


def test_counts_successful_cases(tmp_path):
    report = tmp_path / "cases.xml"
    report.write_text(
        '<testsuites><testsuite><testcase classname="BankTransfer" name="Refund" '
        'status="run" result="completed"/></testsuite></testsuites>'
    )
    assert passed_cases(report, {"BankTransfer.Refund"}) == 1


@pytest.mark.parametrize(
    "body", ["", "return function() assert(false) end", "os.exit(0)"]
)
def test_lua_load_alone_is_not_a_regression_test(tmp_path, body):
    file = tmp_path / "empty.lua"
    file.write_text(body)
    result = subprocess.run(
        [
            sys.executable,
            "-c",
            "from check import run_lua; import sys; run_lua('luajit', sys.argv[1])",
            str(file),
        ],
        cwd=ROOT / "tools" / "qa",
        check=False,
        text=True,
        capture_output=True,
    )
    assert result.returncode != 0
    assert "no assertion receipt" in result.stderr


def test_bank_setup_does_not_count_as_the_transaction(tmp_path):
    file = tmp_path / "bank_transfer_outcome_test.lua"
    file.write_text("assert(type({}) == 'table')")
    with pytest.raises(ValueError, match="missing completion message"):
        run_lua("luajit", str(file))
