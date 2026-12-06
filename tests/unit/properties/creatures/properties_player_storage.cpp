/**
 * Canary - A free and open-source MMORPG server emulator
 * Copyright (c) 2019-present OpenTibiaBR <opentibiabr@outlook.com>
 * Repository: https://github.com/opentibiabr/canary
 * License: https://github.com/opentibiabr/canary/blob/main/LICENSE
 */

// F-persistence-player-state: player state survives save→load round-trips.
// PlayerStorage is the in-memory core of that contract: get/has/-1 semantics
// are consistent after any operation sequence, the dirty delta tracks exactly
// the mutations since the last persistence (revisions catch ABA writes that
// value comparison alone would lose), acknowledge clears only entries whose
// revision still matches the persisted snapshot, and reserved key ranges are
// encoded round-trip through the player structures.

// The player's outfit/familiar structures are private (PlayerStorage is the
// friend in production), so the round-trip assertions open access exactly like
// the area's example tests do.
#define private public
	#include "creatures/players/player.hpp"
#undef private

#include "creatures/players/components/player_storage.hpp"
#include "creatures/appearance/outfit/outfit.hpp"
#include "creatures/players/grouping/familiars.hpp"
#include "utils/const.hpp"

#ifndef USE_PRECOMPILED_HEADERS
	#include <cstdint>
	#include <map>
	#include <random>
	#include <set>
	#include <string>
	#include <vector>
#endif

namespace {
	template <typename T>
	T pick(std::mt19937 &rng, const std::vector<T> &pool) {
		return pool[std::uniform_int_distribution<size_t>(0, pool.size() - 1)(rng)];
	}
} // namespace

// After any generated sequence of sets and removals (boundary keys 0,
// UINT32_MAX and pass-through reserved keys; boundary values INT32_MIN,
// INT32_MAX, 0), has(key) is exactly "get(key) != -1-or-missing" and a missing
// key reads -1.
TEST(PlayerStorageProperty, GetAndHasStayConsistentUnderAnyOperationSequence) {
	for (unsigned seed = 1; seed <= 10; ++seed) {
		SCOPED_TRACE("seed = " + std::to_string(seed));
		std::mt19937 rng(seed * 104729u);

		Player player;
		PlayerStorage storage(player);

		static const std::vector<uint32_t> keyPool = { 0u, 1u, 500u, 4242u, 4243u, UINT32_MAX, PSTRG_MOUNTS_RANGE_START, PSTRG_SHADER_RANGE_START };
		static const std::vector<int32_t> valuePool = { INT32_MIN, -2, 0, 1, 42, INT32_MAX };

		std::map<uint32_t, int32_t> groundTruth;
		const auto opCount = std::uniform_int_distribution<int>(10, 80)(rng);
		for (int op = 0; op < opCount; ++op) {
			const auto key = pick(rng, keyPool);
			if (std::uniform_int_distribution<int>(0, 2)(rng) == 0) {
				storage.add(key, -1, true);
				groundTruth.erase(key);
			} else {
				const auto value = pick(rng, valuePool);
				storage.add(key, value, true);
				groundTruth[key] = value;
			}

			for (const auto probeKey : keyPool) {
				const auto it = groundTruth.find(probeKey);
				const bool expected = it != groundTruth.end();
				EXPECT_EQ(storage.has(probeKey), expected) << "has(" << probeKey << ") after op " << op;
				EXPECT_EQ(storage.get(probeKey), expected ? it->second : -1) << "get(" << probeKey << ") after op " << op;
			}
		}

		for (const auto &[key, value] : groundTruth) {
			EXPECT_EQ(storage.get(key), value);
		}

		// remove() returns false on absent keys and true exactly once.
		if (!groundTruth.empty()) {
			const auto existing = groundTruth.begin()->first;
			EXPECT_TRUE(storage.remove(existing));
			EXPECT_FALSE(storage.remove(existing));
			EXPECT_EQ(storage.get(existing), -1);
		}
	}
}

