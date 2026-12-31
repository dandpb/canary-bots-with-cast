#include "io/house_tile_snapshot.hpp"

#include "kv/kv_delete_batch.hpp"
#include "kv/kv_prefix_batch.hpp"

#include <cassert>
#include <iostream>
#include <vector>

static void testPrefixBatch() {
	const auto prefix = [](int i) { return "player." + std::to_string(i) + ".weapon-proficiency."; };
	KVPrefixBatch keys;
	for (int i = 1; i <= 100; ++i) keys.request(prefix(i));
	keys.request(prefix(1));
	assert(!keys.find(prefix(1)));
	int reads = 0;
	auto quote = [](const std::string &s) { return "'" + s + "'"; };
	auto read = [&](const std::string &sql) {
		++reads;
		assert(sql.size() <= 8192);
		std::cout << sql << '\n';
		assert(keys.match(prefix(1) + "7", true));
		assert(keys.match(prefix(10) + "8", true));
		return true;
	};
	assert(keys.read(8192, quote, read));
	assert(reads == 2);
	assert(keys.match(prefix(1) + "7"));
	assert(!keys.match(prefix(1) + prefix(1) + "42", true));
	assert(keys.match(prefix(100) + "bad.key"));
	assert(keys.match(prefix(100) + ""));
	assert(keys.match(prefix(10) + "8"));
	assert(!keys.match("player.1.weapon-proficiency-other.8"));
	assert(!keys.match("player.1000.weapon-proficiency.9"));
	assert(keys.find(prefix(1))->size() == 1 && keys.find(prefix(1))->contains("7"));
	assert(keys.find(prefix(10))->size() == 1 && keys.find(prefix(10))->contains("8"));
	assert(keys.find(prefix(100))->size() == 2 && keys.find(prefix(100))->contains(""));
	assert(keys.find(prefix(2))->empty() && !keys.find(prefix(101)));

	KVPrefixBatch partial;
	for (int i = 1; i <= 65; ++i) partial.request(prefix(i));
	int calls = 0;
	assert(!partial.read(8192, quote, [&](const std::string &) {
		partial.match(prefix(1) + "2");
		return ++calls < 2;
	}));
	assert(calls == 2 && !partial.find(prefix(1)) && !partial.find(prefix(65)));
	KVPrefixBatch tiny;
	tiny.request(prefix(1));
	assert(!tiny.read(12, quote, read) && !tiny.find(prefix(1)));
	KVPrefixBatch overlap;
	overlap.request("player.");
	overlap.request(prefix(1));
	assert(!overlap.read(8192, quote, read));
	for (const auto *wildcard : { "", "a%b", "ab_", "x\\y" }) {
		KVPrefixBatch invalid;
		invalid.request(wildcard);
		assert(!invalid.read(8192, quote, read));
	}
	assert(reads == 2);

	KVPrefixBatch split;
	split.request(prefix(1));
	split.request(prefix(2));
	int packets = 0;
	assert(split.read(95, quote, [&](const std::string &sql) {
		++packets;
		return sql.size() <= 95;
	}));
	assert(packets == 2);
	KVPrefixBatch ambiguous;
	ambiguous.request(prefix(2));
	assert(!ambiguous.read(8192, quote, [&](const std::string &) {
		return ambiguous.match("PLAYER.2.weapon-proficiency.7", true);
	}));
	assert(!ambiguous.find(prefix(2)));
}

int main() {
	testPrefixBatch();
	HouseTileSnapshot snapshot;
	const std::string blob("x\0y", 3);
	snapshot.remember(1, "abc");
	snapshot.remember(1, blob);
	snapshot.match(1, blob);
	snapshot.match(1, "abc");
	snapshot.remember(2, blob);
	snapshot.match(2, std::string("x\0z", 3));
	snapshot.remember(3, blob);
	snapshot.remember(3, blob);
	snapshot.match(3, blob);
	snapshot.remember(4, "empty house now");
	snapshot.match(5, "new house");
	snapshot.remember(6, "item");
	snapshot.match(6, "item");
	snapshot.match(6, "item");
	assert((snapshot.finish() == std::set<int64_t>{ 2, 3, 4, 5, 6 }));
	assert(HouseTileSnapshot().finish().empty());

	std::vector<std::string> queries;
	auto collect = [&](const std::string &sql) { queries.push_back(sql); return true; };
	const std::string prefix = "DELETE FROM `kv_store` WHERE `key_name` IN (";
	KVDeleteBatch batch(8192);
	assert(batch.flush(collect) && queries.empty());
	for (int i = 0; i < 257; ++i) assert(batch.add("'a'", collect));
	assert(queries.size() == 1 && queries[0].size() == prefix.size() + 256 * 4);
	assert(batch.flush(collect) && queries.back() == prefix + "'a')");
	KVDeleteBatch small(prefix.size() + 8);
	assert(small.add("'b'", collect) && small.add("'c'", collect));
	assert(small.add("'d'", collect) && queries.back() == prefix + "'b','c')");
	assert(!small.add("'too long'", collect));
	auto fail = [](const std::string &) { return false; };
	assert(!small.flush(fail));
	KVDeleteBatch single(prefix.size() + 4);
	assert(single.add("'e'", fail) && !single.add("'f'", fail));
}
