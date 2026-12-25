/**
 * Canary - A free and open-source MMORPG server emulator
 * Copyright (©) 2019–present OpenTibiaBR <opentibiabr@outlook.com>
 * Repository: https://github.com/opentibiabr/canary
 * License: https://github.com/opentibiabr/canary/blob/main/LICENSE
 * Contributors: https://github.com/opentibiabr/canary/graphs/contributors
 * Website: https://docs.opentibiabr.com/
 */

#pragma once

#include <cstddef>
#ifndef USE_PRECOMPILED_HEADERS
	#include <map>
	#include <string>
	#include <unordered_set>
#endif

// One synchronous capture. A missing result means use the ordinary per-scope
// lookup, while a present empty set means neither source had a matching key.
class KVPrefixBatch {
public:
	using Keys = std::unordered_set<std::string>;

	void request(const std::string &prefix) {
		if (started) return;
		prefixes.try_emplace(prefix);
	}

	std::size_t size() const {
		return prefixes.size();
	}

	const Keys* find(const std::string &prefix) const {
		const auto it = prefixes.find(prefix);
		return complete && it != prefixes.end() ? &it->second : nullptr;
	}

	bool match(const std::string &key, bool fromDatabase = false) {
		auto it = prefixes.upper_bound(key);
		if (it == prefixes.begin()) return false;
		--it;
		if (!key.starts_with(it->first)) return false;
		// loadPrefix strips every occurrence. Defer unusual stored names
		// and nonliteral collation matches to that path, never reinterpret them.
		if (fromDatabase && key.find(it->first, it->first.size()) != std::string::npos) return false;
		it->second.insert(key.substr(it->first.size()));
		return true;
	}

	// Only disjoint literal prefixes. Keep indexed LIKE predicates bounded
	// and never expose an incomplete result if a later query fails.
	template <typename Quote, typename Read>
	bool read(std::size_t limit, Quote quote, Read query) {
		if (started || prefixes.empty()) return false;
		started = true;
		const std::string select = "SELECT key_name FROM kv_store WHERE ";
		std::string sql = select;
		std::size_t count = 0;
		const std::string* previous = nullptr;
		for (const auto &[prefix, _] : prefixes) {
			if (prefix.empty() || prefix.find_first_of("%_\\") != std::string::npos
			    || (previous && prefix.starts_with(*previous))) return false;
			previous = &prefix;
			const auto predicate = "key_name LIKE " + quote(prefix + "%");
			if (select.size() + predicate.size() > limit) return false;
			if (count == 64 || (count && sql.size() + 4 + predicate.size() > limit)) {
				if (!query(sql)) return false;
				sql = select;
				count = 0;
			}
			if (count++) sql += " OR ";
			sql += predicate;
		}
		complete = query(sql);
		return complete;
	}

private:
	std::map<std::string, Keys> prefixes;
	bool started = false;
	bool complete = false;
};
