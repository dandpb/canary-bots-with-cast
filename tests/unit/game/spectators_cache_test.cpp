/**
 * Canary - A free and open-source MMORPG server emulator
 * Copyright (c) 2019-present OpenTibiaBR <opentibiabr@outlook.com>
 * Repository: https://github.com/opentibiabr/canary
 * License: https://github.com/opentibiabr/canary/blob/main/LICENSE
 * Contributors: https://github.com/opentibiabr/canary/graphs/contributors
 * Website: https://docs.opentibiabr.com/
 */

#include "creatures/monsters/monster.hpp"
#include "creatures/monsters/monsters.hpp"
#include "creatures/players/player.hpp"
#include "game/game.hpp"
#include "items/tile.hpp"
#include "map/map.hpp"
#include "map/spectators.hpp"
#include "map/utils/mapsector.hpp"

#ifndef USE_PRECOMPILED_HEADERS
	#include <algorithm>
	#include <cstddef>
	#include <memory>
	#include <random>
	#include <string>
	#include <utility>
	#include <vector>
#endif

// The spectator cache contract that matters: a cached Spectators::find result
// is the one a fresh scan produces. Two things break it: a mutation of the
// world (a creature entering or leaving a tile) that does not reach every
// snapshot covering that tile, and a list scanned for one request served to
// another. The first test holds every cached result cell for cell against a
// useCache=false scan after every mutation of a random sequence; the others
// pin one order of requests, or one lifetime, each.

namespace {
	constexpr uint8_t CACHE_TEST_Z = 7;
	constexpr uint16_t AREA_MIN = 2048;
	constexpr uint16_t AREA_MAX = 2111;
	constexpr uint16_t AREA_SIDE = AREA_MAX - AREA_MIN + 1;
	constexpr size_t AREA_SLOTS = static_cast<size_t>(AREA_SIDE) * AREA_SIDE;
	constexpr size_t INITIAL_PLAYERS = 36;
	constexpr size_t INITIAL_MONSTERS = 8;
	constexpr size_t AREA_MAX_PLAYERS = 60;
	constexpr size_t MIN_CREATURES = 8;

	size_t slotOf(uint16_t x, uint16_t y) {
		return static_cast<size_t>(x - AREA_MIN) * AREA_SIDE + static_cast<size_t>(y - AREA_MIN);
	}

	// Sorted raw-pointer view of a snapshot, so two results compare as sets.
	std::vector<const Creature*> snapshotIds(const Spectators &spectators) {
		std::vector<const Creature*> ids;
		ids.reserve(spectators.size());
		for (const auto &creature : spectators) {
			ids.emplace_back(creature.get());
		}
		std::ranges::sort(ids);
		return ids;
	}

	class PopulatedArea {
	public:
		explicit PopulatedArea(unsigned seed) :
			rng(seed) {
			auto &map = g_game().map;
			tiles.resize(AREA_SLOTS);
			for (uint16_t x = AREA_MIN; x <= AREA_MAX; ++x) {
				for (uint16_t y = AREA_MIN; y <= AREA_MAX; ++y) {
					MapSector* sector = map.getBestMapSector(x, y);
					const auto floor = sector->createFloor(CACHE_TEST_Z);
					const auto tile = std::make_shared<DynamicTile>(Position(x, y, CACHE_TEST_Z));
					floor->setTile(x, y, tile);
					tiles[slotOf(x, y)] = tile;
				}
			}

			for (size_t cy = 0; cy < 3; ++cy) {
				for (size_t cx = 0; cx < 3; ++cx) {
					centers.emplace_back(static_cast<uint16_t>(AREA_MIN + 12 + cx * 16), static_cast<uint16_t>(AREA_MIN + 12 + cy * 16), CACHE_TEST_Z);
				}
			}

			for (size_t index = 0; index < INITIAL_PLAYERS; ++index) {
				place(std::make_shared<Player>());
			}
			for (size_t index = 0; index < INITIAL_MONSTERS; ++index) {
				place(std::make_shared<Monster>(std::make_shared<MonsterType>("spectators-cache-test")));
			}
		}

		~PopulatedArea() {
			for (const auto &entry : creatures) {
				leave(entry);
			}
			Spectators::clearCache();
		}

