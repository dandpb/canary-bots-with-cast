"""Parity of the game/worker wire contract (issue #138): the probe recompiles
the C++ builders, the committed samples in tests/contracts/brain-wire.jsonl
must equal its output and validate against protocol.py, so renaming a field
on either side fails this suite or the C++ one."""

import hashlib
import json
import os
import shutil
import subprocess
from pathlib import Path
from typing import get_args

from canary_brain.protocol import (
    Candidate,
    Intent,
    Observation,
    Outcome,
    Telemetry,
    TelemetryStatus,
    intent_for,
)

ROOT = Path(__file__).resolve().parents[3]
FIXTURE = ROOT / "tests/contracts/brain-wire.jsonl"
PROTOCOL = ROOT / "deployment/brain/src/canary_brain/protocol.py"
MODELS = {
    "observation": Observation,
    "intent": Intent,
    "telemetry": Telemetry,
    "telemetry_status": TelemetryStatus,
    "outcome": Outcome,
}

# The canonical packets, written with the production builders only. On drift,
# regenerate tests/contracts/brain-wire.jsonl from this source (its README).
PROBE_SOURCE = r"""
#include <iostream>
#include "creatures/players/bot/bot_brain_protocol.hpp"

int main() {
    const nlohmann::json actions = nlohmann::json::array({
        nlohmann::json{{"id", "continue"}, {"action", "continue"}, {"description", "Continue the current useful objective"}, {"ttl_ms", 1500}},
        nlohmann::json{{"id", "hold"}, {"action", "hold"}, {"description", "Hold position briefly while retaining combat and healing"}, {"ttl_ms", 5000}},
        nlohmann::json{{"id", "follow"}, {"action", "follow"}, {"description", "Follow and support the human party leader"}, {"ttl_ms", 5000}},
        nlohmann::json{{"id", "retreat"}, {"action", "retreat"}, {"description", "Disengage and return to the leader or town temple for the next activity"}, {"ttl_ms", 1500}},
        nlohmann::json{{"id", "resupply"}, {"action", "resupply"}, {"description", "Walk to the town shop to replenish supplies and return"}, {"ttl_ms", 5000}},
        nlohmann::json{{"id", "hunt:401"}, {"action", "hunt"}, {"description", botbrain::formatHuntDescription("demo route", 20, 40, 12, 7, 7, {"dragon"})}, {"ttl_ms", 5000}},
        nlohmann::json{{"id", "target:323"}, {"action", "target"}, {"description", "Prioritize visible monster Rat"}, {"ttl_ms", 1000}},
    });
    const auto bot = botbrain::observationBot(7, "Companion", 80, 1, "PARTY", {100, 100, 7},
        90, 60, 3, 1000, true, "follow", true, 0);
    const auto observation = botbrain::observation("world-a", 10, 1000, "lease-a", 2, "shadow", bot,
        nlohmann::json{{"leader_id", 9}, {"members", {9, 7}}, {"status", nlohmann::json::array({
            nlohmann::json{{"id", 9}, {"position", {100, 100, 7}}, {"health", 100}, {"online", true}},
            nlohmann::json{{"id", 7}, {"position", {100, 101, 7}}, {"health", 87}, {"online", true}}})}},
        false, actions,
        nlohmann::json::array({nlohmann::json{{"id", 323}, {"name", "Rat"}, {"position", {101, 100, 7}}}}),
        nlohmann::json::array({
            nlohmann::json{{"id", "world-a:1"}, {"player_id", 9}, {"text", "Hold the chase"}, {"channel", "pm"}},
            nlohmann::json{{"id", "world-a:2"}, {"player_id", 9}, {"text", "status"}, {"channel", "brain"}}}));
    std::cout << observation.dump() << "\n";
    std::cout << botbrain::telemetry("world-a", 7, 1, 1000, 0, "alive", false).dump() << "\n";
    std::cout << botbrain::telemetryStatus("world-a", 7, 1000, 5, 4, 1, 512, 0, 0).dump() << "\n";
    std::cout << botbrain::outcome("world-a", 7, "action-1", "completed", "temple_reached",
        nlohmann::json{{"elapsed_seconds", 12.5}, {"xp_delta", 1500.0}}).dump() << "\n";
    return 0;
}
"""


def _probe_packets(tmp_path: Path) -> list:
    source = tmp_path / "wire_probe.cpp"
    source.write_text(PROBE_SOURCE)
    binary = tmp_path / "wire_probe"
    compiler = os.environ.get("CXX") or shutil.which("c++") or shutil.which("g++")
    assert compiler, "the wire fixture probe needs a C++ compiler"
    subprocess.run(
        [
            compiler,
            "-std=c++20",
            "-I",
            str(ROOT / "src"),
            str(source),
            "-o",
            str(binary),
        ],
        check=True,
        capture_output=True,
        text=True,
    )
    output = subprocess.run(
        [str(binary)], check=True, capture_output=True, text=True
    ).stdout
    return [json.loads(line) for line in output.splitlines() if line]


def _fixture() -> tuple:
    lines = [line for line in FIXTURE.read_text().splitlines() if line]
    return json.loads(lines[0]), [json.loads(line) for line in lines[1:]]


def test_probe_rebuilds_the_fixture(tmp_path):
    _, samples = _fixture()
    rebuilt = {packet["type"]: packet for packet in _probe_packets(tmp_path)}
    shown = {sample["type"] for sample in samples}
    assert set(rebuilt) == shown - {"intent"}
    drifted = [
        sample["type"]
        for sample in samples
        if sample["type"] in rebuilt and rebuilt[sample["type"]] != sample
    ]
    for sample in samples:
        MODELS[sample["type"]].model_validate(sample)
    assert not drifted, (
        "the probe output drifted from the fixture for: "
        + ", ".join(drifted)
        + "; regenerate tests/contracts/brain-wire.jsonl (see tests/contracts/README.md)"
    )


def test_fixture_pins_the_protocol_source():
    manifest, _ = _fixture()
    digest = hashlib.sha256(PROTOCOL.read_bytes()).hexdigest()
    assert manifest["protocol_sha256"] == digest, (
        "protocol.py drifted from the digest recorded in the fixture; "
        "regenerate tests/contracts/brain-wire.jsonl"
    )


def test_candidate_verbs_match_the_samples():
    _, samples = _fixture()
    shown = {
        candidate["action"]
        for sample in samples
        if sample["type"] == "observation"
        for candidate in sample["actions"]
    }
    accepted = set(get_args(Candidate.model_fields["action"].annotation))
    assert shown == accepted, (
        "protocol.py accepts verbs the samples never show (a producer-less "
        "verb) or stopped accepting a verb the samples show"
    )


def test_intent_line_is_derived_from_the_observation_line():
    _, samples = _fixture()
    by_type = {sample["type"]: sample for sample in samples}
    snapshot = Observation.model_validate(by_type["observation"])
    intent = Intent.model_validate(by_type["intent"])
    assert intent_for(snapshot, intent.candidate_id, intent.action_id) == intent
