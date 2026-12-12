"""Check the invariant command at the GoogleTest CLI/XML boundary."""

import re
import subprocess
import sys
from pathlib import Path

import pytest

pytestmark = pytest.mark.skipif(sys.platform != "linux", reason="Linux GoogleTest gate")

ROOT = Path(__file__).resolve().parents[2]
COMMAND = ROOT / "tools/qa/check_invariants.py"

# This stand-in writes fresh GoogleTest reports for each invocation. In particular
# the discovery report contains no status, result or failure attributes.
GTEST = r"""#!/usr/bin/env python3
import os, sys, xml.etree.ElementTree as ET

names = CATALOG
scenario = os.environ["INVARIANT_SCENARIO"]
flag, output = sys.argv[1:]
assert not any(k.startswith("GTEST_") for k in os.environ)
listing = flag == "--gtest_list_tests"
assert listing or flag == "--gtest_filter=*"
if scenario == "removed":
    names.pop(0)
if scenario.startswith("missing:"):
    target = ("InvariantDispatcherSlotsTest", scenario.split(":", 1)[1])
    names = [name for name in names if name != target]
if scenario == "new-broken":
    names.append(("New", "KnownBroken_Other"))
if scenario == "disabled":
    names.append(("New", "DISABLED_Other"))
if scenario in {"added", "added-omitted"}:
    names.append(("New", "Regression"))
if not listing:
    if scenario == "empty":
        names.clear()
    if scenario == "omitted":
        names.pop(0)
    if scenario == "added-omitted":
        names.pop()
    if scenario == "duplicate":
        names.append(names[0])
    if scenario == "absent":
        sys.exit(0)
    if scenario == "malformed":
        open(output.split("xml:")[1], "w").write("<testsuites>")
        sys.exit(0)

root = ET.Element("testsuites", tests=str(len(names)))
suites = {}
for suite, name in names:
    if suite not in suites:
        suites[suite] = ET.SubElement(root, "testsuite", name=suite)
    case = ET.SubElement(suites[suite], "testcase", name=name)
    if not listing:
        case.attrib.update(classname=suite, status="run", result="completed")
        if scenario == "skip":
            case.set("result", "skipped")
            ET.SubElement(case, "skipped")
        if scenario == "regular-failure":
            ET.SubElement(case, "failure", message="failure")
        if name == "Holds_I_life_dispatcher_threadslots" and scenario in {
            "dispatcher-failure", "hidden-failure",
        }:
            ET.SubElement(case, "failure", message="producer queue mismatch")
for node in [root, *suites.values()]:
    node.set("tests", str(len(node.findall(".//testcase"))))
    if not listing:
        count = 0 if scenario == "hidden-failure" else len(node.findall(".//failure"))
        node.attrib.update(errors="0", disabled="0", failures=str(count))
if scenario == "bad-total" and not listing:
    root.set("tests", "0")
ET.ElementTree(root).write(output.split("xml:")[1])
if not listing and scenario == "crash":
    os.kill(os.getpid(), 9)
sys.exit(int(not listing and scenario in {"exit-failure", "dispatcher-failure"}))
"""


def invoke(tmp_path, monkeypatch, scenario):
    catalog = [
        pair
        for source in sorted((ROOT / "tests/unit/invariants").glob("*.cpp"))
        for pair in re.findall(
            r"^\s*TEST(?:_F)?\((\w+),\s*(\w+)\)",
            source.read_text(encoding="utf-8"),
            re.MULTILINE,
        )
    ]
    executable = tmp_path / "canary_invariants"
    executable.write_text(GTEST.replace("CATALOG", repr(catalog)))
    executable.chmod(0o755)
    monkeypatch.setenv("INVARIANT_SCENARIO", scenario)
    monkeypatch.setenv("GTEST_TOTAL_SHARDS", "2")
    return subprocess.run(
        [sys.executable, COMMAND, executable],
        check=False,
        cwd=ROOT,
        capture_output=True,
        text=True,
        timeout=30,
    )


@pytest.mark.parametrize("scenario", ["valid", "added"])
def test_all_discovered_invariants_must_pass(tmp_path, monkeypatch, scenario):
    result = invoke(tmp_path, monkeypatch, scenario)
    assert result.returncode == 0, result.stderr
    assert "invariants passed." in result.stdout


@pytest.mark.parametrize(
    "name",
    [
        "Holds_I_life_dispatcher_threadslots",
        "ReusesSlotsAfterProducerExit",
        "SameAddressReplacementBindsFreshQueue",
        "ConcurrentEventIdsRemainUnique",
    ],
)
def test_dispatcher_cases_are_required_even_if_missing_from_discovery(
    tmp_path, monkeypatch, name
):
    result = invoke(tmp_path, monkeypatch, f"missing:{name}")
    assert result.returncode == 1
    assert "Missing required invariants" in result.stderr
    assert f"InvariantDispatcherSlotsTest.{name}" in result.stderr


@pytest.mark.parametrize(
    "scenario",
    [
        "removed",
        "new-broken",
        "disabled",
        "empty",
        "omitted",
        "added-omitted",
        "duplicate",
        "skip",
        "regular-failure",
        "dispatcher-failure",
        "hidden-failure",
        "exit-failure",
        "absent",
        "malformed",
        "bad-total",
        "crash",
    ],
)
def test_invalid_invariant_execution_fails(tmp_path, monkeypatch, scenario):
    result = invoke(tmp_path, monkeypatch, scenario)
    assert result.returncode == 1
    assert "invariants failed" in result.stderr