		// One production step: tile removal, sector switch, tile addition.
		void stepRandomCreature() {
			const size_t which = randomBelow(creatures.size());
			auto &entry = creatures[which];
			size_t target = randomSlot();
			if (target == entry.slot) {
				target = (target + 1) % AREA_SLOTS;
			}
			const auto &from = tiles[entry.slot];
			const auto &to = tiles[target];
			from->removeThing(entry.creature, 0);
			const auto fromSector = g_game().map.getMapSector(from->getPosition().x, from->getPosition().y);
			const auto toSector = g_game().map.getMapSector(to->getPosition().x, to->getPosition().y);
			if (fromSector != toSector) {
				fromSector->removeCreature(entry.creature);
				toSector->addCreature(entry.creature);
			}
			to->addThing(entry.creature);
			entry.slot = target;
		}

		void addRandomCreature() {
			place(std::make_shared<Player>());
		}

		void removeRandomCreature() {
			const size_t which = randomBelow(creatures.size());
			leave(creatures[which]);
			creatures.erase(creatures.begin() + static_cast<std::ptrdiff_t>(which));
		}

		size_t creatureCount() const {
			return creatures.size();
		}

		const std::shared_ptr<Tile> &tileAt(const Position &position) {
			return tiles[slotOf(position.x, position.y)];
		}

		const std::vector<Position> &probeCenters() const {
			return centers;
		}

	private:
		struct CreatureEntry {
			std::shared_ptr<Creature> creature;
			size_t slot;
		};

		void place(const std::shared_ptr<Creature> &creature) {
			const size_t at = randomSlot();
			tiles[at]->addThing(creature);
			const auto &position = tiles[at]->getPosition();
			g_game().map.getMapSector(position.x, position.y)->addCreature(creature);
			creatures.push_back({ creature, at });
		}

		void leave(const CreatureEntry &entry) {
			const auto &tile = tiles[entry.slot];
			if (auto* creaturesOnTile = tile->getCreatures()) {
				if (const auto it = std::ranges::find(*creaturesOnTile, entry.creature); it != creaturesOnTile->end()) {
					tile->removeThing(entry.creature, 0);
				}
			}
			const auto &position = entry.creature->getPosition();
			if (const auto sector = g_game().map.getMapSector(position.x, position.y)) {
				sector->removeCreature(entry.creature);
			}
		}

		size_t randomBelow(size_t bound) {
			return static_cast<size_t>(std::uniform_int_distribution<size_t>(0, bound - 1)(rng));
		}

		size_t randomSlot() {
			return randomBelow(AREA_SLOTS);
		}

		std::mt19937 rng;
		std::vector<std::shared_ptr<Tile>> tiles {};
		std::vector<CreatureEntry> creatures {};
		std::vector<Position> centers {};
	};
} // namespace

