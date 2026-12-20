"""Regenerate tests/contracts/brain-wire.jsonl after an intentional contract change.

Run from the repository root with the brain sources importable and a C++ compiler that
finds nlohmann/json. The protocol.py digest goes into the fixture's first line. Record
the fixture's byte count and digest that it prints in tests/contracts/README.md:

    PYTHONPATH=deployment/brain/src python deployment/brain/tests/gen_wire_fixture.py
"""

import hashlib
import importlib.util
import json
import tempfile
from pathlib import Path

from canary_brain.protocol import Observation, intent_for

ROOT = Path(__file__).resolve().parents[3]
FIXTURE = ROOT / "tests/contracts/brain-wire.jsonl"
PROTOCOL = ROOT / "deployment/brain/src/canary_brain/protocol.py"


def main() -> None:
    # The probe source lives in the test, so the samples and the parity check cannot drift apart.
    spec = importlib.util.spec_from_file_location(
        "wire_contract", Path(__file__).with_name("test_wire_contract.py")
    )
    assert spec is not None and spec.loader is not None
    test = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(test)
    with tempfile.TemporaryDirectory() as tmp:
        packets = test._probe_packets(Path(tmp))
    by_type = {packet["type"]: packet for packet in packets}
    intent = intent_for(
        Observation.model_validate(by_type["observation"]), "resupply", "action-1"
    )
    manifest = {
        "fixture": "brain-wire",
        "protocol_sha256": hashlib.sha256(PROTOCOL.read_bytes()).hexdigest(),
    }
    lines = [
        manifest,
        by_type["observation"],
        intent.model_dump(mode="json"),
        by_type["telemetry"],
        by_type["telemetry_status"],
        by_type["outcome"],
    ]
    FIXTURE.write_text(
        "".join(json.dumps(line, separators=(",", ":")) + "\n" for line in lines),
        encoding="utf-8",
        newline="\n",
    )
    print(f"{FIXTURE.relative_to(ROOT).as_posix()}: {FIXTURE.stat().st_size} bytes")
    print(f"sha256 {hashlib.sha256(FIXTURE.read_bytes()).hexdigest()}")
    print(f"protocol.py sha256 {manifest['protocol_sha256']}")


if __name__ == "__main__":
    main()
