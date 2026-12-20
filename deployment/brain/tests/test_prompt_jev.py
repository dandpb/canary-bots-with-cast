"""Regression cases for the optional Jev rubric. No provider or ledger needed."""

import json
import sys

import pytest

from tools import jev_experiments as jev


@pytest.fixture
def data():
    return json.loads(jev.FIXTURES.read_text(encoding="utf-8"))


def answers(case, **overrides):
    return {
        key: {"type": q["type"], q["type"]: overrides.get(key, 1)}
        for key, q in case.questions.items()
    }


def test_hunt_global_match_cannot_admit_an_incompatible_winner(data):
    old = jev.hunt_cases(data)[0]
    case = jev.grounded_case(old)
    assert "match" in old.questions and "match" not in case.questions
    assert jev.interpret(old, answers(old, trolls_lower=2))["route"] == "trolls_lower"
    prediction = jev.interpret(
        case,
        answers(
            case, trolls_lower=2, eligible_trolls_lower=0, eligible_wolves_near=0.5
        ),
    )
    assert prediction == {"route": "trolls_flat", "ranking": ["trolls_flat"]}
    assert jev.grade(case, prediction)["reciprocal_rank"] == 1


def test_hunt_abstention_counts_as_missed_when_valid_route_exists(data):
    case = jev.grounded_case(jev.hunt_cases(data)[0])
    result = jev.interpret(
        case,
        answers(case, trolls_flat=0, eligible_trolls_lower=0, eligible_wolves_near=0.5),
    )
    assert result == {"route": None, "ranking": []}
    assert jev.grade(case, result) == {"top_correct": False, "reciprocal_rank": 0}


@pytest.mark.parametrize("cause, supported", [(0, False), (0.5, None), (1, True)])
def test_claim_requires_evidence_for_each_aspect(data, cause, supported):
    case = jev.grounded_case(
        next(item for item in jev.outcome_cases(data) if item.id == "funds")
    )
    result = jev.interpret(case, answers(case, cause=cause))
    assert result["supported"] is supported
    assert jev.grade(case, result)["false_pass"] is (supported is True)
    assert "supported" not in case.payload()["state"]
    assert (
        jev.interpret(case, answers(case, status=0.5, progress=0))["supported"] is False
    )


def test_replay_ranks_independent_of_answer_order_and_without_labels(data):
    case = jev.grounded_case(jev.replay_cases(data)[0])
    assert len(case.questions) == 3 * len(case.state["clips"])
    assert "relevance" not in json.dumps(case.payload())
    response = answers(case, story_level=2, impact_level=2, novelty_idle=2)
    ranking = jev.interpret(case, dict(reversed(response.items())))["ranking"]
    assert ranking[:2] == ["level", "idle"]
    assert set(ranking) == set(case.state["clips"])
    response["impact_level"]["score"] = 3
    with pytest.raises(ValueError, match="numeric"):
        jev.interpret(case, response)


def test_unknown_cost_cannot_be_reported_as_zero(data):
    class Unavailable:
        run_id = "synthetic"

        def query(self, case, request_id):
            raise TimeoutError

    result = jev.evaluate(jev.hunt_cases(data), Unavailable())
    assert result["status"] == "stopped"
    stats = result["summary"]["hunts/all"]
    assert stats["attempts"] == stats["unknown_costs"] == 1
    assert stats["cost_nanousd"] is None
    assert "jev" not in stats


def test_cli_preserves_control_and_never_constructs_live_client(monkeypatch, capsys):
    monkeypatch.setattr(jev, "LiveJev", lambda *_: pytest.fail("unexpected live call"))

    def report(*options):
        monkeypatch.setattr(sys, "argv", ["jev_experiments.py", "all", *options])
        assert jev.main() == 0
        return json.loads(capsys.readouterr().out)

    old, new = report(), report("--grounded")
    assert old["summary"] == new["summary"]
    assert old["mode"] == new["mode"] == "offline_baseline"
    for a, b in zip(old["cases"], new["cases"], strict=True):
        assert a["id"] == b["id"]
        assert a["baseline"] == b["baseline"]
        assert a["rubric"] == "original"
        if a["experiment"] == "intent":
            assert a == b
        else:
            assert b["rubric"] == "grounded"
            assert a["request"]["state"] == b["request"]["state"]
            assert a["request"]["questions"] != b["request"]["questions"]