TEST(SpectatorsCacheTest, CachedFindMatchesFreshScanAfterEveryMutation) {
	constexpr unsigned SEED = 20261206;
	SCOPED_TRACE(testing::Message() << "seed=" << SEED);
	PopulatedArea area(SEED);

	// Every cached serve must equal the fresh scan it replaces: typed queries
	// (players/monsters) always re-filtered distance and floor on serve; an
	// all-creatures query re-filters too since the serve path drops the
	// unconditional all-type clause in checkCache. The mixes below therefore
	// cover narrow and viewport ranges for all three types.
	const auto compareOne = [](const Position &center, size_t iteration) {
		SCOPED_TRACE(testing::Message() << "iteration=" << iteration << " center=" << center.toString());

		const auto cachedPlayersWide = Spectators().find<Player>(center, true);
		const auto freshPlayersWide = Spectators().find<Player>(center, true, 0, 0, 0, 0, false);
		EXPECT_EQ(snapshotIds(cachedPlayersWide), snapshotIds(freshPlayersWide));

		const auto cachedPlayers = Spectators().find<Player>(center, false, 7, 7, 5, 5);
		const auto freshPlayers = Spectators().find<Player>(center, false, 7, 7, 5, 5, false);
		EXPECT_EQ(snapshotIds(cachedPlayers), snapshotIds(freshPlayers));

		const auto cachedMonsters = Spectators().find<Monster>(center, false, 7, 7, 5, 5);
		const auto freshMonsters = Spectators().find<Monster>(center, false, 7, 7, 5, 5, false);
		EXPECT_EQ(snapshotIds(cachedMonsters), snapshotIds(freshMonsters));

		const auto cachedMonstersWide = Spectators().find<Monster>(center, true);
		const auto freshMonstersWide = Spectators().find<Monster>(center, true, 0, 0, 0, 0, false);
		EXPECT_EQ(snapshotIds(cachedMonstersWide), snapshotIds(freshMonstersWide));

		const auto cachedAll = Spectators().find<Creature>(center, true);
		const auto freshAll = Spectators().find<Creature>(center, true, 0, 0, 0, 0, false);
		EXPECT_EQ(snapshotIds(cachedAll), snapshotIds(freshAll));

		// The full-range floor list: the narrow floor queries below are served
		// from it by distance, which is the serve path that must stay exact.
		const auto cachedAllFloor = Spectators().find<Creature>(center, false);
		const auto freshAllFloor = Spectators().find<Creature>(center, false, 0, 0, 0, 0, false);
		EXPECT_EQ(snapshotIds(cachedAllFloor), snapshotIds(freshAllFloor));

		const auto cachedAllNarrow = Spectators().find<Creature>(center, false, 7, 7, 5, 5);
		const auto freshAllNarrow = Spectators().find<Creature>(center, false, 7, 7, 5, 5, false);
		EXPECT_EQ(snapshotIds(cachedAllNarrow), snapshotIds(freshAllNarrow));

		const auto cachedAllTiny = Spectators().find<Creature>(center, false, 2, 2, 2, 2);
		const auto freshAllTiny = Spectators().find<Creature>(center, false, 2, 2, 2, 2, false);
		EXPECT_EQ(snapshotIds(cachedAllTiny), snapshotIds(freshAllTiny));
	};

	// Warm every probe with its query mix so the loop starts from a populated
	// cache, then hold cached == fresh across a random mutation sequence.
	for (const auto &center : area.probeCenters()) {
		compareOne(center, 0);
	}

	for (size_t iteration = 1; iteration <= 120; ++iteration) {
		SCOPED_TRACE(testing::Message() << "seed=" << SEED << " iteration=" << iteration);
		const size_t roll = iteration % 4;
		if (roll < 2) {
			area.stepRandomCreature();
		} else if (roll == 2 && area.creatureCount() < AREA_MAX_PLAYERS) {
			area.addRandomCreature();
		} else if (area.creatureCount() > MIN_CREATURES) {
			area.removeRandomCreature();
		}

		for (const auto &center : area.probeCenters()) {
			compareOne(center, iteration);
		}
	}
}

TEST(SpectatorsCacheTest, RangeExpansionFollowsCoverageWidening) {
	constexpr unsigned SEED = 20261207;
	SCOPED_TRACE(testing::Message() << "seed=" << SEED);
	PopulatedArea area(SEED);

	const Position center(static_cast<uint16_t>(AREA_MIN + 40), static_cast<uint16_t>(AREA_MIN + 40), CACHE_TEST_Z);

	// Narrow query first: the cache entry registers a small coverage box.
	const auto narrowBefore = Spectators().find<Player>(center, false, 2, 2, 2, 2);
	EXPECT_EQ(snapshotIds(narrowBefore), snapshotIds(Spectators().find<Player>(center, false, 2, 2, 2, 2, false)));

	// A creature walks into the ring the widened query will cover but the
	// narrow coverage did not: 3 tiles out.
	const Position ringSpot(static_cast<uint16_t>(center.x + 3), center.y, CACHE_TEST_Z);
	const auto &ringTile = area.tileAt(ringSpot);
	const auto wanderer = std::make_shared<Player>();
	ringTile->addThing(wanderer);
	g_game().map.getMapSector(ringSpot.x, ringSpot.y)->addCreature(wanderer);

	// Widen the entry, then move another creature inside the widened ring and
	// make sure the widened snapshot still tracks the world.
	const auto widened = Spectators().find<Player>(center, false, 4, 4, 4, 4);
	const auto widenedFresh = Spectators().find<Player>(center, false, 4, 4, 4, 4, false);
	EXPECT_EQ(snapshotIds(widened), snapshotIds(widenedFresh));
	EXPECT_GT(snapshotIds(widenedFresh).size(), snapshotIds(narrowBefore).size());

	const Position innerSpot(static_cast<uint16_t>(center.x + 4), center.y, CACHE_TEST_Z);
	const auto &innerTile = area.tileAt(innerSpot);
	const auto newcomer = std::make_shared<Player>();
	innerTile->addThing(newcomer);
	g_game().map.getMapSector(innerSpot.x, innerSpot.y)->addCreature(newcomer);

	const auto widenedAfter = Spectators().find<Player>(center, false, 4, 4, 4, 4);
	const auto widenedAfterFresh = Spectators().find<Player>(center, false, 4, 4, 4, 4, false);
	EXPECT_EQ(snapshotIds(widenedAfter), snapshotIds(widenedAfterFresh));

	// And the widened entry refreshes when the ring creature leaves again.
	const auto widenedIds = snapshotIds(widenedAfter);
	const auto ringIndex = std::find(widenedIds.begin(), widenedIds.end(), wanderer.get());
	EXPECT_NE(ringIndex, widenedIds.end());

	// Teardown for the creatures placed outside the area bookkeeping.
	const auto removePlaced = [](const std::shared_ptr<Player> &creature, const Position &spot, const std::shared_ptr<Tile> &tile) {
		tile->removeThing(creature, 0);
		if (const auto sector = g_game().map.getMapSector(spot.x, spot.y)) {
			sector->removeCreature(creature);
		}
	};
	removePlaced(wanderer, ringSpot, ringTile);
	removePlaced(newcomer, innerSpot, innerTile);

	const auto afterLeave = Spectators().find<Player>(center, false, 4, 4, 4, 4);
	const auto afterLeaveFresh = Spectators().find<Player>(center, false, 4, 4, 4, 4, false);
	EXPECT_EQ(snapshotIds(afterLeave), snapshotIds(afterLeaveFresh));
}

