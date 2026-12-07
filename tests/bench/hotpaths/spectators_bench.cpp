/**
 * Canary - A free and open-source MMORPG server emulator
 * Copyright (©) 2019-2023 OpenTibiaBR <opentibiabr@outlook.com>
 * Repository: https://github.com/opentibiabr/canary
 * License: https://github.com/opentibiabr/canary/blob/main/LICENSE
 * Contributors: https://github.com/opentibiabr/canary/graphs/contributors
 * Website: https://docs.opentibiabr.com/
 */

#include "creatures/monsters/monster.hpp"
#include "creatures/monsters/monsters.hpp"
#include "creatures/players/player.hpp"
#include "items/item.hpp"
#include "game/game.hpp"
#include "items/tile.hpp"
#include "map/map.hpp"
#include "map/spectators.hpp"
#include "map/utils/mapsector.hpp"

#ifndef USE_PRECOMPILED_HEADERS
	#include <algorithm>
	#include <cctype>
	#include <cstdio>
	#include <cstdlib>
	#include <cstring>
	#include <ctime>
	#include <memory>
	#include <random>
	#include <vector>
#endif

// Benchmark: the global spectator cache (Spectators::find with useCache=true)
// under a dense, moving population. Every creature step mutates a tile, and
// the mutation policy decides which cached snapshots survive it.
//
// The fixture is a 96x96 block of real tiles on g_game().map spanning several
// sectors, populated with players and monsters placed through the production
// path (Tile::addThing + MapSector::addCreature). A "step" reproduces the tile
// and sector mutations of Map::moveCreature without the spectator scans and
// protocol fanout; a "round" issues the find mix of 16 query centers (players
// and creatures over the viewport, monsters in a small window), the way bots,
// monsters and brain observation query the world.
//
// Timings use thread CPU time, so other processes cannot skew them. Nothing
// here asserts on timing: the numbers are the deliverable.
//
// CANARY_BENCH_BATCH raises the rounds per batch (default 64);
// CANARY_BENCH_SEED changes the churn pattern (default 20261206).

namespace {
	constexpr uint8_t BENCH_Z = 7;
	constexpr uint16_t REGION_MIN = 1024;
	constexpr uint16_t REGION_MAX = 1119;
	constexpr uint16_t REGION_SIDE = REGION_MAX - REGION_MIN + 1;
	constexpr size_t BENCH_TILES = static_cast<size_t>(REGION_SIDE) * REGION_SIDE;
	constexpr size_t BENCH_PLAYERS = 128;
	constexpr size_t BENCH_MONSTERS = 16;
	constexpr size_t BENCH_CENTERS = 16; // 4x4 grid, 24 tiles apart
	constexpr size_t FINDS_PER_ROUND = BENCH_CENTERS * 3;
	constexpr size_t DEFAULT_BATCH = 64;
	constexpr size_t BATCHES = 9;
	constexpr unsigned long DEFAULT_SEED = 20261206;

	// Keeps benchmark results alive so no case can be optimised away.
	size_t g_movementSink = 0;

	double threadCpuNanoseconds() {
		timespec now {};
		clock_gettime(CLOCK_THREAD_CPUTIME_ID, &now);
		return static_cast<double>(now.tv_sec) * 1e9 + static_cast<double>(now.tv_nsec);
	}

	unsigned long environmentNumber(const char* name, unsigned long fallback) {
		const char* value = std::getenv(name);
		if (!value || !*value || !std::isdigit(static_cast<unsigned char>(value[0]))) {
			return fallback;
		}
		return std::strtoul(value, nullptr, 10);
	}

