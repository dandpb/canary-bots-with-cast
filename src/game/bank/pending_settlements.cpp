/**
 * Canary - A free and open-source MMORPG server emulator
 * Copyright (©) 2019–present OpenTibiaBR <opentibiabr@outlook.com>
 * Repository: https://github.com/opentibiabr/canary
 * License: https://github.com/opentibiabr/canary/blob/main/LICENSE
 * Contributors: https://github.com/opentibiabr/canary/graphs/contributors
 * Website: https://docs.opentibiabr.com/
 */

#include "game/bank/pending_settlements.hpp"

#ifndef USE_PRECOMPILED_HEADERS
	#include <atomic>
	#include <mutex>
	#include <unordered_map>
	#include <unordered_set>
#endif

namespace PendingSettlements {
	namespace {
		// The dispatcher and database workers share only scalar identities.
		std::mutex mutex;
		std::unordered_map<uint32_t, std::unordered_set<Operation>> pending;
	}

	Operation newOperation() {
		static std::atomic<Operation> next { 1 };
		return next.fetch_add(1, std::memory_order_relaxed);
	}

	bool has(uint32_t guid) {
		std::lock_guard lock(mutex);
		return pending.contains(guid);
	}

	void hold(uint32_t guid, Operation operation) {
		std::lock_guard lock(mutex);
		pending[guid].insert(operation);
	}

	void release(uint32_t guid, Operation operation) {
		std::lock_guard lock(mutex);
		const auto it = pending.find(guid);
		if (it == pending.end()) {
			return;
		}
		it->second.erase(operation);
		if (it->second.empty()) {
			pending.erase(it);
		}
	}
}
