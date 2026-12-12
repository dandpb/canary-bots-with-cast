"""Run Canary invariants and verify the one documented GoogleTest counterexample."""

import argparse
import os
import re
import subprocess
import sys
import tempfile
import xml.etree.ElementTree as ET
from pathlib import Path

# Discovery catches filtered/skipped tests. Keep a floor as well so a target
# accidentally missing a translation unit cannot pass with a smaller catalog.
REQUIRED = {
    "TransformSentinelTest.Holds_I_arith_transform_sentinel_65535",
    "InvariantCharmTierTest.Holds_I_arith_getcharmtier_offbyone",
    "MuteMapTest.Holds_I_life_mutecount_map_unbounded",
    "MuteMapTest.Holds_I_arith_mute_time_overflow",
    "InvariantCharmChanceTest.Holds_I_arith_charm_chance_helper_bounds",
    "ImbuementPairingTest.Holds_I_arith_imbuement_secondary_pairing",
    "DecayDelayTest.Holds_I_arith_decay_narrow_int32",
    "InvariantMarketReconcileTest.Holds_I_life_reconcile_retry_until_answered",
    "InvariantMarketReconcileTest.LostReplyReleasesOnlyItsOwnFenceOnEitherDecision",
    "InvariantShutdownDrainTest.Holds_I_life_zones_static_registry",
    "InvariantShutdownDrainTest.Holds_I_life_decay_static_retention",
    "InvariantLuaMoneyGateTest.Holds_I_lua_money_gate_production",
    "InvariantGetNumberTest.Holds_I_arith_lua_getnumber_truncate",
    "InvariantGetNumberTest.Holds_I_lua_getnumber_negative_unsigned_zero",
    "InvariantGetNumberTest.Holds_I_lua_getnumber_default_missing",
    "InvariantSkipBytesTest.Holds_I_bounds_nm_skipbytes",
    "InvariantSkipBytesTest.Holds_I_lua_skipbytes_binding",
}
KNOWN = "InvariantDispatcherSlotsTest.KnownBroken_I_life_dispatcher_threadslots"
ASSERTION = re.compile(
    r"(?:[^\n]*/)?counterexamples_test\.cpp:\d+\n"
    r"Expected: \(maxId\) < \(capacity\), actual: (\d+) vs (\d+)\n"
    r"ThreadPool::getThreadId\(\) handed out id \1 but Dispatcher::threads only has \2 "
    r"slots \(pool\+4\); the first enqueue from such a thread indexes threads\[\1\] unchecked\n?"
)


def run(binary: Path, output: Path, flag: str, *, known: bool = False) -> set[str]:
    # Keep independent reports and ignore inherited GoogleTest sharding,
    # filtering and repeat settings. All other environment stays intact.
    status = subprocess.run(
        [binary, flag, f"--gtest_output=xml:{output}"],
        check=False,
        env={k: v for k, v in os.environ.items() if not k.startswith("GTEST_")},
        timeout=120,
    ).returncode
    if known and status == 0:
        raise ValueError(
            f"{KNOWN} stopped failing. Promote the fixed test into the gate."
        )
    if status != int(known):
        raise ValueError(f"{flag} exited with status {status}")

    listing = flag == "--gtest_list_tests"
    root = ET.parse(output).getroot()
    if root.tag != "testsuites":
        raise ValueError(f"{flag} missing GoogleTest report")
    suites = root.findall("testsuite")
    for group in [root, *suites]:
        count = len(group.findall(".//testcase"))
        if count == 0 or group.get("tests") != str(count):
            raise ValueError(f"{flag} empty or inconsistent test count")
        if not listing and (
            group.get("errors") != "0"
            or group.get("disabled") != "0"
            or group.get("skipped", "0") != "0"
            or group.get("failures") != str(int(known))
        ):
            raise ValueError(f"{flag} unexpected GoogleTest summary {group.attrib}")

    actual = set()
    for suite in suites:
        for case in suite.findall("testcase"):
            name = f"{suite.attrib['name']}.{case.attrib['name']}"
            if name in actual or "DISABLED_" in name:
                raise ValueError(f"Duplicate or disabled invariant {name}")
            actual.add(name)
            if not listing and (
                case.get("classname") != suite.attrib["name"]
                or case.get("status") != "run"
                or case.get("result") != "completed"
            ):
                raise ValueError(f"Incomplete invariant {name}")
    if (
        len(actual) != int(root.attrib["tests"])
        or root.findall(".//error")
        or root.findall(".//skipped")
    ):
        raise ValueError(f"{flag} incomplete test execution")

    failures = root.findall(".//failure")
    if len(failures) != int(known):
        raise ValueError(f"{flag} unexpected failure count {len(failures)}")
    if known:
        failure = root.find("testsuite/testcase/failure")
        if actual != {KNOWN} or failure is None:
            raise ValueError(f"Expected only {KNOWN}, got {sorted(actual)}")
        match = ASSERTION.fullmatch(failure.get("message", ""))
        if not match or int(match[1]) < int(match[2]):
            raise ValueError(f"{KNOWN} failed for an unexpected reason")
    return actual


def check(binary: Path) -> None:
    with tempfile.TemporaryDirectory(prefix="canary-invariants-") as tmp:
        out = Path(tmp)
        catalog = run(binary, out / "list.xml", "--gtest_list_tests")
        if missing := (REQUIRED | {KNOWN}) - catalog:
            raise ValueError(f"Missing required invariants {sorted(missing)}")
        if unexpected := [
            name for name in catalog if "KnownBroken" in name and name != KNOWN
        ]:
            raise ValueError(f"Unrecognized counterexamples {unexpected}")
        passed = run(binary, out / "gate.xml", "--gtest_filter=-*KnownBroken*")
        if passed != catalog - {KNOWN}:
            raise ValueError(
                f"Executed invariant set differs from discovery {sorted(passed ^ (catalog - {KNOWN}))}"
            )
        run(binary, out / "known.xml", "--gtest_filter=*KnownBroken*", known=True)
        print(
            f"{len(passed)} invariants passed. Confirmed expected counterexample {KNOWN}."
        )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    try:
        check(parser.parse_args().binary.resolve(strict=True))
    except (
        OSError,
        ValueError,
        KeyError,
        subprocess.TimeoutExpired,
        ET.ParseError,
    ) as exc:
        sys.exit(f"Canary invariants failed. {exc}")
