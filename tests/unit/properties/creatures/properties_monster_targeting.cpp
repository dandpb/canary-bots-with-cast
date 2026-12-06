/**
 * Canary - A free and open-source MMORPG server emulator
 * Copyright (c) 2019-present OpenTibiaBR <opentibiabr@outlook.com>
 * Repository: https://github.com/opentibiabr/canary
 * License: https://github.com/opentibiabr/canary/blob/main/LICENSE
 */

// F-monster-targeting / F-monster-targeting-contract: for every target
// acquisition the chosen target satisfies the faction/rule table — nearest (or
// faction-adjusted), weakest, or most-damage — the suggestion is always one of
// the offered candidates, ties keep the earliest candidate, and a cancelled
// rank never names a creature. MonsterTargetRanker is the pure selection core
// the monster AI uses.

#include "creatures/monsters/monster_targeting.hpp"

#ifndef USE_PRECOMPILED_HEADERS
	#include <algorithm>
	#include <cstdint>
	#include <cstdlib>
	#include <random>
	#include <stop_token>
	#include <vector>
#endif

namespace {
	int32_t chebyshev(const Position &a, const Position &b) {
		return std::max(
			std::abs(static_cast<int32_t>(a.x) - static_cast<int32_t>(b.x)),
			std::abs(static_cast<int32_t>(a.y) - static_cast<int32_t>(b.y))
		);
	}

	int32_t nearestScore(const MonsterTargetCandidate &candidate, const Position &origin) {
		return chebyshev(candidate.position, origin) + candidate.faction * 100;
	}

	int32_t healthScore(const MonsterTargetCandidate &candidate) {
		return candidate.health + candidate.faction * 100000;
	}

	MonsterTargetCandidate makeCandidate(std::mt19937 &rng, uint32_t id, const Position &origin, int32_t maxDistance) {
		MonsterTargetCandidate candidate;
		candidate.creatureId = id;
		const auto distance = std::uniform_int_distribution<int32_t>(0, maxDistance)(rng);
		const auto dx = std::uniform_int_distribution<int32_t>(-distance, distance)(rng);
		const auto dy = std::uniform_int_distribution<int32_t>(-distance, distance)(rng);
		candidate.position = Position(
			static_cast<uint16_t>(std::clamp<int64_t>(static_cast<int64_t>(origin.x) + dx, 0, 65535)),
			static_cast<uint16_t>(std::clamp<int64_t>(static_cast<int64_t>(origin.y) + dy, 0, 65535)),
			origin.z
		);
		candidate.faction = std::uniform_int_distribution<int32_t>(-2, 2)(rng);
		candidate.health = std::uniform_int_distribution<int32_t>(0, 1 << 20)(rng);
		candidate.damage = std::uniform_int_distribution<int32_t>(0, 1 << 20)(rng);
		candidate.hasDamage = std::uniform_int_distribution<int>(0, 3)(rng) != 0;
		return candidate;
	}

	std::vector<MonsterTargetCandidate> makeCandidates(std::mt19937 &rng, const Position &origin, size_t count) {
		std::vector<MonsterTargetCandidate> candidates;
		candidates.reserve(count);
		for (uint32_t id = 1; id <= count; ++id) {
			candidates.push_back(makeCandidate(rng, id, origin, 12));
		}
		return candidates;
	}

	// Deterministic shuffle so the same seed reaches the same permutation.
	std::vector<MonsterTargetCandidate> shuffled(std::mt19937 &rng, std::vector<MonsterTargetCandidate> candidates) {
		std::shuffle(candidates.begin(), candidates.end(), rng);
		return candidates;
	}
} // namespace

// For every generated candidate list the ranker suggests a candidate that
// exists in the list and achieves the minimum score of its mode; a cancelled
// rank suggests nothing; empty input suggests nothing.
TEST(MonsterTargetingProperty, SuggestionAlwaysExistsAndOptimizesTheModeScore) {
	const Position origin(200, 200, 7);
	for (unsigned seed = 1; seed <= 20; ++seed) {
		SCOPED_TRACE("seed = " + std::to_string(seed));
		std::mt19937 rng(seed * 97u + 13u);

		for (const auto mode : { MonsterTargetRankMode::Nearest, MonsterTargetRankMode::Health, MonsterTargetRankMode::Damage }) {
			const auto candidates = makeCandidates(rng, origin, std::uniform_int_distribution<size_t>(1, 12)(rng));

			MonsterTargetRankingRequest request;
			request.mode = mode;
			request.origin = origin;
			request.candidates = candidates;
			const auto result = MonsterTargetRanker::rank(request);

			ASSERT_FALSE(result.canceled);
			const auto chosen = std::find_if(candidates.begin(), candidates.end(), [&](const auto &candidate) {
				return candidate.creatureId == result.suggestedCreatureId;
			});
			ASSERT_NE(chosen, candidates.end()) << "suggestion is not an offered candidate";

			int32_t bestScore = 0;
			if (mode == MonsterTargetRankMode::Nearest) {
				bestScore = nearestScore(candidates.front(), origin);
				for (const auto &candidate : candidates) {
					bestScore = std::min(bestScore, nearestScore(candidate, origin));
				}
				EXPECT_EQ(nearestScore(*chosen, origin), bestScore) << "nearest suggestion is not minimal";
			} else if (mode == MonsterTargetRankMode::Health) {
				bestScore = healthScore(candidates.front());
				for (const auto &candidate : candidates) {
					bestScore = std::min(bestScore, healthScore(candidate));
				}
				EXPECT_EQ(healthScore(*chosen), bestScore) << "health suggestion is not minimal";
			} else {
				bool anyDamage = false;
				bool bestSet = false;
				int32_t best = 0;
				for (const auto &candidate : candidates) {
					if (candidate.hasDamage) {
						anyDamage = true;
						const auto score = candidate.damage + candidate.faction * 100000;
						if (!bestSet || score > best) {
							best = score;
							bestSet = true;
						}
					}
				}
				if (anyDamage) {
					EXPECT_TRUE(chosen->hasDamage) << "a damaging candidate exists but a non-damaging one was picked";
					EXPECT_EQ(chosen->damage + chosen->faction * 100000, best) << "damage suggestion is not maximal";
				}
			}
		}
	}
}

