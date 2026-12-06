/**
 * Canary - A free and open-source MMORPG server emulator
 * Copyright (©) 2019-2023 OpenTibiaBR <opentibiabr@outlook.com>
 * Repository: https://github.com/opentibiabr/canary
 * License: https://github.com/opentibiabr/canary/blob/main/LICENSE
 * Contributors: https://github.com/opentibiabr/canary/graphs/contributors
 * Website: https://docs.opentibiabr.com/
 */

#include "creatures/players/player.hpp"
#include "items/tile.hpp"
#include "map/map.hpp"

#ifndef USE_PRECOMPILED_HEADERS
	#include <algorithm>
	#include <cctype>
	#include <cstdio>
	#include <cstdlib>
	#include <ctime>
	#include <memory>
	#include <random>
	#include <vector>
#endif

// Benchmark: Map::getNavigationSnapshot, the region capture every monster
// follow-path compute takes on the dispatcher thread.
//
// The fixture is a 32x32 block of real tiles (sectors 2..3 on both axes) with a
// few creature-carrying tiles. Each case prepares some churn and then issues
// one region request:
//   moves=0     nothing changed since the previous request (pure cache hit)
//   moves=N     N creatures relocated inside the region before the request
//   topology=1  one tile flagged as topology-changed before the request
// Timings use thread CPU time, so other processes on the machine cannot skew
// them. Nothing here asserts on timing: the numbers are the deliverable.
//
// CANARY_BENCH_BATCH raises the requests per batch (default 64) for a precise
// run; CANARY_BENCH_SEED changes the relocation pattern (default 20261206).

namespace {
	constexpr uint8_t BENCH_Z = 7;
	constexpr uint16_t REGION_MIN = 32;
	constexpr uint16_t REGION_MAX = 63;
	constexpr uint16_t REGION_SIDE = REGION_MAX - REGION_MIN + 1;
	constexpr size_t BENCH_TILES = static_cast<size_t>(REGION_SIDE) * REGION_SIDE;
	constexpr Position BENCH_CENTER(48, 48, BENCH_Z);
	constexpr uint8_t BENCH_RADIUS = 12;
	constexpr size_t BENCH_CREATURES = 16;
	constexpr size_t DEFAULT_BATCH = 64;
	constexpr size_t BATCHES = 9;
	constexpr unsigned long DEFAULT_SEED = 20261206;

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

	class NavigationBench {
	public:
		explicit NavigationBench(unsigned long seed) :
			rng(seed) {
			tiles.resize(BENCH_TILES);
			for (uint16_t x = REGION_MIN; x <= REGION_MAX; ++x) {
				for (uint16_t y = REGION_MIN; y <= REGION_MAX; ++y) {
					MapSector* sector = map.getBestMapSector(x, y);
					const auto floor = sector->createFloor(BENCH_Z);
					const auto tile = std::make_shared<DynamicTile>(Position(x, y, BENCH_Z));
					floor->setTile(x, y, tile);
					tiles[slotOf(x, y)] = tile;
				}
			}
			for (size_t index = 0; index < BENCH_CREATURES; ++index) {
				auto creature = std::make_shared<Player>();
				const size_t at = randomSlot();
				tiles[at]->makeCreatures()->push_back(creature);
				occupied.push_back(at);
				creatures.push_back(std::move(creature));
			}
		}

		// Same two marks Tile::addThing / Tile::removeThing make for a step.
		void relocateRandomCreature() {
			const size_t which = randomBelow(creatures.size());
			size_t target = randomSlot();
			if (target == occupied[which]) {
				target = (target + 1) % BENCH_TILES;
			}
			const auto &from = tiles[occupied[which]];
			const auto &to = tiles[target];
			auto* fromCreatures = from->getCreatures();
			fromCreatures->erase(std::ranges::find(*fromCreatures, creatures[which]));
			to->makeCreatures()->push_back(creatures[which]);
			map.markNavigationOccupancyChanged(from->getPosition());
			map.markNavigationOccupancyChanged(to->getPosition());
			occupied[which] = target;
		}

