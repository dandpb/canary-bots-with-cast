/**
 * Canary - A free and open-source MMORPG server emulator
 * Copyright (c) 2019-present OpenTibiaBR <opentibiabr@outlook.com>
 * Repository: https://github.com/opentibiabr/canary
 * License: https://github.com/opentibiabr/canary/blob/main/LICENSE
 */

// F-map-loading-cache: cache keys are injective over (flags, groundId, itemId)
// tuples, so a cached BasicTile is only ever returned for a request with the
// same content. Two hash-collision bugs (8b8c3e552, 14c2ad9df) were burned by
// exactly this; the property reads tiles back through the sector floors, which
// is what the map loader does, and compares content.

#include "items/tile.hpp"
#include "map/map.hpp"
#include "map/utils/mapsector.hpp"

#ifndef USE_PRECOMPILED_HEADERS
	#include <cstdint>
	#include <random>
	#include <vector>
#endif

namespace {
	struct TileContent {
		uint32_t flags = 0;
		bool hasGround = false;
		uint16_t groundId = 0;
		std::vector<uint16_t> itemIds;
	};

	template <typename T>
	T pick(std::mt19937 &rng, const std::vector<T> &pool) {
		return pool[std::uniform_int_distribution<size_t>(0, pool.size() - 1)(rng)];
	}

	TileContent makeTileContent(std::mt19937 &rng) {
		static const std::vector<uint32_t> flagPool = {
			0,
			1,
			2,
			4,
			TILESTATE_PROTECTIONZONE,
			static_cast<uint32_t>(TILESTATE_PROTECTIONZONE) | 64u,
			0x101u,
			0x10001u,
		};
		// Item ids past 4096 overlap low ids under any packing narrower than
		// the full 16 bits, so the generator reaches the collision-prone
		// boundaries directly.
		static const std::vector<uint16_t> idPool = { 100, 4526, 4095, 4096, 4097, 17700, 65535 };

		TileContent content;
		content.flags = pick(rng, flagPool);
		content.hasGround = std::uniform_int_distribution<int>(0, 3)(rng) != 0;
		if (content.hasGround) {
			content.groundId = pick(rng, idPool);
		}
		const auto itemCount = std::uniform_int_distribution<int>(0, 2)(rng);
		for (int i = 0; i < itemCount; ++i) {
			// Duplicates are allowed: two stacked equal items are legal content.
			content.itemIds.push_back(pick(rng, idPool));
		}
		return content;
	}

	BasicTile buildBasicTile(Map &map, const TileContent &content) {
		BasicTile tile;
		tile.flags = content.flags;
		tile.type = TILESTATE_NONE;
		if (content.hasGround) {
			tile.ground = map.getBasicItemFromCache(content.groundId);
		}
		for (const auto itemId : content.itemIds) {
			tile.items.push_back(map.getBasicItemFromCache(itemId));
		}
		return tile;
	}

	bool sameContent(const BasicTile &tile, const TileContent &content) {
		if (tile.flags != content.flags) {
			return false;
		}
		if (content.hasGround != static_cast<bool>(tile.ground)) {
			return false;
		}
		if (content.hasGround && tile.ground->id != content.groundId) {
			return false;
		}
		if (tile.items.size() != content.itemIds.size()) {
			return false;
		}
		for (size_t i = 0; i < tile.items.size(); ++i) {
			if (!tile.items[i] || tile.items[i]->id != content.itemIds[i]) {
				return false;
			}
		}
		return true;
	}

	const BasicTile* readBack(Map &map, uint16_t x, uint16_t y, uint8_t z) {
		auto* sector = map.getMapSector(x, y);
		if (!sector) {
			return nullptr;
		}
		const auto floor = sector->getFloor(z);
		if (!floor) {
			return nullptr;
		}
		return floor->getTileCache(x, y);
	}
} // namespace

// For any sequence of tiles written through the map loader path, every read
// returns the exact content that was written: a cache hit never substitutes a
// tile with different flags, ground or items.
TEST(MapCacheProperty, TileCacheRoundTripPreservesContentForEveryFastPath) {
	for (unsigned seed = 1; seed <= 8; ++seed) {
		SCOPED_TRACE("seed = " + std::to_string(seed));
		std::mt19937 rng(seed * 2718281u);

		Map map;
		map.flush();

		for (int step = 0; step < 150; ++step) {
			const auto content = makeTileContent(rng);
			// Spread positions over several sectors, all on valid floors.
			const auto x = static_cast<uint16_t>(90 + step % 100);
			const auto y = static_cast<uint16_t>(90 + (step * 7) % 100);
			const auto z = static_cast<uint8_t>(6 + (step % 3));

			const auto written = buildBasicTile(map, content);
			map.setBasicTile(x, y, z, written);

			const auto* read = readBack(map, x, y, z);
			ASSERT_NE(read, nullptr) << "step " << step << " at " << x << "," << y << "," << static_cast<int>(z);
			EXPECT_TRUE(sameContent(*read, content)) << "step " << step << " at " << x << "," << y << "," << static_cast<int>(z);
		}

		map.flush();
	}
}

// An empty tile shares its cache entry with every other empty tile (content
// equal), but a tile must never read back non-empty, and a non-empty tile must
// never read back as a different non-empty one — including the boundary where
// only the flag differs.
TEST(MapCacheProperty, FlagDifferenceIsNeverCollapsedByTheCache) {
	Map map;
	map.flush();

	const std::vector<uint32_t> flags = { 0, 1, 2, 4, TILESTATE_PROTECTIONZONE, static_cast<uint32_t>(TILESTATE_PROTECTIONZONE) | 1u };
	int slot = 0;
	for (const auto flagA : flags) {
		for (const auto flagB : flags) {
			SCOPED_TRACE("flags " + std::to_string(flagA) + " then " + std::to_string(flagB));
			const auto y = static_cast<uint16_t>(200 + slot);
			++slot;

			TileContent first;
			first.flags = flagA;
			first.hasGround = true;
			first.groundId = 4526;
			map.setBasicTile(500, y, 7, buildBasicTile(map, first));
			const auto* readFirst = readBack(map, 500, y, 7);
			ASSERT_NE(readFirst, nullptr);
			EXPECT_TRUE(sameContent(*readFirst, first));

			TileContent second;
			second.flags = flagB;
			second.hasGround = true;
			second.groundId = 4526;
			map.setBasicTile(501, y, 7, buildBasicTile(map, second));
			const auto* readSecond = readBack(map, 501, y, 7);
			ASSERT_NE(readSecond, nullptr);
			EXPECT_TRUE(sameContent(*readSecond, second));

			// The first tile still reads back what was written there.
			const auto* readFirstAgain = readBack(map, 500, y, 7);
			ASSERT_NE(readFirstAgain, nullptr);
			EXPECT_TRUE(sameContent(*readFirstAgain, first));
		}
	}

	map.flush();
}
