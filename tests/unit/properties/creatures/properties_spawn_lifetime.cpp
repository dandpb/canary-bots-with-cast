/**
 * Canary - A free and open-source MMORPG server emulator
 * Copyright (c) 2019-present OpenTibiaBR <opentibiabr@outlook.com>
 * Repository: https://github.com/opentibiabr/canary
 * License: https://github.com/opentibiabr/canary/blob/main/LICENSE
 */

// F-lifetime-iterator-invalidation: the spawn cleanup walk (spawn_monster.cpp,
// hand-written erase loop) must remove exactly the dead/null monsters and keep
// every live one, updating lastSpawn only for removed entries that still have
// a spawn block — the loop must terminate and visit each entry once.
//
// F-ownership-shared-cycle: monsters hold their SpawnMonster through a weak
// pointer (shared_ptr copies kept spawns and their monster maps alive
// forever), so the spawn's lifetime ends exactly with its owner.

#include "creatures/monsters/monster.hpp"
#include "creatures/monsters/monsters.hpp"

#define private public
#include "creatures/monsters/spawns/spawn_monster.hpp"
#undef private

#ifndef USE_PRECOMPILED_HEADERS
	#include <algorithm>
	#include <cstdint>
	#include <map>
	#include <memory>
	#include <random>
	#include <string>
#endif

// OTSYS_TIME() reads this global (utils/tools.cpp); it is 0 in tests unless
// pinned, so the test pins it to a recognizable stamp. It has to be the
// global itself: declared inside an anonymous namespace it would name a
// different symbol that nothing defines.
extern int64_t OTSYSTIME;

namespace {
	constexpr int64_t kTestStamp = 1'700'000'000'000;

	std::shared_ptr<Monster> makeMonster(const std::string &name) {
		return std::make_shared<Monster>(std::make_shared<MonsterType>(name));
	}

	enum class MonsterState : uint8_t { Null, Removed, Alive };
} // namespace

// For any interleaving of null, removed and live monsters in a spawn's map,
// cleanup keeps exactly the live ones, drops the rest, and stamps lastSpawn
// only on removed entries that still carry a spawn block.
TEST(SpawnLifetimeProperty, CleanupRemovesExactlyTheDeadEntriesAndTouchesOnlyTheirBlocks) {
	const int64_t originalStamp = OTSYSTIME;
	struct Restore {
		int64_t value;
		~Restore() {
			OTSYSTIME = value;
		}
	} restoreStamp { originalStamp };

	for (unsigned seed = 1; seed <= 10; ++seed) {
		SCOPED_TRACE("seed = " + std::to_string(seed));
		std::mt19937 rng(seed * 613u + 1u);

		OTSYSTIME = kTestStamp + static_cast<int64_t>(seed);

		SpawnMonster spawn(Position(200, 200, 7), 4);
		std::map<uint32_t, MonsterState> expected;
		std::map<uint32_t, int64_t> lastSpawnBefore;

		const auto count = std::uniform_int_distribution<int>(1, 24)(rng);
		for (int id = 1; id <= count; ++id) {
			const auto roll = std::uniform_int_distribution<int>(0, 2)(rng);
			const auto state = static_cast<MonsterState>(roll);
			expected[static_cast<uint32_t>(id)] = state;

			if (state == MonsterState::Null) {
				spawn.spawnedMonsterMap[static_cast<uint32_t>(id)] = nullptr;
			} else {
				auto monster = makeMonster("rat" + std::to_string(id));
				if (state == MonsterState::Removed) {
					monster->setRemoved();
				}
				spawn.spawnedMonsterMap[static_cast<uint32_t>(id)] = std::move(monster);
			}

			// Around half of the ids keep a spawn block, dead and live alike.
			if (std::uniform_int_distribution<int>(0, 1)(rng) == 0) {
				spawnBlock_t block;
				block.pos = Position(200 + id, 200, 7);
				block.interval = 30000;
				block.lastSpawn = 0;
				block.direction = static_cast<Direction>(id % 4);
				spawn.spawnMonsterMap[static_cast<uint32_t>(id)] = block;
				lastSpawnBefore[static_cast<uint32_t>(id)] = 0;
			}
		}

		spawn.cleanup();

		ASSERT_EQ(spawn.spawnedMonsterMap.size(), static_cast<size_t>(std::count_if(expected.begin(), expected.end(), [](const auto &entry) {
					  return entry.second == MonsterState::Alive;
				  })));
		for (const auto &[id, state] : expected) {
			const auto it = spawn.spawnedMonsterMap.find(id);
			if (state == MonsterState::Alive) {
				ASSERT_NE(it, spawn.spawnedMonsterMap.end()) << "live monster " << id << " was dropped";
				EXPECT_NE(it->second, nullptr);
				EXPECT_FALSE(it->second->isRemoved());
			} else {
				EXPECT_EQ(it, spawn.spawnedMonsterMap.end()) << "dead monster " << id << " survived cleanup";
			}

			const auto blockIt = spawn.spawnMonsterMap.find(id);
			if (blockIt == spawn.spawnMonsterMap.end()) {
				continue;
			}
			if (state == MonsterState::Alive) {
				EXPECT_EQ(blockIt->second.lastSpawn, lastSpawnBefore[id]) << "cleanup stamped lastSpawn on live monster " << id;
			} else {
				EXPECT_EQ(blockIt->second.lastSpawn, OTSYSTIME) << "cleanup did not stamp lastSpawn for removed monster " << id;
			}
		}
	}
}

// Cleanup on an empty spawn is a no-op, and repeated cleanup is idempotent:
// the second pass changes nothing.
TEST(SpawnLifetimeProperty, CleanupIsIdempotentAndSafeOnEmptySpawns) {
	SpawnMonster spawn(Position(10, 10, 7), 2);
	spawn.cleanup();
	EXPECT_TRUE(spawn.spawnedMonsterMap.empty());

	std::mt19937 rng(2024u);
	const auto count = std::uniform_int_distribution<int>(1, 6)(rng);
	for (int id = 1; id <= count; ++id) {
		auto monster = makeMonster("rat" + std::to_string(id));
		monster->setRemoved();
		spawn.spawnedMonsterMap[static_cast<uint32_t>(id)] = std::move(monster);
	}
	spawn.cleanup();
	EXPECT_TRUE(spawn.spawnedMonsterMap.empty());
	spawn.cleanup();
	EXPECT_TRUE(spawn.spawnedMonsterMap.empty());
}

// F-ownership-shared-cycle: a monster referencing a spawn never extends the
// spawn's lifetime; when the spawn's owner drops it, the spawn is destroyed
// while the monster lives on.
TEST(SpawnOwnershipProperty, SpawnLifetimeEndsWithItsOwnerEvenWhileMonstersReferenceIt) {
	auto spawn = std::make_shared<SpawnMonster>(Position(50, 50, 6), 3);
	auto monster = makeMonster("spawner-rat");
	monster->setSpawnMonster(spawn);

	std::weak_ptr<SpawnMonster> observer = spawn;
	EXPECT_FALSE(observer.expired());

	spawn.reset();
	EXPECT_TRUE(observer.expired()) << "monster kept the spawn alive through its reference";
	EXPECT_NE(monster, nullptr);

	monster.reset();
}
