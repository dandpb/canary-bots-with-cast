/**
 * Canary - A free and open-source MMORPG server emulator
 * Copyright (©) 2019–present OpenTibiaBR <opentibiabr@outlook.com>
 * Repository: https://github.com/opentibiabr/canary
 * License: https://github.com/opentibiabr/canary/blob/main/LICENSE
 * Contributors: https://github.com/opentibiabr/canary/graphs/contributors
 * Website: https://docs.opentibiabr.com/
 */

#include "kv/kv_sql.hpp"
#include "kv/kv_delete_batch.hpp"
#include "kv/kv_prefix_batch.hpp"

#ifndef USE_PRECOMPILED_HEADERS
	#include <algorithm>
#endif

#include "database/database.hpp"
#include "kv/value_wrapper_proto.hpp"
#include "utils/tools.hpp"

#include <kv.pb.h>

KVSQL::KVSQL(Database &db, Logger &logger) :
	KVStore(logger), db(db) { }

std::optional<ValueWrapper> KVSQL::load(const std::string &key) {
	const auto query = fmt::format("SELECT `key_name`, `timestamp`, `value` FROM `kv_store` WHERE `key_name` = {}", db.escapeString(key));
	const auto result = db.storeQuery(query);
	if (result == nullptr) {
		return std::nullopt;
	}

	unsigned long size;
	const auto data = result->getStream("value", size);
	if (data == nullptr) {
		return std::nullopt;
	}

	ValueWrapper valueWrapper;
	const auto timestamp = result->getNumber<uint64_t>("timestamp");
	Canary::protobuf::kv::ValueWrapper protoValue;
	if (protoValue.ParseFromArray(data, static_cast<int>(size))) {
		valueWrapper = ProtoSerializable::fromProto(protoValue, timestamp);
		return valueWrapper;
	}
	logger.error("Failed to deserialize value for key {}", key);
	return std::nullopt;
}

std::vector<std::string> KVSQL::loadPrefix(const std::string &prefix /* = ""*/) {
	std::vector<std::string> keys;
	std::string keySearch = db.escapeString(prefix + "%");
	const auto query = fmt::format("SELECT `key_name` FROM `kv_store` WHERE `key_name` LIKE {}", keySearch);
	const auto result = db.storeQuery(query);
	if (result == nullptr) {
		return keys;
	}

	do {
		std::string key = result->getString("key_name");
		replaceString(key, prefix, "");
		keys.push_back(key);
	} while (result->next());

	return keys;
}

bool KVSQL::loadPrefixes(KVPrefixBatch &batch) {
	const auto limit = std::min<uint64_t>(db.getMaxPacketSize(), static_cast<uint64_t>(Database::MAX_QUERY_SIZE));
	return batch.read(limit, [this](const std::string &pattern) { return db.escapeString(pattern); }, [this, &batch](const std::string &sql) {
		bool ok = false;
		const auto rows = db.storeQuery(sql, ok);
		if (!ok) return false;
		if (rows) {
			do {
				if (!batch.match(rows->getString("key_name"), true)) return false;
			} while (rows->next());
		}
		return true;
	});
}

bool KVSQL::save(const std::string &key, const ValueWrapper &value) {
	auto update = dbUpdate();
	return prepareSave(key, value, update) && update.execute();
}

bool KVSQL::prepareSave(const std::string &key, const ValueWrapper &value, DBInsert &update) const {
	const auto protoValue = ProtoSerializable::toProto(value);
	std::string data;
	if (!protoValue.SerializeToString(&data)) {
		return false;
	}
	if (value.isDeleted()) {
		const auto query = fmt::format("DELETE FROM `kv_store` WHERE `key_name` = {}", db.escapeString(key));
		return db.executeQuery(query);
	}

	return update.addRow(fmt::format("{}, {}, {}", db.escapeString(key), value.getTimestamp(), db.escapeString(data)));
}

bool KVSQL::saveAll() {
	const bool success = DBTransaction::executeWithinTransaction([this]() {
		const auto store = getStore();
		const auto bytes = std::min<uint64_t>(db.getMaxPacketSize(), static_cast<uint64_t>(Database::MAX_QUERY_SIZE));
		KVDeleteBatch deletes(bytes);
		auto execute = [this](const std::string &sql) { return db.executeQuery(sql); };
		// Flush tombstones before the bulk upsert, including any packet-sized
		// auto-flushes. Never mark the cache clean before the outer commit.
		for (const auto &[key, entry] : store) {
			if (entry.first.isDeleted() && !deletes.add(db.escapeString(key), execute)) return false;
		}
		if (!deletes.flush(execute)) return false;

		auto update = dbUpdate();
		for (const auto &[key, entry] : store) {
			if (!entry.first.isDeleted() && !prepareSave(key, entry.first, update)) return false;
		}
		return update.execute();
	});

	if (!success) {
		g_logger().error("[{}] Error occurred saving global key-value store", __FUNCTION__);
	}

	return success;
}

DBInsert KVSQL::dbUpdate() {
	auto insert = DBInsert("INSERT INTO `kv_store` (`key_name`, `timestamp`, `value`) VALUES");
	insert.upsert({ "key_name", "timestamp", "value" });
	return insert;
}
