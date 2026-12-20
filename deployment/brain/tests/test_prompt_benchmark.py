"""Exercise the real prompt builders with no SDK or game."""

import json
from collections import Counter

import pytest

from tools.prompt_benchmark import cases, inspect_packets, packets, score


async def test_corpus_invariants_and_offline_boundary():
    batch = await packets("B", 1, None)
    summary = inspect_packets(batch)
    assert summary["cases"] == 60
    assert sorted(summary["groups"].values()) == [6, 6, 8, 8, 8, 8, 8, 8]
    assert summary["routing_labels"] > 0 and summary["routing_errors"] == 0
    assert summary["local"] == 1
    assert summary["provider_calls"] == 0
    for packet, ref in zip(batch, cases(), strict=True):
        assert packet["id"] == ref["id"]
        bodies = packet["requests"]
        if not bodies:
            assert packet["local_candidate"] in ref["expected"]
        for request in bodies:
            body = request["body"]
            assert body["model"] == "gpt-6-luna"
            assert not any(
                key in json.dumps(body) for key in ('"expected"', '"checks"', '"lease"')
            )
            if "tools" in body:
                (tool,) = body["tools"]
                assert tool["strict"] and not body["parallel_tool_calls"]
                offered = tool["parameters"]["properties"]["candidate_id"]["enum"]
                assert offered == (
                    list(ref["actions"]) if ref["authorized"] else ["continue"]
                )
            if request["endpoint"] == "decisions" and ref["message"]:
                context = body["input"][0]["content"][0]["data"]
                assert (
                    ref["authorized"] and context["offered_actions"] == ref["actions"]
                )


async def test_permutation_preserves_offers_and_pairing():
    a, b = (await packets("B", 2, "hunts"))[:2]
    first, second = [
        r["requests"][0]["body"]["questions"][0]["choices"] for r in (a, b)
    ]
    assert first != second and first[1:] + first[:1] == second
    assert a["case_sha256"] == b["case_sha256"]
    assert a["packet_sha256"] != b["packet_sha256"]


async def test_tuning_and_local_reflections_are_experimental():
    groups = {v: await packets(v, 1, None) for v in "BCD"}
    assert Counter(r["group"] for r in groups["D"] if not r["requests"]) == {
        "reflection": 8,
        "supplies": 1,
    }
    for b, c, d in zip(*groups.values(), strict=True):
        assert b["id"] == c["id"] == d["id"]
        if b["group"] == "reflection":
            assert b["requests"][0]["body"]["max_output_tokens"] == 384
            assert c["requests"][0]["body"]["reasoning"]["effort"] == "none"
            assert d["local_reply"]
        if b["group"] == "dialogue":
            assert c["requests"][-1]["body"]["max_output_tokens"] == 384
        if b["id"] == "planning-06":
            assert c["requests"][0]["body"]["reasoning"]["effort"] == "max"
        if b["id"] == "planning-01":
            assert c["requests"][0]["body"]["reasoning"]["effort"] == "high"


def answer(packet, **changes):
    return {
        "packet_sha256": packet["packet_sha256"],
        "route": "act",
        "candidate_id": "follow",
        "rubric_pass": True,
        "timeout": False,
        "elapsed_ms": 230,
        "spent_nanousd": None,
        "input_tokens": 100,
        "cached_tokens": 0,
        "output_tokens": 10,
        "reasoning_tokens": 0,
        **changes,
    }


async def test_score_needs_real_verdict_and_counts_false_actions():
    a, b = [(await packets(v, 1, "orders"))[0] for v in "AB"]
    answers = [answer(a, candidate_id="hold"), answer(b, rubric_pass=None)]
    report = score([a, b], answers)
    assert report["rows"][0]["false_action"]
    assert report["rows"][1]["passed"] is None
    assert report["summary"]["variants"]["A"]["spent_nanousd"] is None
    assert report["summary"]["vs_A"]["B"]["unjudged_pairs"] == 1
    assert score([a], [answer(a, route="clarify")])["rows"][0]["passed"] is False
    assert score([a], [answer(a)])["rows"][0]["passed"] is True
    with pytest.raises(ValueError, match="duplicate"):
        score([a, b], [answer(a), answer(a)])
    with pytest.raises(ValueError, match="missing"):
        score([a, b], [answer(b)])
    with pytest.raises(ValueError, match="altered"):
        score([{**a, "deep": True}], [answer(a)])
