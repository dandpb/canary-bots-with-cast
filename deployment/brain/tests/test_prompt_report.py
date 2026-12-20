"""Review paired prompt exports without inventing model observations."""

import json
import sys

import pytest

from tools.prompt_benchmark import digest, packets, score
from tools.prompt_report import main, write_report


def changed(row, **updates):
    packet = {k: v for k, v in row.items() if k != "packet_sha256"}
    packet.update(updates)
    return {**packet, "packet_sha256": digest(packet)}


async def test_paired_cli_and_unfilled_answer_sheet(tmp_path, monkeypatch):
    a = await packets("A", 2, "reflection")
    d = await packets("D", 2, "reflection")
    d.reverse()
    paths = [tmp_path / "A.json", tmp_path / "D.json"]
    for path, batch in zip(paths, (a, d), strict=True):
        path.write_text(json.dumps(batch), encoding="utf-8")
    out = tmp_path / "report"
    monkeypatch.setattr(
        sys, "argv", ["report", "--packets", *map(str, paths), "--out", str(out)]
    )
    main()
    md = (out / "README.md").read_text(encoding="utf-8")
    assert "| reflection | A | 16 | 0 | 16 | 0 |" in md
    assert "| reflection | D | 16 | 16 | 0 | 0 | 0 | 0 |" in md
    assert a[0]["worker_sha256"] in md
    answers = json.loads((out / "answers.json").read_text(encoding="utf-8"))
    for packet, answer in zip(a + d, answers, strict=True):
        for key, value in answer.items():
            if key in ("packet_sha256", "id", "variant", "repeat"):
                assert value == packet[key]
            else:
                assert value is None
    with pytest.raises(ValueError, match="timeout"):
        score(a + d, answers)
    for answer in answers:
        answer.update(timeout=False, candidate_id="continue")
    summary = score(a + d, answers)["summary"]["variants"]["D"]
    assert summary["unjudged"] == 16 and summary["spent_nanousd"] is None
    with pytest.raises(FileExistsError):
        main()


async def test_separate_request_sizes_and_routing_mismatches(tmp_path):
    a = next(r for r in await packets("A", 1, "orders") if r["id"] == "orders-07")
    assert len(a["requests"]) == 2
    first, second = [
        len(json.dumps(r["body"], ensure_ascii=False).encode()) for r in a["requests"]
    ]
    out = tmp_path / "preview"
    write_report([changed(a, deep=True)], out)
    md = (out / "README.md").read_text(encoding="utf-8")
    assert f"| orders | A | 1 | 0 | 1 | 1 | {first} | {second} | 1/2 |" in md
    assert "orders-07/deep" in md


async def test_invalid_packets_leave_no_files(tmp_path):
    a, b = [(await packets(v, 1, "orders"))[0] for v in "AB"]
    out = tmp_path / "report"
    for batch in (
        [],
        [b],
        [a, {**b, "repeat": 1}],
        [a, changed(b, repeat=1)],
        [a, changed(a, deep=True)],
        [changed(a, variant="Z")],
        [changed(a, requests=[])],
        [changed(a, worker_sha256="unverified")],
    ):
        with pytest.raises(ValueError):
            write_report(batch, out)
        assert not out.exists()
