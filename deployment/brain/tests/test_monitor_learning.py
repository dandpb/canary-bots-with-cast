import json
import sqlite3
from contextlib import closing
from pathlib import Path

import pytest

from canary_brain import monitor_learning
from canary_brain.learning import VERSION, Policy
from canary_brain.store import Store

NOW = 1_800_000_000
WINDOW = 3600
CONTEXT = "v1:2:4:1:7:250:251"
OTHER_CONTEXT = "v1:2:4:1:6:250:251"


def _report(store: Store, bot: int | None = None) -> dict:
    with closing(sqlite3.connect(f"{store.path.as_uri()}?mode=ro", uri=True)) as db:
        db.row_factory = sqlite3.Row
        return monitor_learning.learning_report(db, NOW, WINDOW, bot)


def _lesson(store: Store, bot: int, context: str, action: str) -> dict | None:
    with closing(sqlite3.connect(f"{store.path.as_uri()}?mode=ro", uri=True)) as db:
        db.row_factory = sqlite3.Row
        return monitor_learning.learning_lesson(db, NOW, bot, context, action)


def _episode(store: Store, key: str, **fields: object) -> None:
    store.put(
        "episode",
        key,
        {
            "bot": 11,
            "context": CONTEXT,
            "candidate": "hunt:18",
            "status": "completed",
            "reward": 0.8,
            "started": NOW - 10,
            "terminal": True,
            "metrics": {"defeats_delta": 5, "xp_delta": 200},
            **fields,
        },
    )


def test_policy_counts_are_accumulated_and_context_specific(tmp_path: Path) -> None:
    store = Store(tmp_path / "state.sqlite")
    policy = Policy(store)
    for reward in (0.2, 0.4, 0.6):
        policy.learn(11, CONTEXT, "hunt:18", reward)
        policy.learn(11, CONTEXT, "resupply", reward)
    for context, bot in ((OTHER_CONTEXT, 11), (CONTEXT, 22)):
        for reward in (0.7, 0.9):
            policy.learn(bot, context, "hunt:18", reward)

    _episode(store, "current")
    _episode(store, "old", started=NOW - WINDOW - 1)
    _episode(store, "other-bot", bot=22, status="failed", reward=0.0)
    _episode(store, "without-policy", bot=33)

    report = _report(store, 11)
    assert report["summary"] == {
        "bots": 1,
        "contexts": 2,
        "actions": 3,
        "samples": 8,
        "usable": 1,
        "rewarded_episodes": 1,
    }
    assert report["bots"] == [
        {"bot": 11, "contexts": 2, "actions": 3, "samples": 8, "usable": 1},
        {"bot": 22, "contexts": 1, "actions": 1, "samples": 2, "usable": 0},
    ]
    assert [row["count"] for row in report["policy"]] == [3, 3, 2]
    assert report["episodes"] == [
        {
            "bot": 11,
            "context": CONTEXT,
            "action": "hunt:18",
            "status": "completed",
            "reward": 0.8,
            "started": NOW - 10,
            "xp_delta": 200,
            "defeats_delta": 5,
        }
    ]
    assert report["window_seconds"] == WINDOW
    assert len(report["trend"]) <= monitor_learning.TARGET_BUCKETS
    assert report["trend"][-1] == {
        "at": NOW - report["bucket_seconds"],
        "count": 1,
        "mean": 0.8,
    }
    assert report["trend"][0] == {"at": NOW - WINDOW, "count": 0, "mean": None}
    assert not report["truncated"]

    no_policy = _report(store, 33)
    assert no_policy["bots"] == report["bots"]
    assert no_policy["summary"]["bots"] == 0
    assert no_policy["policy"] == []
    assert no_policy["summary"]["rewarded_episodes"] == 1
    assert _report(store)["summary"]["rewarded_episodes"] == 3


def test_projection_ignores_private_text_and_invalid_evidence(tmp_path: Path) -> None:
    store = Store(tmp_path / "state.sqlite")
    private = "private chat and raw model text"
    stats = {"count": 4, "mean": 0.6, "updated": NOW, "note": private}
    store.put(
        "policy",
        f"11:{CONTEXT}",
        {
            "version": VERSION,
            "actions": {
                "hunt:18": stats,
                "hunt:5": {**stats, "count": True},
                "hunt:7": {**stats, "mean": 2},
                "hunt:8": {**stats, "updated": private},
                private: stats,
            },
        },
    )
    store.put(
        "policy", f"11:{private}", {"version": VERSION, "actions": {"hunt:18": stats}}
    )
    store.put(
        "policy", f"22:{CONTEXT}", {"version": "future", "actions": {"hunt:18": stats}}
    )
    store.put("reflection", "33", {"notes": private, "reward": 1})
    store.put("memory", "33", {"entries": [private]})

    _episode(
        store,
        "private-fields",
        note=private,
        request=private,
        metrics={"xp_delta": True},
    )
    _episode(store, "private-action", candidate=private)
    _episode(store, "private-context", context=private)
    _episode(store, "nonterminal", terminal=False)
    _episode(store, "cancelled", status="cancelled")
    _episode(store, "invalid-reward", reward=2)
    _episode(store, "boolean-reward", reward=True)
    _episode(store, "future", started=NOW + 1)
    with store.connection() as db:
        db.execute("INSERT INTO records VALUES ('episode', 'malformed', ?)", (private,))

    report = _report(store)
    assert private not in json.dumps(report)
    assert {row["action"]: row["updated"] for row in report["policy"]} == {
        "hunt:18": NOW,
        "hunt:8": None,
    }
    assert report["summary"]["rewarded_episodes"] == 1
    assert report["episodes"][0]["xp_delta"] is None
    assert report["episodes"][0]["defeats_delta"] is None