// The delta is exactly the set of mutations since the last persistence point:
// an ABA write (5 → 7 → 5) must still be part of the next delta because the
// revisions, not the values, decide what changed.
TEST(PlayerStorageProperty, DeltaCoversEveryMutationIncludingValueRoundTrips) {
	Player player;
	PlayerStorage storage(player);

	const uint32_t keyA = 100;
	const uint32_t keyB = 101;

	storage.add(keyA, 5, true);
	storage.clearDirty();

	// ABA on keyA plus an independent set and a removal on keyB.
	storage.add(keyA, 7, true);
	storage.add(keyA, 5, true);
	storage.add(keyB, 9, true);
	storage.remove(keyB);

	const auto delta = storage.delta();
	ASSERT_EQ(delta.upserts.count(keyA), 1u) << "ABA write lost from the delta";
	EXPECT_EQ(delta.upserts.at(keyA), 5);
	EXPECT_EQ(delta.deletions.size(), 1u);
	EXPECT_EQ(delta.deletions.front(), keyB);

	// Revisions are per-key mutation identities that only ever move forward.
	const auto firstRevision = delta.revisions.at(keyA);
	storage.add(keyA, 6, true);
	const auto nextDelta = storage.delta();
	EXPECT_GT(nextDelta.revisions.at(keyA), firstRevision);

	// Nothing else changed: the delta contains exactly the touched keys.
	EXPECT_EQ(nextDelta.upserts.size(), 1u);
	EXPECT_EQ(nextDelta.deletions.size(), 1u);
}

// acknowledge(delta) clears only the entries whose revision and value still
// match the persisted snapshot; a mutation that happened after the snapshot
// stays dirty, and a re-deleted key stays pending even after acknowledge.
TEST(PlayerStorageProperty, AcknowledgeClearsOnlySnapshotFreshEntries) {
	Player player;
	PlayerStorage storage(player);

	const uint32_t fresh = 200;
	const uint32_t stale = 201;
	const uint32_t freshDeletion = 202;
	const uint32_t staleDeletion = 203;

	storage.add(fresh, 1, true);
	storage.add(stale, 1, true);
	storage.add(freshDeletion, 1, true);
	storage.add(staleDeletion, 1, true);
	storage.clearDirty();

	storage.remove(freshDeletion);
	storage.remove(staleDeletion);

	const auto snapshot = storage.delta();
	ASSERT_EQ(snapshot.deletions.size(), 2u);

	// Mutate after the snapshot: stale gets a new value, staleDeletion is
	// deleted again (a revision bump on an absent key).
	storage.add(stale, 2, true);
	storage.add(staleDeletion, -1, true);

	storage.acknowledge(snapshot);

	const auto after = storage.delta();
	EXPECT_EQ(after.upserts.count(fresh), 0u) << "unchanged upsert stayed dirty after acknowledge";
	EXPECT_EQ(after.upserts.count(stale), 1u) << "mutation after the snapshot was acknowledged away";
	EXPECT_EQ(after.upserts.at(stale), 2);
	ASSERT_EQ(after.deletions.size(), 1u) << "exactly the stale deletion must stay pending";
	EXPECT_EQ(after.deletions.front(), staleDeletion) << "stale deletion must stay pending after acknowledge";

	// Acknowledging again with an unchanged snapshot empties the delta.
	storage.acknowledge(storage.delta());
	EXPECT_TRUE(storage.delta().upserts.empty());
	EXPECT_TRUE(storage.delta().deletions.empty());

	// A key re-created after the snapshot is a NEWER state than the snapshot's
	// deletion: acknowledge must leave the row as an upsert.
	const uint32_t recreated = 204;
	storage.add(recreated, 1, true);
	storage.clearDirty();
	storage.remove(recreated);
	const auto beforeRecreate = storage.delta();
	storage.add(recreated, 5, true);
	storage.acknowledge(beforeRecreate);
	const auto afterRecreate = storage.delta();
	EXPECT_EQ(afterRecreate.upserts.count(recreated), 1u) << "re-created row lost from the delta";
	EXPECT_EQ(afterRecreate.upserts.at(recreated), 5);
	EXPECT_TRUE(afterRecreate.deletions.empty()) << "re-created row kept a stale pending deletion";
}

