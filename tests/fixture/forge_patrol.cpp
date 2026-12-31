/**
 * Canary - A free and open-source MMORPG server emulator
 * Copyright (C) 2019-present OpenTibiaBR <opentibiabr@outlook.com>
 * License: https://github.com/opentibiabr/canary/blob/main/LICENSE
 */
// position.hpp declares an unused formatter. Keep the offline test independent
// of the server PCH and vcpkg when fmt headers are unavailable.
#if __has_include(<fmt/format.h>)
#include <fmt/format.h>
#else
namespace fmt {
	template <typename T> struct formatter;
	struct format_parse_context {
		constexpr const char* begin() const { return nullptr; }
	};
}
#endif
#include "game/forge_candidates.hpp"
#include "creatures/players/bot/bot_patrol.hpp"
#include "creatures/players/bot/bot_pathcore.hpp"

#include <cassert>
#include <iostream>
#include <random>

namespace {
struct Monster {
	uint32_t id;
	bool eligible;
	uint32_t getID() const { return id; }
};

void testForge() {
	ForgeCandidates pool;
	Monster a { 7, true }, b { 3, false }, c { 2, true };
	std::vector<Monster*> monsters { &a, nullptr, &b, &c };
	int visits = 0;
	auto eligible = [&](const Monster* m) { ++visits; return m && m->eligible; };
	assert(pool.get(monsters, eligible).empty());
	for (int i = 0; i < 60; ++i) pool.invalidate();
	assert(pool.needsRefresh() && visits == 0);
	auto& first = pool.get(monsters, eligible);
	assert(first == std::vector<uint32_t>({ 7, 2 }));
	first.erase(first.begin());
	assert(pool.get(monsters, eligible) == std::vector<uint32_t>({ 2 }));
	assert(visits == 4);
	monsters = { &b };
	pool.invalidate();
	assert(pool.get(monsters, eligible).empty());
	for (int i = 0; i < 100; ++i) assert(pool.get(monsters, eligible).empty());
	assert(visits == 5);
	b.eligible = true;
	pool.invalidate();
	assert(pool.get(monsters, eligible) == std::vector<uint32_t>({ 3 }));
	assert(visits == 6);
}

void testTargets() {
	std::mt19937 rng(1255);
	int checks = 0;
	for (int run = 0; run < 10000; ++run) {
		const int keep = rng() % 6, range = 1 + rng() % 8;
		botnav::PatrolRank rank;
		int expected = -1, actual = -1, best = 999;
		bool safe = false;
		for (int i = 0; i < 20; ++i) {
			const int d = rng() % 12;
			const bool reachable = rng() % 3 != 0;
			const bool preferred = keep > 0 && d >= keep && d <= range;
			if (reachable && ((preferred && !safe) || (preferred == safe && d < best))) {
				best = d;
				safe = preferred;
				expected = i;
			}
			if (rank.consider(d, keep, range, [&] { ++checks; return reachable; })) actual = i;
			assert(expected == actual && rank.distance == best && rank.safe == safe);
		}
	}
	assert(checks < 100000);
	std::cout << "reachability calls " << checks << " / 200000\n";
}

struct World {
	int seed;
	mutable int queries = 0;
	int tileWalkCost(const Position& p) const {
		++queries;
		return (p.x * 13 + p.y * 17 + seed) % 11 < 3 ? -1 : 0;
	}
	int jitter(const Position& p) const { return (p.x ^ p.y ^ seed) & 3; }
	bool sightClear(const Position&, const Position& p) const { return (p.x + seed) % 7 != 0; }
};

void testPaths() {
	botnav::PathNodePool pool;
	// A larger pool uses the sparse reference. Keep goals close and test
	// exhaustion separately so the node budget cannot drive a difference.
	botnav::PathNodePool sparse(1024);
	int denseCalls = 0, sparseCalls = 0;
	for (int i = 0; i < 500; ++i) {
		World a { i }, b { i };
		std::vector<Position> x, y;
		botnav::PathParams params;
		params.maxSearchDist = 9;
		params.maxTargetDist = i % 3;
		params.clearSight = i % 2;
		Position from(32000, 32100, 7), to(31992 + i % 17, 32092 + (i / 17) % 17, 7);
		bool found = botnav::findPath(from, to, x, params, a, pool);
		assert(found == botnav::findPath(from, to, y, params, b, sparse));
		assert(x == y && a.queries <= b.queries);
		denseCalls += a.queries;
		sparseCalls += b.queries;
	}
	assert(denseCalls < sparseCalls);
	std::cout << "tile probes " << denseCalls << " / " << sparseCalls << "\n";

	pool.reset(0, 0, 0);
	pool.markBlocked(1, 1);
	bool blocked;
	assert(!pool.getNodeByPosition(1, 1, blocked) && blocked);
	for (int i = 0; i < 65535; ++i) pool.reset(0, 0, 0);
	assert(!pool.getNodeByPosition(1, 1, blocked) && !blocked);
	for (uint16_t x : { 50, 51, 65535 }) {
		assert(pool.createOpenNode(nullptr, x, 0, 1, 0, 0));
		assert(pool.getNodeByPosition(x, 0)->x == x);
	}
	pool.reset(65535, 65535, 0);
	assert(!pool.getNodeByPosition(65535, 0));
	for (int i = 1; i <= 512; ++i) {
		assert(pool.createOpenNode(nullptr, 65535 - i, 65535, 1, 0, 0) == (i < 512));
	}
}
}

int main() {
	testForge();
	testTargets();
	testPaths();
}
