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
#include <string>
#include <string_view>

// Keys must already be SQL literals escaped on the transaction connection.
class KVDeleteBatch {
public:
	explicit KVDeleteBatch(std::size_t byteLimit) : limit(byteLimit) { }

	template <typename Execute>
	bool add(std::string_view literal, Execute &execute) {
		if (literal.empty() || prefix.size() + literal.size() + 1 > limit) return false;
		if (count && (count >= 256 || sql.size() + literal.size() + 2 > limit)) {
			if (!flush(execute)) return false;
		}
		if (count++) sql += ',';
		sql += literal;
		return true;
	}

	template <typename Execute>
	bool flush(Execute &execute) {
		if (!count) return true;
		sql += ')';
		if (!execute(sql)) return false;
		sql = prefix;
		count = 0;
		return true;
	}

private:
	static constexpr std::string_view prefix = "DELETE FROM `kv_store` WHERE `key_name` IN (";
	const std::size_t limit;
	std::size_t count = 0;
	std::string sql{ prefix };
};