// Reserved key ranges never land in the storage map: outfits and familiars
// decode into their player structures and encode back identically for the
// next persistence.
TEST(PlayerStorageProperty, ReservedRangesRoundTripThroughPlayerStructures) {
	Player player;
	PlayerStorage storage(player);

	static const std::vector<uint16_t> lookPool = { 0, 1, 136, 128, 6118 };
	static const std::vector<uint8_t> addonPool = { 0, 1, 2, 3, 255 };

	std::mt19937 rng(77u);
	std::vector<std::pair<uint16_t, uint8_t>> expectedOutfits;
	const auto outfitCount = std::uniform_int_distribution<size_t>(1, 5)(rng);
	for (size_t i = 0; i < outfitCount; ++i) {
		const auto lookType = pick(rng, lookPool);
		const auto addons = pick(rng, addonPool);
		const uint32_t key = PSTRG_OUTFITS_RANGE_START + 1u + static_cast<uint32_t>(i);
		storage.add(key, (static_cast<int32_t>(lookType) << 16) | addons, true);
		expectedOutfits.emplace_back(lookType, addons);
	}

	ASSERT_EQ(player.outfits.size(), expectedOutfits.size());
	for (size_t i = 0; i < expectedOutfits.size(); ++i) {
		EXPECT_EQ(player.outfits[i].lookType, expectedOutfits[i].first);
		EXPECT_EQ(player.outfits[i].addons, expectedOutfits[i].second);
		// The key itself never becomes a storage row.
		EXPECT_FALSE(storage.has(PSTRG_OUTFITS_RANGE_START + 1u + static_cast<uint32_t>(i)));
	}

	const uint32_t familiarKey = PSTRG_FAMILIARS_RANGE_START + 1u;
	storage.add(familiarKey, (static_cast<int32_t>(99) << 16), true);
	ASSERT_EQ(player.familiars.size(), 1u);
	EXPECT_EQ(player.familiars[0].lookType, 99u);
	EXPECT_FALSE(storage.has(familiarKey));

	// Pass-through reserved ranges stay ordinary storage rows.
	const uint32_t mountKey = PSTRG_MOUNTS_RANGE_START;
	storage.add(mountKey, 7, true);
	EXPECT_TRUE(storage.has(mountKey));
	EXPECT_EQ(storage.get(mountKey), 7);

	// Encoding back for persistence reproduces exactly the decoded values:
	// the N outfit rows, the familiar row, plus the ordinary mount row.
	storage.prepareForPersist();
	const auto delta = storage.delta();
	EXPECT_EQ(delta.upserts.size(), expectedOutfits.size() + 2u);
	for (size_t i = 0; i < expectedOutfits.size(); ++i) {
		const uint32_t key = PSTRG_OUTFITS_RANGE_START + 1u + static_cast<uint32_t>(i);
		ASSERT_EQ(delta.upserts.count(key), 1u) << "outfit " << i << " missing from persistence delta";
		const int32_t expected = (static_cast<int32_t>(expectedOutfits[i].first) << 16) | expectedOutfits[i].second;
		EXPECT_EQ(delta.upserts.at(key), expected);
	}
	EXPECT_EQ(delta.upserts.at(familiarKey), static_cast<int32_t>(99) << 16);
	EXPECT_EQ(delta.upserts.at(mountKey), 7);
}

// Ingest is the load path: it replaces the whole map, resets the dirty state,
// and the delta starts empty afterwards.
TEST(PlayerStorageProperty, IngestReplacesStateAndStartsClean) {
	Player player;
	PlayerStorage storage(player);

	storage.add(10, 1, true);
	storage.add(11, 2, true);
	ASSERT_FALSE(storage.delta().upserts.empty());

	std::vector<PlayerStorageRow> rows;
	rows.push_back({ 10, 5 });
	rows.push_back({ 300, 6 });

	storage.ingest(rows);

	EXPECT_EQ(storage.get(10), 5);
	EXPECT_EQ(storage.get(11), -1) << "ingest must replace, not merge";
	EXPECT_EQ(storage.get(300), 6);
	EXPECT_TRUE(storage.delta().upserts.empty());
	EXPECT_TRUE(storage.delta().deletions.empty());
}
