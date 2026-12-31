/**
 * Canary - A free and open-source MMORPG server emulator
 * Copyright (C) 2019-present OpenTibiaBR <opentibiabr@outlook.com>
 * Repository: https://github.com/opentibiabr/canary
 * License: https://github.com/opentibiabr/canary/blob/main/LICENSE
 */

#pragma once

#include <algorithm>
#include <cstdint>
#include <cstdlib>
#include <unordered_set>
#include <utility>
#include <vector>

namespace botnav {

// One floor, one origin. The planner scans at most 161 x 161 cells. Keep
// the configurable roam radius sparse when a square would exceed that bound.
class ReachGrid {
public:
	ReachGrid(uint16_t x, uint16_t y, int32_t radius) :
		x_(x), y_(y), radius_(radius), side_(radius >= 0 && radius <= 80 ? 2 * radius + 1 : 0),
		cells_(side_ * side_, Unknown) { }

	bool contains(int32_t x, int32_t y) const {
		if (!valid(x, y) || distance(x, y) > radius_) return false;
		return side_ ? cells_[index(x, y)] == Open : sparse_.contains(pack(x, y));
	}

	uint32_t size() const { return size_; }

	template <typename Visit>
	void forEach(Visit visit) const {
		if (!side_) {
			for (const auto key : sparse_) visit(key >> 16, key & 0xffff);
			return;
		}
		for (int32_t y = y_ - radius_; y <= y_ + radius_; ++y) {
			for (int32_t x = x_ - radius_; x <= x_ + radius_; ++x) {
				if (cells_[index(x, y)] == Open) visit(x, y);
			}
		}
	}

	// The caller supplies a walkable seed. Preserve LIFO order and the exact
	// discovery budget, including boundary cells that must never expand.
	template <typename Offsets, typename Passable>
	void flood(int32_t sx, int32_t sy, uint32_t budget, const Offsets &offsets, Passable passable) {
		if (size_ || !budget || !valid(sx, sy) || distance(sx, sy) > radius_) return;
		std::vector<std::pair<int32_t, int32_t>> stack;
		auto add = [&](int32_t x, int32_t y) {
			if (side_) cells_[index(x, y)] = Open;
			else sparse_.insert(pack(x, y));
			++size_;
			stack.emplace_back(x, y);
		};
		add(sx, sy);
		while (!stack.empty() && size_ < budget) {
			const auto [cx, cy] = stack.back();
			stack.pop_back();
			if (distance(cx, cy) >= radius_) continue;
			for (const auto &d : offsets) {
				const auto x = cx + d[0], y = cy + d[1];
				if (size_ >= budget) break;
				if (!valid(x, y) || distance(x, y) > radius_) continue;
				if (side_) {
					auto &cell = cells_[index(x, y)];
					if (cell != Unknown) continue;
					if (!passable(x, y)) {
						cell = Blocked;
						continue;
					}
				} else if (sparse_.contains(pack(x, y)) || !passable(x, y)) {
					continue;
				}
				add(x, y);
			}
		}
	}

private:
	enum Cell : uint8_t { Unknown, Blocked, Open };
	static bool valid(int32_t x, int32_t y) {
		return static_cast<uint32_t>(x) <= 0xffff && static_cast<uint32_t>(y) <= 0xffff;
	}
	static uint32_t pack(int32_t x, int32_t y) {
		return (static_cast<uint32_t>(x) << 16) | static_cast<uint32_t>(y);
	}
	int32_t distance(int32_t x, int32_t y) const {
		return std::max(std::abs(x - x_), std::abs(y - y_));
	}
	int32_t index(int32_t x, int32_t y) const {
		return (y - y_ + radius_) * side_ + x - x_ + radius_;
	}

	int32_t x_, y_, radius_, side_;
	std::vector<Cell> cells_;
	std::unordered_set<uint32_t> sparse_;
	uint32_t size_ = 0;
};

} // namespace botnav
