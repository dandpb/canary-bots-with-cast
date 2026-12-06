"""Bandit invariants (F-bot-retreat-hiatus learning core): arm statistics stay
bounded, exploration reaches every arm, selection probabilities are in the
unit interval, checkpoint rollback is an exact identity and episode rewards
stay gated and bounded for any metrics."""

import random

import pytest
from property_generators import (
    BOUNDARY_PROBABILITIES,
    SeededCase,
    boundary_float,
    boundary_metrics,
    candidate_ids,
)

from canary_brain.learning import VERSION, Policy, episode_reward
from canary_brain.store import Store

STATUSES = (
    "accepted",
    "running",
    "completed",
    "failed",
    "rejected",
    "expired",
    "cancelled",
)
GATED_AWAY = ("cancelled", "expired", "rejected")


def invalid_reward(rng: random.Random) -> float:
    return rng.choice((-1.0, 1.5, -0.001, 1.001, float("inf"), float("nan")))


def test_property_learned_arm_counts_increase_and_means_stay_in_unit_interval(
    tmp_path,
):
    store = Store(tmp_path / "brain.db")
    with store.atomic():  # one shared connection keeps the whole sweep fast
        for seed in range(6):
            case = SeededCase(seed)
            epsilon = max(0.0, min(0.5, boundary_float(case.rng, 0.0, 0.5)))
            policy = Policy(
                store, random.Random(case.rng.getrandbits(64)), epsilon=epsilon
            )
            arms = candidate_ids(case.rng, case.rng.randint(1, 5))
            for bot, context in ((100 + seed, "solo"), (200 + seed, "party")):
                expected: dict[str, tuple[int, float]] = {}
                for _ in range(20):
                    arm = case.rng.choice(arms)
                    if case.rng.random() < 0.2:
                        with pytest.raises(ValueError):
                            policy.learn(bot, context, arm, invalid_reward(case.rng))
                        continue
                    reward = boundary_float(case.rng, 0.0, 1.0)
                    if not 0.0 <= reward <= 1.0:
                        with pytest.raises(ValueError):
                            policy.learn(bot, context, arm, reward)
                        continue
                    policy.learn(bot, context, arm, reward)
                    count, mean = expected.get(arm, (0, 0.5))
                    count += 1
                    mean = mean + (reward - mean) / min(count, 30)
                    expected[arm] = (count, mean)
                    stats = policy.statistics(bot, context)[arm]
                    case.check(
                        stats["count"] == expected[arm][0] >= 1,
                        f"arm count must increase by exactly one per learned "
                        f"reward, got {stats['count']} for {arm}",
                    )
                    case.check(
                        0.0 <= stats["mean"] <= 1.0,
                        f"learned mean left the unit interval: {stats['mean']}",
                    )
                    case.check(
                        stats["mean"] == pytest.approx(expected[arm][1]),
                        f"learned mean diverged from the incremental update: "
                        f"{stats['mean']} != {expected[arm][1]} for {arm}",
                    )


def test_property_a_learned_bad_arm_is_still_sampled_and_grinding_is_broken(
    tmp_path,
):
    store = Store(tmp_path / "brain.db")
    with store.atomic():
        for seed in range(4):
            case = SeededCase(seed)
            policy = Policy(store, random.Random(seed), epsilon=0)
            good, bad = candidate_ids(case.rng, 2)
            bot = 300 + seed
            for _ in range(6):
                policy.learn(bot, "solo", good, 1.0)
                policy.learn(bot, "solo", bad, 0.0)
            selected: list[str] = []
            for _ in range(40):
                chosen = policy.choose(bot, "solo", [good, bad]).candidate_id
                case.check(
                    chosen in (good, bad),
                    f"selection left the eligible set: {chosen}",
                )
                policy.confirm(bot, chosen)
                selected.append(chosen)
            case.check(
                bad in selected,
                "an arm with learned mean zero was never sampled again: the "
                "exploration/recency contract guarantees every arm stays reachable",
            )
            case.check(
                all(len(set(selected[index : index + 4])) > 1 for index in range(37)),
                "the same arm was proposed four times in a row despite confirms: "
                f"{selected}",
            )


def test_property_selection_probability_stays_positive_within_the_unit_interval(
    tmp_path,
):
    store = Store(tmp_path / "brain.db")
    with store.atomic():
        for seed in range(6):
            case = SeededCase(seed)
            epsilon = case.pick(BOUNDARY_PROBABILITIES[:6])
            if not 0 <= epsilon <= 0.5:
                epsilon = 0.15
            policy = Policy(store, random.Random(seed), epsilon=epsilon)
            arms = candidate_ids(case.rng, 3)
            bot = 400 + seed
            policy.learn(bot, "solo", arms[0], 1.0)
            for arm in arms[1:]:
                policy.learn(bot, "solo", arm, 0.0)
            for _ in range(30):
                chosen = policy.choose(bot, "solo", arms, preferred=arms[0])
                case.check(
                    0.0 < chosen.probability <= 1.0,
                    f"selection probability left (0, 1]: {chosen.probability} "
                    f"for {chosen.candidate_id}",
                )
                policy.confirm(bot, chosen.candidate_id)
            single = policy.choose(bot, "solo", [arms[0]])
            case.check(
                single.probability == 1.0,
                f"a lone candidate must be selected with probability one, "
                f"got {single.probability}",
            )


