import random

import pytest

from canary_brain.learning import Policy, episode_reward
from canary_brain.store import Store


def test_experience_changes_preferences_and_survives_restart(tmp_path):
    store = Store(tmp_path / "brain.db")
    policy = Policy(store, random.Random(42), epsilon=0)
    for _ in range(8):
        policy.learn(7, "knight-party", "hunt:a", 0.9)
        policy.learn(7, "knight-party", "hunt:b", 0.1)
    restored = Policy(Store(tmp_path / "brain.db"), random.Random(42), epsilon=0)
    assert (
        restored.choose(7, "knight-party", ["hunt:a", "hunt:b"]).candidate_id
        == "hunt:a"
    )
    assert restored.statistics(7, "knight-party")["hunt:a"]["count"] == 8


def test_equivalent_hunts_remain_varied_instead_of_repeating_forever(tmp_path):
    policy = Policy(Store(tmp_path / "brain.db"), random.Random(3))
    choices = [f"hunt:{index}" for index in range(5)]
    selected = []
    for _ in range(100):
        candidate = policy.choose(7, "party", choices, preferred="hunt:0").candidate_id
        policy.confirm(7, candidate)
        selected.append(candidate)
    assert len(set(selected)) >= 4
    assert all(len(set(selected[index : index + 4])) > 1 for index in range(97))


def test_unconfirmed_proposals_do_not_change_hunt_history(tmp_path):
    store = Store(tmp_path / "brain.db")
    policy = Policy(store, random.Random(3), epsilon=0)
    choices = ["hunt:a", "hunt:b"]
    for _ in range(4):
        assert policy.choose(7, "solo", choices, "hunt:a").candidate_id == "hunt:a"
    assert store.get("recent", "7") is None
    policy.confirm(7, "hunt:a")
    before = store.get("recent", "7")
    assert before["actions"] == ["hunt:a"]
    assert policy.choose(7, "solo", choices, "hunt:a").candidate_id == "hunt:b"
    assert store.get("recent", "7") == before


def test_hunt_recency_rolls_back_with_episode_and_excludes_other_activities(tmp_path):
    store = Store(tmp_path / "brain.db")
    policy = Policy(store)
    with pytest.raises(RuntimeError, match="episode write failed"), store.atomic():
        policy.confirm(7, "hunt:a")
        raise RuntimeError("episode write failed")
    for candidate in ("follow", "resupply"):
        with pytest.raises(ValueError, match="only hunts"):
            policy.confirm(7, candidate)
    assert store.get("recent", "7") is None


def test_learning_does_not_change_another_context_and_idle_does_not_farm_rewards(
    tmp_path,
):
    policy = Policy(Store(tmp_path / "brain.db"))
    policy.learn(7, "party", "hunt:a", 1)
    assert policy.statistics(8, "party") == {}
    assert policy.statistics(7, "solo") == {}
    assert episode_reward("completed", {"progress": 0, "elapsed_seconds": 1000}) is None
    assert episode_reward("cancelled", {"progress": 1, "elapsed_seconds": 1000}) is None
    assert (
        episode_reward(
            "completed", {"progress": 1, "elapsed_seconds": 1000, "deaths": 1}
        )
        == 0
    )


def test_fixed_level_bots_learn_from_confirmed_defeats_without_xp():
    from canary_brain.learning import episode_reward

    metrics = {
        "progress": 1.0,
        "elapsed_seconds": 300.0,
        "level": 8.0,
        "party_size": 1.0,
        "xp_delta": 0.0,
    }
    assert episode_reward("completed", metrics, "hunt:399") is None
    assert (
        episode_reward("completed", {**metrics, "defeats_delta": 5.0}, "hunt:399") > 0.8
    )
