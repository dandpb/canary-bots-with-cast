#include "io/house_tile_snapshot.hpp"

#include "kv/kv_delete_batch.hpp"

#include <cassert>
#include <vector>

int main() {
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
