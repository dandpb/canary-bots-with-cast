"""Keep the third holdout separate and reproduce G without dispatch."""

import json
from collections import Counter

from tools import prompt_benchmark as bm
from tools.prompt_report import write_report


async def test_g_is_additive_and_preserves_pairing(tmp_path):
    known = bm.cases(include_unseen=True)
    corpus = bm.cases(include_challenge=True)
    assert corpus[:108] == known
    assert Counter(c["group"] for c in corpus[108:]) == dict.fromkeys(bm.GROUPS, 3)
    assert bm.source_id("G") != bm.source_id("F")
    challenge = []
    for v in "ABCDEFG":
        batch = await bm.packets(v, 1, None, include_challenge=True)
        assert batch[:108] == await bm.packets(v, 1, None, include_unseen=True)
        challenge.extend(batch[108:])
    write_report(challenge, tmp_path / "report")
    answers = json.loads((tmp_path / "report/answers.json").read_text(encoding="utf-8"))
    for answer in answers:
        answer.update(timeout=True, elapsed_ms=300)
    results = bm.score(challenge, answers)["summary"]
    assert results["count"] == 168
    assert results["vs_A"]["G"]["pairs"] == 24
    assert results["variants"]["G"]["failed"] == 24


async def test_g_never_dispatches_grading_labels_or_unoffered_candidates():
    batch = await bm.packets("G", 3, None, include_challenge=True)
    assert len(bm.index_packets(batch)) == 396
    refs = {row["id"]: row for row in bm.cases(include_challenge=True)}
    for packet in batch:
        ref = refs[packet["id"]]
        if not packet["requests"]:
            assert packet.get("local_candidate", "continue") in ref["actions"]
            if ref["message"]:
                assert packet["local_reply"]
                if packet["local_route"] == "act":
                    assert ref["authorized"] and packet["local_candidate"] != "continue"
        for request in packet["requests"]:
            body = request["body"]
            assert body["model"] == "gpt-6-luna"
            assert all(
                label not in json.dumps(body)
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
            for tool in body.get("tools", []):
                candidates = tool["parameters"]["properties"]["candidate_id"]["enum"]
                assert set(candidates) <= set(ref["actions"])
                if not ref["authorized"]:
                    assert candidates == ["continue"]
