/**
 * Canary - A free and open-source MMORPG server emulator
 * Copyright (C) 2019-present OpenTibiaBR <opentibiabr@outlook.com>
 * Repository: https://github.com/opentibiabr/canary
 * License: https://github.com/opentibiabr/canary/blob/main/LICENSE
 */

#pragma once

#include <cstdint>

namespace botnav {
// Preserve spectator order on ties. A rejected path never raises the bar for
// the next monster, even if this candidate was inside the preferred band.
struct PatrolRank {
	int32_t distance = 999;
	bool safe = false;

	template <typename Reachable>
	bool consider(int32_t dist, int32_t keep, int32_t range, Reachable reachable) {
		const bool preferred = keep > 0 && dist >= keep && dist <= range;
		if (preferred == safe ? dist >= distance : !preferred) return false;
		if (!reachable()) return false;
		distance = dist;
		safe = preferred;
		return true;
	}
};
} // namespace botnav
