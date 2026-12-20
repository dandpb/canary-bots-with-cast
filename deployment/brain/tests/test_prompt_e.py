"""Paired regression and held-out evaluation without credentials or dispatch."""

import json
from collections import Counter

import pytest

from tools import prompt_benchmark as bm
from tools.prompt_report import write_report


async def test_e_is_opt_in_and_pairs_all_groups(tmp_path):
    original = bm.cases()
    expanded = bm.cases(True)
    assert len(original) == 60
    assert expanded[:60] == original
    assert Counter(c["group"] for c in expanded[60:]) == dict.fromkeys(bm.GROUPS, 3)
    reference = await bm.packets("A", 1, None, include_holdout=True)
    candidate = await bm.packets("E", 1, None, include_holdout=True)
    assert len(candidate) == len(reference) == 84
    assert candidate[0]["worker_sha256"] != reference[0]["worker_sha256"]
    assert await bm.packets("E", 1, None) == candidate[:60]
    for packet, ref in zip(candidate, expanded, strict=True):
        assert packet["case_sha256"] == bm.digest(ref)
        if not packet["requests"]:
            assert packet.get("local_candidate", "continue") in ref["actions"]
            if ref["message"]:
                assert packet["local_route"] in {"act", "clarify", "converse"}
                assert packet["local_reply"]
                if not ref["authorized"]:
                    assert packet["local_candidate"] == "continue"
        for call in packet["requests"]:
            assert call["body"]["model"] == "gpt-6-luna"
            assert not any(
                key in json.dumps(call["body"])
                for key in (
                    '"expected"',
                    '"checks"',
                    '"expected_route"',
                    '"case_sha256"',
                )
            )
    out = tmp_path / "report"
    write_report(reference + candidate, out)
    answers = json.loads((out / "answers.json").read_text(encoding="utf-8"))
    for answer in answers:
        answer.update(timeout=True, elapsed_ms=400)
    comparison = bm.score(reference + candidate, answers)["summary"]
    assert comparison["vs_A"]["E"]["pairs"] == 84
    assert comparison["variants"]["E"]["failed"] == 84
    with pytest.raises(ValueError, match="match baseline"):
        write_report(reference + candidate[:-1], tmp_path / "bad")


async def test_e_keeps_local_replies_separate_from_conditional_calls():
    batch = await bm.packets("E", 3, None)
    assert len(bm.index_packets(batch)) == 180
    for row in batch:
        if row["group"] == "reflection":
            assert not row["requests"] and row["local_reply"]
        if "second_request_if" in row:
            assert [r["endpoint"] for r in row["requests"]] == [
                "decisions",
                "responses",
            ]
        if row.get("local_route") == "act":
            assert row["local_candidate"] != "continue"
            assert not row["requests"]