// One cache entry serves every type at its center. A wider query grows the
// entry's range: the lists of the other types were scanned with the narrower
// range, so they must not be served again for the wider one.
TEST(SpectatorsCacheTest, WiderQueryNeverServesAnotherTypesNarrowerList) {
	constexpr unsigned SEED = 20261208;
	PopulatedArea area(SEED);

	const Position center(static_cast<uint16_t>(AREA_MIN + 40), static_cast<uint16_t>(AREA_MIN + 40), CACHE_TEST_Z);

	// A monster 10 tiles out is outside the narrow window and inside the
	// viewport.
	const Position spot(static_cast<uint16_t>(center.x + 10), center.y, CACHE_TEST_Z);
	const auto &tile = area.tileAt(spot);
	const auto outlier = std::make_shared<Monster>(std::make_shared<MonsterType>("spectators-cache-outlier"));
	tile->addThing(outlier);
	g_game().map.getMapSector(spot.x, spot.y)->addCreature(outlier);

	// Narrow monsters first, so the entry's monster list is a small window.
	const auto narrowMonsters = Spectators().find<Monster>(center, false, 2, 2, 2, 2);
	const auto narrowIds = snapshotIds(narrowMonsters);
	EXPECT_EQ(narrowIds, snapshotIds(Spectators().find<Monster>(center, false, 2, 2, 2, 2, false)));
	EXPECT_EQ(std::ranges::find(narrowIds, outlier.get()), narrowIds.end());

	// A different type with the full viewport grows the entry.
	(void) Spectators().find<Player>(center, false);

	// No tile changed in between, so only the range grew: the wide monster
	// query must still be a scan over the wider range, not the narrow list.
	const auto wideMonsters = Spectators().find<Monster>(center, false);
	const auto wideMonstersFresh = Spectators().find<Monster>(center, false, 0, 0, 0, 0, false);
	const auto wideIds = snapshotIds(wideMonsters);
	EXPECT_EQ(wideIds, snapshotIds(wideMonstersFresh));
	EXPECT_NE(std::ranges::find(wideIds, outlier.get()), wideIds.end()) << "the wide monster query served the narrow list";

	tile->removeThing(outlier, 0);
	g_game().map.getMapSector(spot.x, spot.y)->removeCreature(outlier);
}