	class SpectatorsBench {
	public:
		explicit SpectatorsBench(unsigned long seed) :
			rng(seed) {
			// Inject one ground item type (the item-creation test pattern) so
			// every tile carries ground, the way production walkable tiles do;
			// Tile::queryAdd rejects ground-less tiles.
			auto &itemTypes = Item::items.getItems();
			originalGroundType = 4526 < itemTypes.size() ? std::optional<ItemType>(std::move(itemTypes[4526])) : std::nullopt;
			if (itemTypes.size() <= 4526) {
				itemTypes.resize(4527);
			}
			itemTypes[4526] = ItemType {};
			itemTypes[4526].group = ITEM_GROUP_GROUND;

			auto &map = g_game().map;
			tiles.resize(BENCH_TILES);
			for (uint16_t x = REGION_MIN; x <= REGION_MAX; ++x) {
				for (uint16_t y = REGION_MIN; y <= REGION_MAX; ++y) {
					MapSector* sector = map.getBestMapSector(x, y);
					const auto floor = sector->createFloor(BENCH_Z);
					const auto tile = std::make_shared<DynamicTile>(Position(x, y, BENCH_Z));
					tile->addThing(Item::CreateItem(4526));
					floor->setTile(x, y, tile);
					tiles[slotOf(x, y)] = tile;
				}
			}
			placeNewCreatures();
		}

		~SpectatorsBench() {
			// Take the population back off the shared map so other cases in
			// this executable start from a clean world.
			for (const auto &entry : creatures) {
				leave(entry.creature, *tiles[entry.slot]);
			}
			auto &itemTypes = Item::items.getItems();
			if (originalGroundType) {
				itemTypes[4526] = std::move(*originalGroundType);
			}
		}

		const std::shared_ptr<Creature> &creatureAt(size_t which) const {
			return creatures[which].creature;
		}

		// The tile `dx`/`dy` away from a creature, wrapped so it always lies
		// inside the fixture region and is backed by a real tile.
		std::shared_ptr<Tile> neighborTile(size_t which, int dx, int dy) const {
			const auto &entry = creatures[which];
			const auto &pos = tiles[entry.slot]->getPosition();
			int32_t nx = static_cast<int32_t>(pos.x) + dx;
			int32_t ny = static_cast<int32_t>(pos.y) + dy;
			if (nx < REGION_MIN) {
				nx = REGION_MAX;
			} else if (nx > REGION_MAX) {
				nx = REGION_MIN;
			}
			if (ny < REGION_MIN) {
				ny = REGION_MAX;
			} else if (ny > REGION_MAX) {
				ny = REGION_MIN;
			}
			return tiles[slotOf(static_cast<uint16_t>(nx), static_cast<uint16_t>(ny))];
		}

		// The tile and sector mutations of Map::moveCreature: remove from the
		// old tile, switch sector ownership, add to the new tile. Returns
		// false if the creature already stands on that tile.
		bool stepCreatureTo(size_t which, const std::shared_ptr<Tile> &to) {
			auto &entry = creatures[which];
			const auto &from = tiles[entry.slot];
			if (from == to) {
				return false;
			}
			from->removeThing(entry.creature, 0);
			const auto fromSector = g_game().map.getMapSector(from->getPosition().x, from->getPosition().y);
			const auto toSector = g_game().map.getMapSector(to->getPosition().x, to->getPosition().y);
			if (fromSector != toSector) {
				fromSector->removeCreature(entry.creature);
				toSector->addCreature(entry.creature);
			}
			to->addThing(entry.creature);
			entry.slot = slotOf(to->getPosition().x, to->getPosition().y);
			return true;
		}

		// The tile and sector mutations of Map::moveCreature: remove from the
		// old tile, switch sector ownership, add to the new tile.
		void stepRandomCreature() {
			const size_t which = randomBelow(creatures.size());
			size_t target = randomSlot();
			if (target == creatures[which].slot) {
				target = (target + 1) % BENCH_TILES;
			}
			stepCreatureTo(which, tiles[target]);
		}

		// The find mix of one query center over the viewport (players, all
		// creatures, multifloor) and one small monster window, like the heavy
		// production call sites.
		void findAt(const Position &center) {
			const auto players = Spectators().find<Player>(center, true);
			const auto monsters = Spectators().find<Monster>(center, false, 7, 7, 5, 5);
			const auto everyone = Spectators().find<Creature>(center, true);
			sink += players.size() + monsters.size() + everyone.size();
		}

		void findRound() {
			for (const auto &center : centers) {
				findAt(center);
			}
		}

		size_t consumed() const {
			return sink;
		}

