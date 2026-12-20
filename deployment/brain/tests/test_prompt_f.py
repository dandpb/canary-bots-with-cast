"""Verify the sixth variant across both frozen additions to the original corpus."""

import json
from collections import Counter

from tools import prompt_benchmark as bm
from tools.prompt_report import write_report


async def test_f_unseen_is_additive_and_can_be_scored_in_isolation(tmp_path):
    previous = bm.cases(True)
    expanded = bm.cases(include_unseen=True)
    assert expanded[:84] == previous
    unseen = expanded[len(previous) :]
    assert Counter(r["group"] for r in unseen) == dict.fromkeys(bm.GROUPS, 3)
    ids = {r["id"] for r in unseen}
    subset = []
    for variant in "ABCDEF":
        rows = await bm.packets(variant, 1, None, include_unseen=True)
        assert rows[:84] == await bm.packets(variant, 1, None, include_holdout=True)
        subset.extend(row for row in rows if row["id"] in ids)
    assert bm.source_id("F") != bm.source_id("E")
    write_report(subset, tmp_path / "report")
    answers = json.loads((tmp_path / "report/answers.json").read_text(encoding="utf8"))
    for a in answers:
        a.update(timeout=True, elapsed_ms=500)
    comparison = bm.score(subset, answers)["summary"]
    assert comparison["count"] == 144
    assert comparison["vs_A"]["F"]["pairs"] == 24
    assert comparison["variants"]["F"]["failed"] == 24


async def test_f_keeps_reference_data_out_of_dispatch():
    rows = await bm.packets("F", 3, None, include_unseen=True)
    assert len(bm.index_packets(rows)) == 324
    cases = {r["id"]: r for r in bm.cases(include_unseen=True)}
    for row in rows:
        ref = cases[row["id"]]
        if not row["requests"]:
            assert row.get("local_candidate", "continue") in ref["actions"]
            if ref["message"]:
                assert row["local_reply"]
                assert row["local_route"] != "act" or ref["authorized"]
        for call in row["requests"]:
            body = call["body"]
            assert body["model"] == "gpt-6-luna"
            assert not any(
                label in json.dumps(body)
                for label in (
                    '"expected"',
                    '"checks"',
                    '"expected_route"',
                    '"case_sha256"',
                )
            )
            for question in body.get("questions", []):
                for choice in question.get("choices", []):
                    assert choice["value"] in ref["actions"]
