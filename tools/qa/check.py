"""Run the same quality checks locally and on GitHub Actions, from the repo root."""

from __future__ import annotations

import argparse
import os
import re
import subprocess
import sys
import tempfile
import xml.etree.ElementTree as ET
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
LUA = (
    "tests/lua/bot_house_reclaim_test.lua",
    "tests/lua/bot_population_test.lua",
    "tests/lua/bot_startup_test.lua",
    "tests/lua/gamestore_coin_payment_test.lua",
    "tests/lua/bot_command_claim_test.lua",
    "tests/lua/gamestore_configured_purchase_test.lua",
    "tests/lua/gamestore_fulfillment_test.lua",
    "tests/lua/gamestore_order_test.lua",
    "tests/lua/gamestore_purchase_routing_test.lua",
    "tests/lua/gamestore_transfer_test.lua",
    "tests/lua/global_server_save_test.lua",
    "tests/lua/hireling_persistence_test.lua",
    "tests/lua/npc_delayed_say_test.lua",
    "tests/lua/test_advance_save_debounce.lua",
    "tests/lua/test_auto_loot_command.lua",
    "tests/lua/test_bot_startup.lua",
    "tests/lua/test_encounter_auto_advance.lua",
    "tests/lua/test_gamestore_bootstrap.lua",
    "tests/lua/test_gamestore_consumable_deliveries.lua",
    "tests/lua/test_gamestore_cosmetic_deliveries.lua",
    "tests/lua/test_gamestore_furniture_deliveries.lua",
    "tests/lua/test_gamestore_taskboard_expansion.lua",
    "tests/lua/test_npc_messaging.lua",
    "tests/lua/test_primal_pod_position.lua",
    "tests/lua/test_starter_spell_identities.lua",
    "tests/lua/test_taskboard_module.lua",
    "tests/lua/test_taskboard_store_summary_wire.lua",
    "tests/lua/test_wyrdin_keywords.lua",
    "tools/bot_brain/test_startup_batches.lua",
)
# These regressions load real datapack files written with LuaJIT syntax: the
# \z escape (functions.lua) and the `continue` keyword (soul_war.lua).
LUAJIT_ONLY = (
    "tests/lua/bank_transfer_outcome_test.lua",
    "tests/lua/test_bank_command_amounts.lua",
    "tests/lua/test_soul_war_hatred_targets.lua",
    "tests/lua/test_table_serialization.lua",
)
# tests/lua scripts that stay out of the `lua` suite on purpose, with the
# reason. The in-server suites return their assertions for the lifecycle
# harness (tests/lua/README.md); property_*.lua tests run under LuaJIT in the
# `python` job through tests/fixture/test_datapack_properties.py, which
# discovers them by the property_ prefix.
LUA_EXCEPTIONS = {
    "bench_table_serialization.lua": "timing benchmark without assertions; run it explicitly, never as a CI gate",
    "bot_loadout_test.lua": "in-server suite: returns its assertions for the lifecycle harness",
    "bot_persistence_no_xp_test.lua": "in-server suite: lifecycle-harness adapter needing Canary's native Lua bindings",
    "bot_population_persistence_test.lua": "in-server suite: returns its assertions for the lifecycle harness",
    "bot_progression_combat_test.lua": "in-server suite: returns its assertions for the lifecycle harness",
    "bot_progression_lifecycle_test.lua": "in-server suite: returns its assertions for the lifecycle harness",
    "bot_progression_test.lua": "in-server suite: returns its assertions for the lifecycle harness",
}
WSL = (
    "shutdown_order",
    "autostart",
    "release_checks",
    "release_guard",
    "release_pilot",
    "camera_catalog",
    "qa_status",
    "danger_recovery",
    "game_recovery",
)
FINISHED = {
    "test_starter_spell_identities.lua": "Starter spell identities passed across 15 registration orders and subsets",
    "bank_transfer_outcome_test.lua": "PASS: player and guild bank commands",
    "test_bank_command_amounts.lua": " passed, 0 failed",
    "gamestore_coin_payment_test.lua": "PASS: Store Coins",
    "bot_startup_test.lua": " startup tests passed",
    "global_server_save_test.lua": " global server save tests passed",
    "npc_delayed_say_test.lua": "PASS: delayed NPC reply",
    "test_startup_batches.lua": "PASS: bots receive quest access",
    "bot_population_test.lua": "PASS: population census",
    "bot_command_claim_test.lua": " bot command claim tests passed",
    "bot_house_reclaim_test.lua": "PASS: house reclaim stops polling and mutating during shutdown",
    "gamestore_configured_purchase_test.lua": "GameStore purchase handlers passed",
    "gamestore_fulfillment_test.lua": "Purchase delivery checks the actual persisted product outcomes and amounts",
    "gamestore_order_test.lua": "PASS: durable store orders do not deliver on failed funding/claim or repeat pending fulfillment",
    "gamestore_purchase_routing_test.lua": "PASS: catalog variants preserve prices/IDs and rejected offers never reserve an order",
    "gamestore_transfer_test.lua": "GameStore transfer outcomes passed",
    "hireling_persistence_test.lua": "Hireling persistence uses only the confirmed INSERT id",
    "test_advance_save_debounce.lua": " passed, 0 failed",
    "test_auto_loot_command.lua": " passed, 0 failed",
    "test_bot_startup.lua": " startup tests passed",
    "test_encounter_auto_advance.lua": "Encounter auto-advance regression tests passed",
    "test_gamestore_bootstrap.lua": " passed, 0 failed",
    "test_gamestore_consumable_deliveries.lua": "consumable delivery regressions passed",
    "test_gamestore_cosmetic_deliveries.lua": "cosmetic delivery regressions passed",
    "test_gamestore_furniture_deliveries.lua": "furniture delivery regressions passed",
    "test_gamestore_taskboard_expansion.lua": " passed, 0 failed",
    "test_npc_messaging.lua": " passed, 0 failed",
    "test_primal_pod_position.lua": " passed, 0 failed",
    "test_soul_war_hatred_targets.lua": "Soul War Hatred target regression tests passed",
    "test_table_serialization.lua": " passed, 0 failed",
    "test_taskboard_module.lua": " passed, 0 failed",
    "test_taskboard_store_summary_wire.lua": " passed, 0 failed",
    "test_wyrdin_keywords.lua": " passed, 0 failed",
}