	private:
		struct CreatureEntry {
			std::shared_ptr<Creature> creature;
			size_t slot;
		};

		static size_t slotOf(uint16_t x, uint16_t y) {
			return static_cast<size_t>(x - REGION_MIN) * REGION_SIDE + static_cast<size_t>(y - REGION_MIN);
		}

		static void leave(const std::shared_ptr<Creature> &creature, Tile &tile) {
			if (auto* creaturesOnTile = tile.getCreatures()) {
				if (const auto it = std::ranges::find(*creaturesOnTile, creature); it != creaturesOnTile->end()) {
					tile.removeThing(creature, 0);
				}
			}
			const auto &position = creature->getPosition();
			if (const auto sector = g_game().map.getMapSector(position.x, position.y)) {
				sector->removeCreature(creature);
			}
		}

		size_t randomBelow(size_t bound) {
			return static_cast<size_t>(std::uniform_int_distribution<size_t>(0, bound - 1)(rng));
		}

		size_t randomSlot() {
			return randomBelow(BENCH_TILES);
		}

		void placeNewCreatures() {
			auto &map = g_game().map;
			centers.reserve(BENCH_CENTERS);
			for (size_t cy = 0; cy < 4; ++cy) {
				for (size_t cx = 0; cx < 4; ++cx) {
					centers.emplace_back(static_cast<uint16_t>(REGION_MIN + 12 + cx * 24), static_cast<uint16_t>(REGION_MIN + 12 + cy * 24), BENCH_Z);
				}
			}
			for (size_t index = 0; index < BENCH_PLAYERS; ++index) {
				place(std::make_shared<Player>());
			}
			for (size_t index = 0; index < BENCH_MONSTERS; ++index) {
				place(std::make_shared<Monster>(std::make_shared<MonsterType>("spectators-bench")));
			}
		}

		void place(const std::shared_ptr<Creature> &creature) {
			const size_t at = randomSlot();
			tiles[at]->addThing(creature);
			const auto &position = tiles[at]->getPosition();
			g_game().map.getMapSector(position.x, position.y)->addCreature(creature);
			creatures.push_back({ creature, at });
		}

		std::mt19937 rng;
		std::vector<std::shared_ptr<Tile>> tiles {};
		std::vector<CreatureEntry> creatures {};
		std::vector<Position> centers {};
		std::optional<ItemType> originalGroundType;
		size_t sink { 0 };
	};

	// Median over BATCHES batches of the thread-CPU cost per iteration, with
	// and without the find round so the churn's own cost can be subtracted.
	template <typename Prepare>
	std::pair<double, double> measure(SpectatorsBench &bench, size_t rounds, Prepare prepare) {
		for (size_t iteration = 0; iteration < rounds; ++iteration) {
			prepare();
			bench.findRound();
		}
		std::vector<double> withFinds;
		std::vector<double> prepareOnly;
		withFinds.reserve(BATCHES);
		prepareOnly.reserve(BATCHES);
		for (size_t batch = 0; batch < BATCHES; ++batch) {
			double start = threadCpuNanoseconds();
			for (size_t iteration = 0; iteration < rounds; ++iteration) {
				prepare();
			}
			prepareOnly.push_back((threadCpuNanoseconds() - start) / static_cast<double>(rounds));

			start = threadCpuNanoseconds();
			for (size_t iteration = 0; iteration < rounds; ++iteration) {
				prepare();
				bench.findRound();
			}
			withFinds.push_back((threadCpuNanoseconds() - start) / static_cast<double>(rounds));
		}
		std::ranges::sort(withFinds);
		std::ranges::sort(prepareOnly);
		return { withFinds[withFinds.size() / 2], prepareOnly[prepareOnly.size() / 2] };
	}

	void report(const char* name, const std::pair<double, double> &sample) {
		const double findsOnly = sample.first - sample.second;
		std::printf("BENCH spectators_find  %-9s %10.1f ns/find  (steps alone: %10.1f ns/step)\n", name, findsOnly / static_cast<double>(FINDS_PER_ROUND), sample.second);
	}
} // namespace

