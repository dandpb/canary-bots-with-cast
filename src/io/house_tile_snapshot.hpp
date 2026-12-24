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
#include <map>
#include <set>
#include <string>
#include <utility>

// Compare the actual committed blobs, including duplicate rows and embedded
// zeroes. A snapshot is local to a single transaction, never a commit receipt.
class HouseTileSnapshot {
public:
	void remember(int64_t id, std::string data) {
		remaining[id].insert(std::move(data));
	}

	void match(int64_t id, const std::string &data) {
		auto &rows = remaining[id];
		const auto it = rows.find(data);
		if (it == rows.end()) {
			changed.insert(id);
		} else {
			rows.erase(it);
		}
	}

	std::set<int64_t> finish() {
		for (const auto &[id, rows] : remaining) {
			if (!rows.empty()) changed.insert(id);
		}
		return std::move(changed);
	}

private:
	std::map<int64_t, std::multiset<std::string>> remaining;
	std::set<int64_t> changed;
};
