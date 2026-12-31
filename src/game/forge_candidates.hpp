/**
 * Canary - A free and open-source MMORPG server emulator
 * Copyright (©) 2019–present OpenTibiaBR <opentibiabr@outlook.com>
 * Repository: https://github.com/opentibiabr/canary
 * License: https://github.com/opentibiabr/canary/blob/main/LICENSE
 * Contributors: https://github.com/opentibiabr/canary/graphs/contributors
 * Website: https://docs.opentibiabr.com/
 */

#pragma once

#include <cstdint>
#include <vector>

// Dispatcher-owned. Keep the ordered ID snapshot, never monster or tile references.
// Before the first maintenance tick only an explicit refresh may populate it.
class ForgeCandidates {
public:
	void invalidate() {
		pending = true;
	}

	// A valid empty snapshot must not cause one full scan per failed refill.
	template <typename Monsters, typename Eligible>
	std::vector<uint32_t> &get(const Monsters &monsters, Eligible eligible) {
		if (pending) {
			ids.clear();
			for (const auto &monster : monsters) {
				if (eligible(monster)) {
					ids.push_back(monster->getID());
				}
			}
			pending = false;
		}
		return ids;
	}

	bool needsRefresh() const {
		return pending;
	}

private:
	std::vector<uint32_t> ids;
	bool pending = false;
};