def test_property_checkpoint_rollback_restores_exact_arm_statistics(tmp_path):
    contexts = ("solo", "party")
    for seed in range(4):
        case = SeededCase(seed)
        path = tmp_path / f"brain-{seed}.db"
        policy = Policy(Store(path), random.Random(seed))
        arms = candidate_ids(case.rng, case.rng.randint(2, 4))
        with policy.store.atomic():
            for bot in (7, 9):
                for context in contexts:
                    for _ in range(case.rng.randint(1, 12)):
                        policy.learn(
                            bot, context, case.rng.choice(arms), case.pick((0.0, 1.0))
                        )
            before = {
                (bot, context): policy.statistics(bot, context)
                for bot in (7, 9)
                for context in contexts
            }
            name = "checkpoint-edge"
            policy.checkpoint(name)
            for bot in (7, 9):
                for context in contexts:
                    for _ in range(8):
                        policy.learn(
                            bot, context, case.rng.choice(arms), case.rng.random()
                        )
                    policy.confirm(bot, case.rng.choice(arms))
            # A record created only after the checkpoint must not survive the
            # rollback: restoring replaces the whole record set, not a merge.
            policy.learn(11, "solo", arms[0], 0.5)
            policy.rollback(name)
            after = {
                (bot, context): policy.statistics(bot, context)
                for bot in (7, 9)
                for context in contexts
            }
        case.check(
            after == before,
            "rollback is not the identity over the checkpointed policy state",
        )
        case.check(
            policy.statistics(11, "solo") == {},
            "a record created after the checkpoint survived the rollback",
        )
        with pytest.raises(ValueError, match="one to 64 characters"):
            policy.checkpoint("")
        with pytest.raises(ValueError, match="one to 64 characters"):
            policy.checkpoint("x" * 65)
        with pytest.raises(ValueError, match="compatible checkpoint"):
            policy.rollback("missing-checkpoint")
        # The checkpoint payload itself survives a fresh worker process.
        restored = Policy(Store(path), random.Random(seed))
        case.check(
            {
                (bot, context): restored.statistics(bot, context)
                for bot in (7, 9)
                for context in contexts
            }
            == before,
            "policy state did not round-trip save -> load through the store",
        )
        case.check(
            restored.store.get("checkpoint", name)["version"] == VERSION,
            "checkpoint payload lost its compatible version tag",
        )


def test_property_episode_reward_stays_gated_and_bounded_for_any_metrics():
    # Boundary anchors: five seconds is exactly due, deaths force exactly zero.
    case = SeededCase(0)
    due = {"progress": 1.0, "elapsed_seconds": 5, "deaths": 0}
    case.check(
        episode_reward("completed", dict(due), "resupply") is not None,
        "an episode completing in exactly five seconds must stay eligible",
    )
    case.check(
        episode_reward("completed", {**due, "deaths": 1}, "resupply") == 0.0,
        "a death must pin the episode reward to exactly zero",
    )
    for seed in range(40):
        case = SeededCase(seed)
        status = case.pick(STATUSES)
        metrics = boundary_metrics(case.rng)
        objective = case.maybe("hunt:77", "resupply", 0.4)
        reward = episode_reward(status, metrics, objective)
        if status in GATED_AWAY:
            case.check(
                reward is None,
                f"status {status} must never earn a reward, got {reward}",
            )
            continue
        if metrics["deaths"] > 0:
            case.check(
                reward == 0.0,
                f"an episode with deaths must score exactly zero, got {reward}",
            )
            continue
        if status == "completed":
            hunt = objective.startswith("hunt:")
            if metrics["progress"] <= 0 or metrics["elapsed_seconds"] < 5:
                case.check(
                    reward is None,
                    f"unprogressed or too-short episodes earn nothing, got {reward} "
                    f"for progress={metrics['progress']} "
                    f"elapsed={metrics['elapsed_seconds']}",
                )
                continue
            if hunt and metrics["xp_delta"] <= 0 and metrics["defeats_delta"] <= 0:
                case.check(
                    reward is None,
                    f"a hunt without confirmed yield earns nothing, got {reward}",
                )
                continue
        if reward is not None:
            case.check(
                0.0 <= reward <= 1.0,
                f"episode reward left the unit interval: {reward} "
                f"for status={status} metrics={metrics}",
            )
