/**
 * Canary - A free and open-source MMORPG server emulator
 * Copyright (C) 2019-present OpenTibiaBR <opentibiabr@outlook.com>
 * License: https://github.com/opentibiabr/canary/blob/main/LICENSE
 */

#include "creatures/players/bot/bot_reach_grid.hpp"
#include <cassert>
#include <chrono>
#include <iostream>

namespace {
constexpr int32_t neighbors[][2] = {
	{ 0, 1 }, { 0, -1 }, { 1, 0 }, { -1, 0 }, { 1, 1 }, { 1, -1 }, { -1, 1 }, { -1, -1 }
};

uint64_t key(int x, int y) {
	return (uint64_t(x) << 24) | (uint64_t(y) << 8) | 7;
}

// Independent reference for the previous hash-set traversal.
template <typename Passable>
auto reference(int x, int y, int sx, int sy, int radius, size_t budget, Passable pass) {
	std::unordered_set<uint64_t> found { key(sx, sy) };
	std::vector<std::pair<int, int>> stack { { sx, sy } };
	while (!stack.empty() && found.size() < budget) {
		auto [cx, cy] = stack.back();
		stack.pop_back();
		if (std::max(std::abs(cx - x), std::abs(cy - y)) >= radius) continue;
		for (const auto &d : neighbors) {
			int nx = cx + d[0], ny = cy + d[1];
			if (found.size() >= budget || found.contains(key(nx, ny)) || !pass(nx, ny)) continue;
			found.insert(key(nx, ny));
			stack.emplace_back(nx, ny);
		}
	}
	return found;
}

void compare(int x, int y, int radius, unsigned budget, bool adjacent) {
	const int sx = x + (adjacent ? 1 : 0);
	auto pass = [=](int a, int b) {
		if (a < 0 || b < 0 || a > 65535 || b > 65535) return false;
		return (a == sx && b == y) || ((a != x || b != y) && (a * 31 + b * 17) % 5 != 0);
	};
	auto expected = reference(x, y, sx, y, radius, budget, pass);
	botnav::ReachGrid grid(x, y, radius);
	std::unordered_set<uint64_t> probes;
	grid.flood(sx, y, budget, neighbors, [&](int a, int b) {
		if (radius <= 80) assert(probes.insert(key(a, b)).second);
		return pass(a, b);
	});
	assert(grid.size() == expected.size());
	grid.forEach([&](int a, int b) {
		assert(grid.contains(a, b));
		assert(expected.erase(key(a, b)) == 1);
	});
	assert(expected.empty());
	assert(!grid.contains(-1, y) && !grid.contains(x, 65536));
	assert(!grid.contains(x + radius + 1, y));
	if (adjacent) assert(!grid.contains(x, y));
}

void benchmark() {
	using Clock = std::chrono::steady_clock;
	for (bool dense : { false, true }) {
		size_t probes = 0, reached = 0;
		auto pass = [&](int x, int y) {
			++probes;
			return (x * 31 + y * 17) % 5 != 0;
		};
		const auto start = Clock::now();
		for (int i = 0; i < 100; ++i) {
			int x = 33121 + i, y = 32843;
			if (dense) {
				botnav::ReachGrid grid(x, y, 80);
				grid.flood(x, y, 30000, neighbors, pass);
				reached += grid.size();
			} else {
				reached += reference(x, y, x, y, 80, 30000, pass).size();
			}
		}
		const auto elapsed = std::chrono::duration_cast<std::chrono::microseconds>(Clock::now() - start);
		std::cout << (dense ? "grid " : "hash ") << reached << " cells " << probes << " probes " << elapsed.count() << " us\n";
	}
}
}

int main(int argc, char**) {
	for (int r : { 4, 20, 80, 81, 1000000 }) {
		for (unsigned n : { 1, 37, 256, 30000 }) {
			compare(33121, 32843, r, n, false);
			compare(33121, 32843, r, n, true);
			compare(0, 0, r, n, false);
			compare(65535, 65535, r, n, false);
		}
	}
	if (argc > 1) benchmark();
}
