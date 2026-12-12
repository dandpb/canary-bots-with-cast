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
known = flag == "--gtest_filter=*KnownBroken*"
assert listing or known or flag == "--gtest_filter=-*KnownBroken*"
if scenario == "removed":
    names.pop(0)
if scenario == "new-broken":
    names.append(("New", "KnownBroken_Other"))
if not listing:
    names = [(s, n) for s, n in names if ("KnownBroken" in n) == known]
if not listing and not known:
    if scenario == "empty":
        names.clear()
    if scenario == "omitted":
        names.pop(0)
    if scenario == "duplicate":
        names.append(names[0])
if known and scenario == "absent":
    sys.exit(1)
if known and scenario == "malformed":
    open(output.split("xml:")[1], "w").write("<testsuites>")
    sys.exit(1)

failed = known and scenario != "fixed"
root = ET.Element("testsuites", tests=str(len(names)))
suites = {}
for suite, name in names:
    if suite not in suites:
        suites[suite] = ET.SubElement(root, "testsuite", name=suite)
    case = ET.SubElement(suites[suite], "testcase", name=name)
    if not listing:
        case.attrib.update(classname=suite, status="run", result="completed")
        if scenario == "skip" and not known:
            case.set("result", "skipped")
            ET.SubElement(case, "skipped")
        if scenario == "regular-failure" and not known:
            ET.SubElement(case, "failure", message="failure")
        if failed:
            msg = ("/source/tests/unit/invariants/counterexamples_test.cpp:606\n"
                   "Expected: (maxId) < (capacity), actual: 14 vs 12\n"
                   "ThreadPool::getThreadId() handed out id 14 but Dispatcher::threads only has "
                   "12 slots (pool+4); the first enqueue from such a thread indexes threads[14] unchecked\n")
            if scenario == "wrong-assertion":
                msg = msg.replace("maxId", "another")
            if scenario == "extra-failure":
                ET.SubElement(case, "failure", message="extra")
            ET.SubElement(case, "failure", message=msg).text = msg
for node in [root, *suites.values()]:
    node.set("tests", str(len(node.findall(".//testcase"))))
    if not listing:
        node.attrib.update(errors="0", disabled="0", failures=str(len(node.findall(".//failure"))))
if scenario == "bad-total" and known:
    root.set("tests", "0")
ET.ElementTree(root).write(output.split("xml:")[1])
if known and scenario == "crash":
    os.kill(os.getpid(), 9)
sys.exit(int(failed))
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


def test_expected_dispatcher_failure_only(tmp_path, monkeypatch):
    result = invoke(tmp_path, monkeypatch, "valid")
    assert result.returncode == 0, result.stderr
    assert "KnownBroken_I_life_dispatcher_threadslots" in result.stdout


@pytest.mark.parametrize(
    "scenario",
    [
        "removed",
        "new-broken",
        "empty",
        "omitted",
        "duplicate",
        "skip",
        "regular-failure",
        "fixed",
        "absent",
        "malformed",
        "wrong-assertion",
        "extra-failure",
        "bad-total",
        "crash",
    ],
)
def test_invalid_invariant_execution_fails(tmp_path, monkeypatch, scenario):
    result = invoke(tmp_path, monkeypatch, scenario)
    assert result.returncode == 1
    assert "invariants failed" in result.stderr
