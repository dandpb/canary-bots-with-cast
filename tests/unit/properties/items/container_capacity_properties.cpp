/**
 * Canary - A free and open-source MMORPG server emulator
 * Copyright (©) 2019–present OpenTibiaBR <opentibiabr@outlook.com>
 * Repository: https://github.com/opentibiabr/canary
 * License: https://github.com/opentibiabr/canary/blob/main/LICENSE
 * Contributors: https://github.com/opentibiabr/canary/graphs/contributors
 * Website: https://docs.opentibiabr.com/
 */

// Property tests for container capacity, stack limits and item-index
// bookkeeping.
//
// Families covered here:
//   F-container-capacity-contract — a container accepts an insert iff its
//     size is strictly below its capacity, for every insert path surface
//     (queryAdd / queryMaxCount), including the exact boundary and one past
//     it (the <= vs < off-by-one pair fixed in e44bd199a / bfb3149e1).
//   F-economy-item-duplication — Cylinder::getThingIndex must report the
//     exact item index (or -1 for absent things); the index used to travel
//     through a uint8_t and wrapped (depot inbox > 255 entries, 733b8135f).
//   F-bounds-stack-count — the stackable room of a container is
//     freeSlots * stackSize + partial-stack remainder (C++ arithmetic behind
//     the Lua addLoot splitter fixed in 24c702d98).

#ifndef USE_PRECOMPILED_HEADERS
	#include <random>
	#include <vector>
#endif

#include <gtest/gtest.h>

#include "items/containers/container.hpp"
#include "items/cylinder.hpp"

#include "item_properties_fixture.hpp"

namespace {

	using test::properties::items::ItemPropertiesTest;
	using test::properties::items::kContainerIdBase;
	using test::properties::items::kPlainItemId;
	using test::properties::items::kStackItemId;

	class ContainerCapacityPropertyTest : public ItemPropertiesTest { };

	// F-container-capacity-contract
	// A container accepts an insertion iff size() < capacity(): the boundary
	// k == capacity() must refuse, k == capacity() - 1 must accept, and a
	// refused insertion must lose nothing.
	TEST_F(ContainerCapacityPropertyTest, ContainerAcceptsInsertOnlyWhileSizeIsBelowCapacity) {
		SCOPED_TRACE("capacity grid {0,1,2,4,8,32} x sizes 0..capacity+1, deterministic");
		for (size_t index = 0; index <= 5; ++index) {
			const auto capacity = ItemPropertiesTest::containerCapacityOf(index);
			const auto containerId = static_cast<uint16_t>(kContainerIdBase + index);
			for (uint32_t k = 0; k <= capacity + 1; ++k) {
				SCOPED_TRACE(testing::Message() << "capacity=" << capacity << " size=" << k);
				auto container = Container::create(containerId);
				ASSERT_NE(container, nullptr);

				auto filler = Item::CreateItem(kPlainItemId, 1);
				ASSERT_NE(filler, nullptr);
				for (uint32_t i = 0; i < k; ++i) {
					container->addItem(filler);
				}
				ASSERT_EQ(k, container->size());

				auto candidate = Item::CreateItem(kPlainItemId, 1);
				ASSERT_NE(candidate, nullptr);

				const bool accepted = container->queryAdd(INDEX_WHEREEVER, candidate, 1, 0) == RETURNVALUE_NOERROR;
				EXPECT_EQ(k < capacity, accepted) << "insert accepted=" << accepted << " at size=" << k << " of capacity=" << capacity;

				uint32_t maxQueryCount = 0;
				const auto maxCountResult = container->queryMaxCount(INDEX_WHEREEVER, candidate, 1, maxQueryCount, 0);
				EXPECT_EQ(k < capacity, maxCountResult == RETURNVALUE_NOERROR);
				EXPECT_EQ(capacity - std::min<uint32_t>(k, capacity), maxQueryCount) << "free-slot count wrong at size=" << k;
			}
		}

		// The recorded off-by-one: at exactly full the item must be refused and
		// the container must not grow (no silent overflow, no lost item).
		auto container = Container::create(static_cast<uint16_t>(kContainerIdBase + 3));
		ASSERT_NE(container, nullptr);
		auto filler = Item::CreateItem(kPlainItemId, 1);
		for (int i = 0; i < 4; ++i) {
			container->addItem(filler);
		}
		ASSERT_EQ(4u, container->size());
		auto overflow = Item::CreateItem(kPlainItemId, 1);
		EXPECT_NE(RETURNVALUE_NOERROR, container->queryAdd(INDEX_WHEREEVER, overflow, 1, 0));
		EXPECT_EQ(4u, container->size()) << "a refused insert changed the container";
	}