def run_lua(interpreter: str, script: str) -> None:
    print(f"== {interpreter} {script}", flush=True)
    run = subprocess.run(
        [interpreter, "tools/qa/run_lua.lua", script],
        cwd=ROOT,
        check=False,
        stdout=subprocess.PIPE,
        text=True,
        timeout=90,
    )
    print(run.stdout, end="", flush=True)
    run.check_returncode()
    if not re.search(r"^assertions executed: [1-9]\d*\n\Z", run.stdout, re.MULTILINE):
        raise ValueError(f"no assertion receipt from {script}")
    if FINISHED[Path(script).name] not in run.stdout:
        raise ValueError(f"missing completion message from {script}")


def check_lua_coverage() -> None:
    """Every script under tests/lua must be scheduled or documented as excluded."""
    scheduled = {Path(script).name for script in (*LUA, *LUAJIT_ONLY)}
    unlisted = []
    for path in sorted((ROOT / "tests/lua").glob("*.lua")):
        if path.name in scheduled or path.name in LUA_EXCEPTIONS:
            continue
        if path.name.startswith("property_"):
            continue
        unlisted.append(path.name)
    if unlisted:
        raise ValueError(
            "tests/lua scripts missing from the lua suites or exceptions: "
            + ", ".join(unlisted)
        )


def passed_cases(report: Path, required: set[str]) -> int:
    """Reject successful exits with no test results or missing required scenarios."""
    tree = ET.parse(report)
    passed = set()
    for case in tree.iter("testcase"):
        name = f"{case.attrib['classname']}.{case.attrib['name']}"
        if (
            case.get("status", "run") != "run"
            or case.get("result", "completed") != "completed"
            or any(
                case.find(tag) is not None for tag in ("skipped", "failure", "error")
            )
        ):
            raise ValueError(f"Test did not pass: {name}")
        passed.add(name)
    if not passed or required - passed:
        raise ValueError(f"Empty suite or missing tests: {sorted(required - passed)}")
    print(f"{len(passed)} cases verified", flush=True)
    return len(passed)