		void markRandomTopologyChange() {
			map.markNavigationTopologyChanged(tiles[randomSlot()]->getPosition());
		}

		void request() {
			// Keep the capture alive so it is not optimised into something
			// cheaper than the production call.
			current = map.getNavigationSnapshot(BENCH_CENTER, BENCH_RADIUS);
		}

	private:
		static size_t slotOf(uint16_t x, uint16_t y) {
			return static_cast<size_t>(x - REGION_MIN) * REGION_SIDE + static_cast<size_t>(y - REGION_MIN);
		}

		size_t randomBelow(size_t bound) {
			return static_cast<size_t>(std::uniform_int_distribution<size_t>(0, bound - 1)(rng));
		}

		size_t randomSlot() {
			return randomBelow(BENCH_TILES);
		}

		Map map;
		std::mt19937 rng;
		std::vector<std::shared_ptr<Tile>> tiles {};
		std::vector<std::shared_ptr<Player>> creatures {};
		std::vector<size_t> occupied {};
		std::shared_ptr<const NavRegionSnapshot> current;
	};

	// Median over BATCHES batches of the thread-CPU cost per iteration, with
	// and without the region request so the churn's own cost can be subtracted.
	template <typename Prepare>
	std::pair<double, double> measure(NavigationBench &bench, size_t requests, Prepare prepare) {
		for (size_t iteration = 0; iteration < requests; ++iteration) {
			prepare();
			bench.request();
		}
		std::vector<double> withRequest;
		std::vector<double> prepareOnly;
		withRequest.reserve(BATCHES);
		prepareOnly.reserve(BATCHES);
		for (size_t batch = 0; batch < BATCHES; ++batch) {
			double start = threadCpuNanoseconds();
			for (size_t iteration = 0; iteration < requests; ++iteration) {
				prepare();
			}
			prepareOnly.push_back((threadCpuNanoseconds() - start) / static_cast<double>(requests));

			start = threadCpuNanoseconds();
			for (size_t iteration = 0; iteration < requests; ++iteration) {
				prepare();
				bench.request();
			}
			withRequest.push_back((threadCpuNanoseconds() - start) / static_cast<double>(requests));
		}
		std::ranges::sort(withRequest);
		std::ranges::sort(prepareOnly);
		return { withRequest[withRequest.size() / 2], prepareOnly[prepareOnly.size() / 2] };
	}

	void report(const char* name, const std::pair<double, double> &sample) {
		std::printf("BENCH navigation_snapshot %-11s %10.1f ns/request  (churn alone: %.1f ns)\n", name, sample.first, sample.second);
	}
} // namespace

TEST(NavigationSnapshotBench, RegionRequestUnderChurn) {
	const size_t requests = static_cast<size_t>(environmentNumber("CANARY_BENCH_BATCH", DEFAULT_BATCH));
	NavigationBench bench(environmentNumber("CANARY_BENCH_SEED", DEFAULT_SEED));
	std::printf("BENCH navigation_snapshot batch=%zu region=radius%u tiles=%zu creatures=%zu\n", requests, BENCH_RADIUS, BENCH_TILES, BENCH_CREATURES);

	// Build every sector of the region once so all cases start from a warm cache.
	bench.request();

	report("moves=0", measure(bench, requests, [] {}));

	for (const size_t moves : { size_t { 1 }, size_t { 4 }, size_t { 16 } }) {
		const auto relocate = [&bench, moves] {
			for (size_t move = 0; move < moves; ++move) {
				bench.relocateRandomCreature();
			}
		};
		char name[32];
		std::snprintf(name, sizeof(name), "moves=%zu", moves);
		report(name, measure(bench, requests, relocate));
	}

	report("topology=1", measure(bench, requests, [&bench] { bench.markRandomTopologyChange(); }));
}