def test_source_and_display_limits_are_reported(tmp_path: Path, monkeypatch) -> None:
    store = Store(tmp_path / "state.sqlite")
    monkeypatch.setattr(monitor_learning, "MAX_POLICY_CONTEXTS", 2)
    monkeypatch.setattr(monitor_learning, "MAX_POLICY_DETAILS", 1)
    monkeypatch.setattr(monitor_learning, "MAX_REWARDED_EPISODES", 2)
    monkeypatch.setattr(monitor_learning, "MAX_EPISODE_DETAILS", 1)
    for guid in (11, 22, 33):
        store.put(
            "policy",
            f"{guid}:{CONTEXT}",
            {"version": VERSION, "actions": {"hunt:18": {"count": guid, "mean": 0.6}}},
        )
    for seconds in (2, 4, 6):
        _episode(store, str(seconds), started=NOW - seconds)

    report = _report(store)
    assert report["truncated"]
    assert all(report["truncation"].values())
    assert report["summary"]["bots"] == 2
    assert report["summary"]["rewarded_episodes"] == 2
    assert [row["count"] for row in report["policy"]] == [22]
    assert [row["started"] for row in report["episodes"]] == [NOW - 2]
    assert sum(row["count"] for row in report["trend"]) == 2


def test_lesson_matches_exact_retained_episodes(tmp_path: Path) -> None:
    store = Store(tmp_path / "state.sqlite")
    policy = Policy(store)
    for reward in (0.25, 0.5, 0.75):
        policy.learn(11, CONTEXT, "hunt:18", reward)
    limit = monitor_learning.MAX_LESSON_EVIDENCE
    first = NOW - WINDOW - 1
    private = "raw chat or model data"
    for offset in range(limit + 2):
        _episode(store, f"match-{offset}", started=first - offset, note=private)
    _episode(store, "other-action", candidate="hunt:19")
    _episode(store, "other-context", context=OTHER_CONTEXT)
    _episode(store, "other-bot", bot=22)
    _episode(store, "cancelled", status="cancelled")
    _episode(store, "nonterminal", terminal=False)
    _episode(store, "future", started=NOW + 1)
    _episode(store, "unrewarded", reward=None)

    lesson = _lesson(store, 11, CONTEXT, "hunt:18")
    assert lesson is not None
    assert lesson["policy"] == _report(store, 11)["policy"][0]
    assert lesson["policy"]["count"] == 3
    assert lesson["policy"]["mean"] == 0.5
    assert lesson["usable"] is True
    assert lesson["recorded_evidence"] == limit + 2
    assert [row["started"] for row in lesson["evidence"]] == [
        first - offset for offset in range(limit)
    ]
    assert lesson["evidence"][0] == {
        "bot": 11,
        "context": CONTEXT,
        "action": "hunt:18",
        "status": "completed",
        "reward": 0.8,
        "started": first,
        "xp_delta": 200,
        "defeats_delta": 5,
    }
    assert private not in json.dumps(lesson)


def test_lesson_can_have_no_retained_evidence_or_missing_policy(tmp_path: Path) -> None:
    store = Store(tmp_path / "state.sqlite")
    policy = Policy(store)
    for _ in range(4):
        policy.learn(11, CONTEXT, "resupply", 0.75)
    _episode(store, "missing-policy")

    lesson = _lesson(store, 11, CONTEXT, "resupply")
    assert lesson is not None
    assert lesson["policy"]["count"] == 4
    assert lesson["usable"] is False
    assert lesson["recorded_evidence"] == 0
    assert lesson["evidence"] == []
    assert _lesson(store, 11, CONTEXT, "hunt:18") is None


@pytest.mark.parametrize(
    ("bot", "context", "action"),
    [
        (True, CONTEXT, "hunt:18"),
        (0, CONTEXT, "hunt:18"),
        (2**32, CONTEXT, "hunt:18"),
        (11, "v1:2:4:1:7:250", "hunt:18"),
        (11, CONTEXT, "hunt:18.or.some.raw.data"),
    ],
)
def test_lesson_rejects_malformed_selectors(
    bot: int, context: str, action: str
) -> None:
    with (
        closing(sqlite3.connect(":memory:")) as db,
        pytest.raises(ValueError, match="invalid learning lesson selector"),
    ):
        monitor_learning.learning_lesson(db, NOW, bot, context, action)