def check_wsl() -> None:
    with tempfile.TemporaryDirectory() as tmp:
        report = Path(tmp) / "wsl.xml"
        subprocess.run(
            [
                sys.executable,
                "-m",
                "pytest",
                "-q",
                "-p",
                "no:cacheprovider",
                "--rootdir=.",
                f"--junitxml={report}",
                *(f"deployment/wsl/test_{suite}.py" for suite in WSL),
            ],
            cwd=ROOT,
            check=True,
            timeout=150,
        )
        passed_cases(report, set())
        classes = {
            c.attrib["classname"].split(".")[2]
            for c in ET.parse(report).iter("testcase")
        }
        missing = {"test_" + suite for suite in WSL} - classes
        if missing:
            raise ValueError(f"Missing WSL suites: {sorted(missing)}")


def binary(directory: Path, name: str) -> Path:
    files = [f.resolve() for f in directory.rglob(name) if f.is_file()]
    if len(files) != 1:
        raise ValueError(f"Expected one {name} in {directory}, found {len(files)}")
    return files[0]


def gtest(
    executable: Path, required: set[str], env: dict[str, str], cwd: Path = ROOT
) -> None:
    with tempfile.TemporaryDirectory() as tmp:
        report = Path(tmp) / "gtest.xml"
        subprocess.run(
            [executable, f"--gtest_output=xml:{report}"],
            cwd=cwd,
            env=env,
            check=True,
            timeout=900,
        )
        passed_cases(report, required)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "suite",
        nargs="?",
        default="quick",
        choices=("lua", "wsl", "quick", "native", "integration", "all"),
    )
    parser.add_argument(
        "--build-dir", type=Path, default=ROOT / "build/linux-release-enabled-tests"
    )
    args = parser.parse_args()
    if args.suite in ("lua", "quick", "all"):
        check_lua_coverage()
        for interpreter in ("lua5.1", "luajit"):
            for script in LUA:
                run_lua(interpreter, script)
        for script in LUAJIT_ONLY:
            run_lua("luajit", script)
    if args.suite in ("wsl", "quick", "all"):
        check_wsl()
    env = {key: val for key, val in os.environ.items() if not key.startswith("GTEST_")}
    if args.suite in ("native", "all"):
        gtest(
            binary(args.build_dir, "canary_ut"),
            {"WheelPayloadTest.CurrentMonkMatchesOTClient1525"},
            env,
        )
        gtest(binary(args.build_dir, "canary_props"), set(), env)
        subprocess.run(
            [
                sys.executable,
                ROOT / "tools/qa/check_invariants.py",
                binary(args.build_dir, "canary_invariants"),
            ],
            cwd=ROOT,
            env=env,
            check=True,
        )
    if args.suite in ("integration", "all"):
        from integration import test_database

        runner = binary(args.build_dir, "canary_it")
        with test_database(ROOT) as (directory, settings):
            gtest(
                runner,
                {
                    "BankTransfer.FailedCreditRollsBackDebitAndReceipt",
                    "BotDanger.PreparedStartupLoadsOnlyUnexpiredRowsFromMigration25",
                    "BotDanger.ExpiryAllowsSoloHuntsWithoutListingZonesAndDoesNotReviveOldCounts",
                    "BotHibernation.AllVetoesPreserveActivityTwice",
                    "BotHibernation.LuaBindingReportsRefusalSuccessAndRepeat",
                    "CameraCatalogTest.ActiveCamerasSurviveHibernationAndWakeButNotDeactivation",
                    "BotMarketFill.SellerOverflowLeavesEscrowAndExistingStackUntouched",
                },
                {**env, **settings},
                cwd=directory,
            )


if __name__ == "__main__":
    try:
        main()
    except (
        ValueError,
        OSError,
        RuntimeError,
        subprocess.SubprocessError,
        ET.ParseError,
    ) as exc:
        sys.exit(f"Quality check failed: {exc}")