// Boundary behavior: an empty list suggests nothing; with all scores equal the
// first candidate wins; damage mode with no damaging candidate keeps the first
// candidate; a pre-cancelled rank never names anyone.
TEST(MonsterTargetingProperty, BoundariesEmptyAllEqualAndCancellationStayDefined) {
	const Position origin(100, 100, 7);

	MonsterTargetRankingRequest emptyRequest;
	emptyRequest.origin = origin;
	const auto emptyResult = MonsterTargetRanker::rank(emptyRequest);
	EXPECT_FALSE(emptyResult.canceled);
	EXPECT_EQ(emptyResult.suggestedCreatureId, 0u);

	std::mt19937 rng(4242u);
	auto equalNearest = makeCandidates(rng, origin, 6);
	for (auto &candidate : equalNearest) {
		candidate.position = Position(origin.x, origin.y, origin.z);
		candidate.faction = 0;
	}
	MonsterTargetRankingRequest tieRequest;
	tieRequest.mode = MonsterTargetRankMode::Nearest;
	tieRequest.origin = origin;
	tieRequest.candidates = equalNearest;
	EXPECT_EQ(MonsterTargetRanker::rank(tieRequest).suggestedCreatureId, equalNearest.front().creatureId);

	auto noDamage = makeCandidates(rng, origin, 5);
	for (auto &candidate : noDamage) {
		candidate.hasDamage = false;
	}
	MonsterTargetRankingRequest noDamageRequest;
	noDamageRequest.mode = MonsterTargetRankMode::Damage;
	noDamageRequest.origin = origin;
	noDamageRequest.candidates = noDamage;
	const auto noDamageResult = MonsterTargetRanker::rank(noDamageRequest);
	EXPECT_EQ(noDamageResult.suggestedCreatureId, noDamage.front().creatureId);

	MonsterTargetRankingRequest cancelRequest;
	cancelRequest.mode = MonsterTargetRankMode::Nearest;
	cancelRequest.origin = origin;
	cancelRequest.candidates = makeCandidates(rng, origin, 3);
	std::stop_source stopSource;
	stopSource.request_stop();
	const auto canceled = MonsterTargetRanker::rank(cancelRequest, stopSource.get_token());
	EXPECT_TRUE(canceled.canceled);
	EXPECT_EQ(canceled.suggestedCreatureId, 0u);
}

// With strictly distinct mode scores the suggestion is independent of the
// candidate order: permuting the input never changes who is picked.
TEST(MonsterTargetingProperty, DistinctScoresArePermutationInvariant) {
	const Position origin(300, 300, 7);
	for (unsigned seed = 1; seed <= 12; ++seed) {
		SCOPED_TRACE("seed = " + std::to_string(seed));
		std::mt19937 rng(seed * 7919u);
		auto candidates = makeCandidates(rng, origin, 8);
		// Force strictly distinct distances so the comparator has a unique optimum.
		for (size_t i = 0; i < candidates.size(); ++i) {
			candidates[i].faction = 0;
			const int32_t distance = static_cast<int32_t>(i) + 1;
			candidates[i].position = Position(static_cast<uint16_t>(origin.x + distance), origin.y, origin.z);
			candidates[i].health = static_cast<int32_t>((i + 1) * 1000);
			candidates[i].damage = static_cast<int32_t>((i + 1) * 1000);
			candidates[i].hasDamage = true;
		}
		std::reverse(candidates.begin(), candidates.end());

		for (const auto mode : { MonsterTargetRankMode::Nearest, MonsterTargetRankMode::Health, MonsterTargetRankMode::Damage }) {
			MonsterTargetRankingRequest request;
			request.mode = mode;
			request.origin = origin;
			request.candidates = candidates;
			const auto expected = MonsterTargetRanker::rank(request);

			for (unsigned permutation = 0; permutation < 5; ++permutation) {
				request.candidates = shuffled(rng, candidates);
				const auto actual = MonsterTargetRanker::rank(request);
				EXPECT_EQ(actual.suggestedCreatureId, expected.suggestedCreatureId) << "mode " << static_cast<int>(mode);
			}
		}
	}
}
