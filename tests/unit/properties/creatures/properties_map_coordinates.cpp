/**
 * Canary - A free and open-source MMORPG server emulator
 * Copyright (c) 2019-present OpenTibiaBR <opentibiabr@outlook.com>
 * Repository: https://github.com/opentibiabr/canary
 * License: https://github.com/opentibiabr/canary/blob/main/LICENSE
 */

// F-map-coordinate-range: any position used to index the map is validated
// (z < MAP_MAX_LAYERS, non-degenerate 0,0,0) before tile lookup. getTile is a
// total function over the whole position domain: it never reads out of bounds
// and resolves a placed tile exactly.

#include "map/map.hpp"
#include "map/utils/mapsector.hpp"

#ifndef USE_PRECOMPILED_HEADERS
	#include <cstdint>
	#include <random>
	#include <tuple>
	#include <vector>
#endif

namespace {
	// Flags-only tiles: materializing a cached tile through getTile must not
	// depend on the item registry, which is empty in unit tests.
	BasicTile flaggedTile(uint32_t flags) {
		BasicTile tile;
		tile.type = TILESTATE_NONE;
		tile.flags = flags;
		return tile;
	}

	template <typename T>
	T pick(std::mt19937 &rng, const std::vector<T> &pool) {
		return pool[std::uniform_int_distribution<size_t>(0, pool.size() - 1)(rng)];
	}
} // namespace

// Over the full position domain (x, y in [0, 65535], z in [0, 255]), getTile
// either returns a tile or nullptr — never anything out of bounds — and a
// placed tile resolves at exactly its own position. Coordinates that are
// invalid by contract (z >= MAP_MAX_LAYERS, the degenerate 0,0,0) resolve to
// nullptr even when a tile was written there through the writer path.
TEST(MapCoordinatesProperty, GetTileIsTotalAndResolvesExactlyThePlacedTiles) {
	for (unsigned seed = 1; seed <= 6; ++seed) {
		SCOPED_TRACE("seed = " + std::to_string(seed));
		std::mt19937 rng(seed * 314159u);
		Map map;

		static const std::vector<uint16_t> xPool = { 0, 1, 42, 100, 1023, 32768, 65535 };
		static const std::vector<uint16_t> yPool = { 0, 1, 7, 200, 1023, 40000, 65535 };
		static const std::vector<uint8_t> zPool = { 0, 1, 7, 15 };
		static const std::vector<uint8_t> invalidZPool = { 16, 17, 31, 64, 128, 255 };

		// Place tiles, including the degenerate (0,0,0) corner separately: the
		// writer accepts it, the reader must treat it as invalid by contract,
		// so it never joins the resolvable placed set.
		std::vector<std::tuple<uint16_t, uint16_t, uint8_t>> placed;
		for (int step = 0; step < 40; ++step) {
			const auto x = pick(rng, xPool);
			const auto y = pick(rng, yPool);
			const auto z = pick(rng, zPool);
			if (x == 0 && y == 0 && z == 0) {
				continue;
			}
			map.setBasicTile(x, y, z, flaggedTile(static_cast<uint32_t>(1 + (step % 7))));
			placed.emplace_back(x, y, z);
		}
		map.setBasicTile(0, 0, 0, flaggedTile(1u));

		for (const auto &[x, y, z] : placed) {
			const auto tile = map.getTile(x, y, z);
			ASSERT_NE(tile, nullptr) << "missing placed tile at " << x << "," << y << "," << static_cast<int>(z);
			EXPECT_EQ(tile->getPosition().x, x);
			EXPECT_EQ(tile->getPosition().y, y);
			EXPECT_EQ(tile->getPosition().z, z);
		}

		// The degenerate coordinate is never a valid lookup.
		EXPECT_EQ(map.getTile(0, 0, 0), nullptr);

		// Floors past MAP_MAX_LAYERS never resolve.
		for (int step = 0; step < 40; ++step) {
			const auto x = pick(rng, xPool);
			const auto y = pick(rng, yPool);
			const auto z = pick(rng, invalidZPool);
			EXPECT_EQ(map.getTile(x, y, z), nullptr) << "floor " << static_cast<int>(z) << " must not resolve at " << x << "," << y;
		}

		// Unplaced coordinates on valid floors return nullptr without crashing.
		for (int step = 0; step < 40; ++step) {
			const auto x = static_cast<uint16_t>(1000 + step * 13);
			const auto y = static_cast<uint16_t>(2000 + step * 17);
			EXPECT_EQ(map.getTile(x, y, pick(rng, zPool)), nullptr);
		}

		// The Position overload agrees with the coordinate overload.
		for (const auto &[x, y, z] : placed) {
			const Position pos(x, y, z);
			const auto byPosition = map.getTile(pos);
			ASSERT_NE(byPosition, nullptr) << pos.toString();
			EXPECT_EQ(byPosition->getPosition(), pos) << pos.toString();
		}
	}
}