	// F-bounds-stack-count / F-container-capacity-contract
	// The stackable room of a container is exactly
	//   freeSlots * stackSize + partialStackRemainder,
	// independent of how the free slots are distributed, and the query result
	// is accepted iff count <= room.
	TEST_F(ContainerCapacityPropertyTest, StackableRoomIsFreeSlotsTimesStackSizePlusPartialRemainder) {
		std::mt19937 rng(20260406);
		constexpr int kStackCapacity = 3; // container index with capacity 4 -> free slots vary
		for (int trial = 0; trial < 64; ++trial) {
			SCOPED_TRACE(testing::Message() << "seed=20260406 trial=" << trial);
			auto container = Container::create(static_cast<uint16_t>(kContainerIdBase + kStackCapacity));
			ASSERT_NE(container, nullptr);

			// Scatter total over slots: some full stacks, at most one partial.
			const uint32_t slots = static_cast<uint32_t>(trial % 4); // pre-filled slots 0..3
			const uint32_t partial = trial == 0 ? 0 : (trial * 37) % 100; // 0 == full stack, else partial count
			const bool hasPartial = slots > 0 && partial > 0;
			for (uint32_t i = 0; i < slots; ++i) {
				auto stack = Item::CreateItem(kStackItemId, hasPartial && i == slots - 1 ? partial : 100);
				ASSERT_NE(stack, nullptr);
				ASSERT_LE(stack->getItemCount(), 100u);
				container->addItem(stack);
			}
			ASSERT_EQ(slots, container->size());

			const uint32_t freeSlots = 4 - slots;
			const uint32_t remainder = hasPartial ? 100 - partial : 0;
			const uint32_t expectedRoom = freeSlots * 100 + remainder;

			auto candidate = Item::CreateItem(kStackItemId, 100);
			ASSERT_NE(candidate, nullptr);

			uint32_t maxQueryCount = 0;
			// The reported room must equal the formula whatever the asked count.
			const auto probeCount = expectedRoom > 0 ? expectedRoom : 1;
			const auto result = container->queryMaxCount(INDEX_WHEREEVER, candidate, probeCount, maxQueryCount, 0);
			EXPECT_EQ(expectedRoom > 0, result == RETURNVALUE_NOERROR) << "trial=" << trial;
			EXPECT_EQ(expectedRoom, maxQueryCount) << "trial=" << trial;

			// Accepted iff count <= room, at both sides of the boundary.
			if (expectedRoom > 0) {
				EXPECT_EQ(RETURNVALUE_NOERROR, container->queryMaxCount(INDEX_WHEREEVER, candidate, expectedRoom, maxQueryCount, 0));
				EXPECT_EQ(RETURNVALUE_CONTAINERNOTENOUGHROOM, container->queryMaxCount(INDEX_WHEREEVER, candidate, expectedRoom + 1, maxQueryCount, 0));
			}

			// Count conservation: whatever the query promises, a bulk insert of
			// exactly that many units must keep every offered unit in the
			// container (nothing created, nothing lost).
			if (expectedRoom > 0) {
				const auto before = container->getItemHoldingCount();
				uint64_t unitsInContainer = 0;
				for (const auto &item : container->getItemList()) {
					unitsInContainer += item->getItemCount();
				}
				auto bulk = Item::CreateItem(kStackItemId, static_cast<uint16_t>(std::min<uint32_t>(expectedRoom, 100u)));
				container->addItem(bulk);
				uint64_t unitsAfter = 0;
				for (const auto &item : container->getItemList()) {
					unitsAfter += item->getItemCount();
				}
				EXPECT_EQ(unitsInContainer + bulk->getItemCount(), unitsAfter) << "trial=" << trial << " units created or lost";
				EXPECT_EQ(before + 1, container->getItemHoldingCount());
			}
		}
	}

	// F-economy-item-duplication
	// getThingIndex is the ledger of every container transfer: for any
	// container holding N items (N far beyond the historical uint8_t range)
	// it must return the exact position of every stored item and -1 for any
	// thing it does not hold (including null).
	TEST_F(ContainerCapacityPropertyTest, ThingIndexIsExactAndAbsentThingsReportMinusOneBeyondByteRange) {
		SCOPED_TRACE("sizes {0,1,127,255,256,257,300}; index bookkeeping must not wrap");
		for (const size_t n : { size_t { 0 }, size_t { 1 }, size_t { 127 }, size_t { 255 }, size_t { 256 }, size_t { 257 }, size_t { 300 } }) {
			SCOPED_TRACE(testing::Message() << "size=" << n);
			// 1-arg create: slot capacity (maxSize) comes from the registered
			// type, the total holding limit (m_maxItems) from the config
			// default, so only the slot boundary can refuse here.
			auto container = Container::create(static_cast<uint16_t>(kContainerIdBase + 5)); // capacity 32
			ASSERT_EQ(32u, container->capacity());
			ASSERT_NE(container, nullptr);

			std::vector<std::shared_ptr<Item>> stored;
			stored.reserve(n);
			for (size_t i = 0; i < n; ++i) {
				auto item = Item::CreateItem(kPlainItemId, 1);
				ASSERT_NE(item, nullptr);
				stored.push_back(item);
				container->addItem(item);
			}
			ASSERT_EQ(n, container->size());

			// Probe the extremes and the middle of the index space.
			for (const size_t probe : { size_t { 0 }, n / 2, n == 0 ? size_t { 0 } : n - 1 }) {
				if (n == 0) {
					continue;
				}
				EXPECT_EQ(static_cast<int32_t>(probe), container->getThingIndex(stored[probe]))
					<< "getThingIndex wrapped or drifted at size=" << n << " probe=" << probe;
			}

			// Absent and null things are the -1 sentinel; a sentinel that wraps
			// into a valid index is the duplication bug itself.
			auto outsider = Item::CreateItem(kPlainItemId, 1);
			ASSERT_NE(outsider, nullptr);
			EXPECT_EQ(-1, container->getThingIndex(outsider)) << "absent item must report the -1 sentinel";
			EXPECT_EQ(-1, container->getThingIndex(std::shared_ptr<Thing> {})) << "null thing must report the -1 sentinel";
		}
	}

} // namespace