// The other order: the entry already spans the viewport when a narrow query
// is the first to scan its type. The narrow result is right for that query,
// but it must not be what the full-range query of the same type is served.
TEST(SpectatorsCacheTest, NarrowFirstQueryDoesNotNarrowTheLaterWideQuery) {
	constexpr unsigned SEED = 20261210;
	PopulatedArea area(SEED);

	const Position center(static_cast<uint16_t>(AREA_MIN + 40), static_cast<uint16_t>(AREA_MIN + 40), CACHE_TEST_Z);
	const Position spot(static_cast<uint16_t>(center.x + 10), center.y, CACHE_TEST_Z);
	const auto &tile = area.tileAt(spot);
	const auto outlier = std::make_shared<Monster>(std::make_shared<MonsterType>("spectators-cache-outlier"));
	tile->addThing(outlier);
	g_game().map.getMapSector(spot.x, spot.y)->addCreature(outlier);

	// Another type opens the entry with the full viewport.
	(void) Spectators().find<Player>(center, false);

	const auto narrowIds = snapshotIds(Spectators().find<Monster>(center, false, 2, 2, 2, 2));
	EXPECT_EQ(narrowIds, snapshotIds(Spectators().find<Monster>(center, false, 2, 2, 2, 2, false)));
	EXPECT_EQ(std::ranges::find(narrowIds, outlier.get()), narrowIds.end());

	// No tile changed in between.
	const auto wideIds = snapshotIds(Spectators().find<Monster>(center, false));
	EXPECT_EQ(wideIds, snapshotIds(Spectators().find<Monster>(center, false, 0, 0, 0, 0, false)));
	EXPECT_NE(std::ranges::find(wideIds, outlier.get()), wideIds.end()) << "the wide monster query was served the narrow one";

	tile->removeThing(outlier, 0);
	g_game().map.getMapSector(spot.x, spot.y)->removeCreature(outlier);
}

// An all-creatures request narrower than the entry is filtered by distance
// like any other: it used to be handed the whole cached list.
TEST(SpectatorsCacheTest, NarrowCreatureQueryIsFilteredByDistance) {
	constexpr unsigned SEED = 20261211;
	PopulatedArea area(SEED);

	const Position center(static_cast<uint16_t>(AREA_MIN + 40), static_cast<uint16_t>(AREA_MIN + 40), CACHE_TEST_Z);
	const Position spot(static_cast<uint16_t>(center.x + 10), center.y, CACHE_TEST_Z);
	const auto &tile = area.tileAt(spot);
	const auto outlier = std::make_shared<Monster>(std::make_shared<MonsterType>("spectators-cache-outlier"));
	tile->addThing(outlier);
	g_game().map.getMapSector(spot.x, spot.y)->addCreature(outlier);

	const auto wideIds = snapshotIds(Spectators().find<Creature>(center, false));
	EXPECT_NE(std::ranges::find(wideIds, outlier.get()), wideIds.end()) << "the default range does not reach the outlier";

	const auto narrowIds = snapshotIds(Spectators().find<Creature>(center, false, 2, 2, 2, 2));
	EXPECT_EQ(narrowIds, snapshotIds(Spectators().find<Creature>(center, false, 2, 2, 2, 2, false)));
	EXPECT_EQ(std::ranges::find(narrowIds, outlier.get()), narrowIds.end()) << "the narrow creature query was served the wide list";

	tile->removeThing(outlier, 0);
	g_game().map.getMapSector(spot.x, spot.y)->removeCreature(outlier);
}

// Snapshots own their creatures. A creature that leaves its tile must not be
// kept alive by a stale snapshot until its center happens to be queried again.
TEST(SpectatorsCacheTest, SnapshotReleasesCreaturesWhenTheirTileChanges) {
	constexpr unsigned SEED = 20261209;
	PopulatedArea area(SEED);

	const Position center(static_cast<uint16_t>(AREA_MIN + 40), static_cast<uint16_t>(AREA_MIN + 40), CACHE_TEST_Z);
	const Position spot(static_cast<uint16_t>(center.x + 2), static_cast<uint16_t>(center.y + 2), CACHE_TEST_Z);
	const auto &tile = area.tileAt(spot);
	const auto sector = g_game().map.getMapSector(spot.x, spot.y);

	std::weak_ptr<Creature> observer;
	{
		const auto creature = std::make_shared<Player>();
		observer = creature;
		tile->addThing(creature);
		sector->addCreature(creature);
		const auto cachedIds = snapshotIds(Spectators().find<Creature>(center, false, 2, 2, 2, 2));
		EXPECT_NE(std::ranges::find(cachedIds, creature.get()), cachedIds.end());
	}

	// Owners left: the tile and the cache entry.
	ASSERT_FALSE(observer.expired());
	{
		// A copy: removeThing erases the tile's own reference.
		const auto onTile = tile->getCreatures()->front();
		tile->removeThing(onTile, 0);
		sector->removeCreature(onTile);
	}
	EXPECT_TRUE(observer.expired()) << "the spectator cache kept the creature alive";
}