TEST(SpectatorsBench, FindUnderChurn) {
	const size_t rounds = static_cast<size_t>(environmentNumber("CANARY_BENCH_BATCH", DEFAULT_BATCH));
	SpectatorsBench bench(environmentNumber("CANARY_BENCH_SEED", DEFAULT_SEED));
	std::printf("BENCH spectators_find batch=%zu region=96x96 tiles=%zu creatures=%zu centers=%zu finds/round=%zu\n", rounds, BENCH_TILES, BENCH_PLAYERS + BENCH_MONSTERS, BENCH_CENTERS, FINDS_PER_ROUND);

	// Warm every query center once so the hits case starts from a full cache.
	bench.findRound();

	report("hits", measure(bench, rounds, [] {}));

	for (const size_t steps : { size_t { 1 }, size_t { 4 }, size_t { 16 } }) {
		const auto churn = [&bench, steps] {
			for (size_t step = 0; step < steps; ++step) {
				bench.stepRandomCreature();
			}
		};
		char name[32];
		std::snprintf(name, sizeof(name), "steps=%zu", steps);
		report(name, measure(bench, rounds, churn));
	}

	// Sink so the find results cannot be optimised away.
	std::printf("BENCH spectators_find sink=%zu\n", bench.consumed());
}

// Benchmark: the per-step tile work of the movement chain. Every creature
// step pays Map::getTile (sector hash + floor lock + tile lock), a
// Tile::queryAdd for the destination, and the tile/sector mutations. The
// queryAdd/getTile calls are per-call constants; the mutations carry the
// cache invalidation policy compared by the FindUnderChurn case above.
TEST(MovementTilesBench, StepTileWork) {
	const size_t rounds = static_cast<size_t>(environmentNumber("CANARY_BENCH_BATCH", DEFAULT_BATCH));
	SpectatorsBench bench(environmentNumber("CANARY_BENCH_SEED", DEFAULT_SEED));
	auto &map = g_game().map;
	std::printf("BENCH movement_tiles batch=%zu\n", rounds);

	constexpr int32_t DIRECTIONS[4][2] = { { 1, 0 }, { 0, 1 }, { -1, 0 }, { 0, -1 } };

	const auto sample = [&rounds](const char* name, auto &&body) {
		// Warm once so tile materialization is out of the measurement.
		body();
		std::vector<double> samples;
		samples.reserve(BATCHES);
		for (size_t batch = 0; batch < BATCHES; ++batch) {
			const double start = threadCpuNanoseconds();
			for (size_t iteration = 0; iteration < rounds; ++iteration) {
				body();
			}
			samples.push_back((threadCpuNanoseconds() - start) / static_cast<double>(rounds));
		}
		std::ranges::sort(samples);
		std::printf("BENCH movement_tiles %-11s %10.1f ns/call\n", name, samples[samples.size() / 2]);
	};

	sample("getTile", [&map, &bench] {
		const auto tile = bench.neighborTile(0, 1, 0);
		g_movementSink += tile != nullptr ? 1 : 0;
	});

	sample("queryAdd", [&map, &bench] {
		const auto &mover = bench.creatureAt(0);
		const auto tile = bench.neighborTile(0, 1, 0);
		if (tile) {
			g_movementSink += tile->queryAdd(0, mover, 1, 0) == RETURNVALUE_NOERROR ? 1 : 0;
		}
	});

	sample("step", [&map, &bench, &directions = DIRECTIONS] {
		// One step's tile chain, the way Game::internalMoveCreature runs it:
		// probe the destination tile, queryAdd the mover, then mutate. The
		// probe direction rotates so the mover wanders the region instead of
		// walking off one edge.
		static size_t direction = 0;
		const auto [dx, dy] = directions[direction++ % 4];
		const auto toTile = bench.neighborTile(0, dx, dy);
		const auto &mover = bench.creatureAt(0);
		if (toTile && toTile->queryAdd(0, mover, 1, 0) == RETURNVALUE_NOERROR) {
			g_movementSink += bench.stepCreatureTo(0, toTile) ? 1 : 0;
		}
	});

	std::printf("BENCH movement_tiles sink=%zu\n", g_movementSink);
}
