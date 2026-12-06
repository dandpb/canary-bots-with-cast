/**
 * Canary - A free and open-source MMORPG server emulator
 * Copyright (©) 2019–present OpenTibiaBR <opentibiabr@outlook.com>
 * Repository: https://github.com/opentibiabr/canary
 * License: https://github.com/opentibiabr/canary/blob/main/LICENSE
 * Contributors: https://github.com/opentibiabr/canary/graphs/contributors
 * Website: https://docs.opentibiabr.com/
 */

// Property tests for nested container traversal.
//
// Family covered here:
//   F-lifetime-iterator-invalidation — nested container traversal must
//     terminate on any item graph (including self-references and cycles,
//     5b55f96da), must respect its traversal-depth cap, and must tolerate
//     items being removed while an iteration is in flight (the browse-field
//     crash of 022fb6f25). Every plain (non-container) item is yielded at
//     most once per iteration.

#ifndef USE_PRECOMPILED_HEADERS
	#include <deque>
	#include <map>
	#include <memory>
	#include <random>
	#include <vector>
#endif

#include <gtest/gtest.h>

#include "items/containers/container.hpp"

#include "item_properties_fixture.hpp"

namespace {

	using test::properties::items::ItemPropertiesTest;
	using test::properties::items::kContainerIdBase;
	using test::properties::items::kPlainItemId;

	// Container exposing its child list so a test can build the malformed
	// graphs the iterator must survive (a container holding itself or its own
	// ancestor). Real add paths refuse those shapes; the guard exists because
	// they can still exist in memory.
	class AccessibleContainer : public Container {
	public:
		using Container::Container;

		void injectChildReference(const std::shared_ptr<Item> &item) {
			itemlist.push_back(item);
		}
	};

	class ContainerIterationPropertyTest : public ItemPropertiesTest { };

	// F-lifetime-iterator-invalidation
	// On an acyclic forest the iterator is a complete, repetition-free
	// traversal: every stored item is yielded exactly once, independently of
	// the tree shape and of whether it is stackable or plain.
	TEST_F(ContainerIterationPropertyTest, IteratorYieldsEveryAcyclicForestItemExactlyOnce) {
		std::mt19937 rng(20260407);
		for (int trial = 0; trial < 32; ++trial) {
			SCOPED_TRACE(testing::Message() << "seed=20260407 trial=" << trial);

			// Random tree: container i may only attach to container j < i, so
			// parent and child references stay acyclic by construction.
			std::vector<std::shared_ptr<Container>> pool;
			std::vector<bool> reachable;
			const auto containerCount = 1 + static_cast<size_t>(rng() % 5);
			size_t totalItems = 0;
			for (size_t i = 0; i < containerCount; ++i) {
				auto container = std::make_shared<Container>(static_cast<uint16_t>(kContainerIdBase + 5), 32);
				ASSERT_NE(container, nullptr);
				pool.push_back(container);
				reachable.push_back(i == 0);
			}
			for (size_t i = 1; i < containerCount; ++i) {
				if (rng() % 2 == 0) {
					const auto parent = rng() % i;
					pool[parent]->addItem(pool[i]);
					reachable[i] = reachable[parent];
					if (reachable[i]) {
						++totalItems;
					}
				}
			}
			for (size_t i = 0; i < containerCount; ++i) {
				if (!reachable[i]) {
					continue;
				}
				const auto plainCount = rng() % 4;
				for (size_t p = 0; p < plainCount; ++p) {
					auto item = Item::CreateItem(kPlainItemId, 1);
					ASSERT_NE(item, nullptr);
					pool[i]->addItem(item);
					++totalItems;
				}
			}

			auto root = pool[0];

			// First pass: complete and repetition-free.
			std::map<const Item*, int> occurrences;
			size_t steps = 0;
			ContainerIterator traversal = root->iterator();
			while (traversal.hasNext()) {
				auto item = *traversal;
				ASSERT_NE(item, nullptr);
				++occurrences[item.get()];
				ASSERT_LE(++steps, totalItems) << "iteration produced more yields than stored items";
				traversal.advance();
			}
			EXPECT_EQ(totalItems, steps) << "iteration missed items";
			EXPECT_FALSE(traversal.hasReachedMaxDepth()) << "shallow forest reported the depth cap";

			// Second pass: deterministic — same traversal, same multiset.
			std::map<const Item*, int> secondOccurrences;
			for (ContainerIterator it = root->iterator(); it.hasNext(); it.advance()) {
				auto item = *it;
				if (item) {
					++secondOccurrences[item.get()];
				}
			}
			EXPECT_EQ(occurrences, secondOccurrences);

			// Exactly-once: no pointer yielded twice.
			for (const auto &[item, count] : occurrences) {
				EXPECT_EQ(1, count) << "item " << item << " yielded " << count << " times (trial=" << trial << ")";
			}
		}
	}

	// F-lifetime-iterator-invalidation
	// On graphs with injected back-references (self, ancestor, shared
	// containers) the traversal must still terminate in work bounded by the
	// graph size, and every plain item must be yielded at most once.
	TEST_F(ContainerIterationPropertyTest, IteratorTerminatesOnCyclicGraphsWithinBoundedWork) {
		std::mt19937 rng(20260408);
		for (int trial = 0; trial < 32; ++trial) {
			SCOPED_TRACE(testing::Message() << "seed=20260408 trial=" << trial);

			std::vector<std::shared_ptr<AccessibleContainer>> pool;
			const auto containerCount = 2 + static_cast<size_t>(rng() % 4);
			size_t storedReferences = 0;
			for (size_t i = 0; i < containerCount; ++i) {
				auto container = std::make_shared<AccessibleContainer>(static_cast<uint16_t>(kContainerIdBase + 5), 32);
				ASSERT_NE(container, nullptr);
				pool.push_back(container);
			}
			// Acyclic base tree.
			for (size_t i = 1; i < containerCount; ++i) {
				pool[rng() % i]->addItem(pool[i]);
				++storedReferences;
			}
			// Plain items.
			for (size_t i = 0; i < containerCount; ++i) {
				const auto plainCount = rng() % 3;
				for (size_t p = 0; p < plainCount; ++p) {
					auto item = Item::CreateItem(kPlainItemId, 1);
					ASSERT_NE(item, nullptr);
					pool[i]->addItem(item);
					++storedReferences;
				}
			}
			// Malformed back-references: self-loops and ancestor edges. These
			// bypass the add paths exactly like the in-memory shapes the guard
			// exists for; each one adds one stored reference.
			const auto backEdges = rng() % 3;
			for (size_t e = 0; e < backEdges; ++e) {
				const auto from = rng() % containerCount;
				const auto to = rng() % containerCount; // any target: self, descendant, ancestor
				pool[from]->injectChildReference(pool[to]);
				++storedReferences;
			}

			auto root = pool[0];
			const size_t budget = storedReferences + 16;

			std::map<const Item*, int> occurrences;
			size_t steps = 0;
			ContainerIterator traversal = root->iterator();
			while (traversal.hasNext()) {
				auto item = *traversal;
				ASSERT_NE(item, nullptr);
				++occurrences[item.get()];
				ASSERT_LE(++steps, budget) << "cyclic traversal exceeded bounded work (trial=" << trial << ")";
				traversal.advance();
			}

			// Container objects may legitimately be yielded once per stored
			// reference (before the cycle guard cuts their subtree), but a
			// plain item has exactly one stored home: it must never repeat.
			for (const auto &[item, count] : occurrences) {
				if (!item->getContainer()) {
					EXPECT_LE(count, 1) << "plain item " << item << " yielded " << count << " times (trial=" << trial << ")";
				}
			}
		}
	}

	// F-lifetime-iterator-invalidation
	// Traversal deeper than the configured cap must stop at the cap and
	// report it (hasReachedMaxDepth), while shallow chains must not.
	TEST_F(ContainerIterationPropertyTest, IteratorStopsAtTraversalDepthCapAndReportsIt) {
		auto buildChain = [](size_t length) {
			std::vector<std::shared_ptr<AccessibleContainer>> chain;
			for (size_t i = 0; i < length; ++i) {
				auto container = std::make_shared<AccessibleContainer>(static_cast<uint16_t>(kContainerIdBase + 5), 32);
				if (i > 0) {
					chain[i - 1]->addItem(container);
				}
				chain.push_back(container);
			}
			return chain;
		};

		const auto depthLimit = static_cast<size_t>(g_configManager().getNumber(MAX_CONTAINER_DEPTH));
		ASSERT_GT(depthLimit, 4u) << "fixture config must define a usable maxContainerDepth";

		{
			SCOPED_TRACE("shallow chain of 3");
			auto chain = buildChain(3);
			size_t steps = 0;
			ContainerIterator traversal = chain[0]->iterator();
			while (traversal.hasNext()) {
				(void)*traversal;
				++steps;
				traversal.advance();
			}
			// The root itself is not an item: a chain of N containers stores
			// N-1 references.
			EXPECT_EQ(2u, steps);
			EXPECT_FALSE(traversal.hasReachedMaxDepth());
		}
		{
			SCOPED_TRACE("chain beyond the cap");
			auto chain = buildChain(depthLimit + 5);
			size_t steps = 0;
			ContainerIterator traversal = chain[0]->iterator();
			while (traversal.hasNext()) {
				(void)*traversal;
				ASSERT_LE(++steps, depthLimit + 8) << "depth cap not enforced";
				traversal.advance();
			}
			EXPECT_TRUE(traversal.hasReachedMaxDepth()) << "over-deep chain did not report the cap";
		}
	}

	// F-lifetime-iterator-invalidation
	// Removing the just-yielded item mid-iteration must not crash, must not
	// replay the removed pointer, and must terminate (022fb6f25).
	TEST_F(ContainerIterationPropertyTest, IteratorSurvivesRemovalOfTheYieldedItem) {
		std::mt19937 rng(20260409);
		for (int trial = 0; trial < 16; ++trial) {
			SCOPED_TRACE(testing::Message() << "seed=20260409 trial=" << trial);
			auto root = std::make_shared<AccessibleContainer>(static_cast<uint16_t>(kContainerIdBase + 5), 32);
			ASSERT_NE(root, nullptr);

			std::vector<std::shared_ptr<Item>> stored;
			const auto itemCount = 1 + rng() % 12;
			for (size_t i = 0; i < itemCount; ++i) {
				auto item = Item::CreateItem(kPlainItemId, 1);
				ASSERT_NE(item, nullptr);
				stored.push_back(item);
				root->addItem(item);
			}

			std::map<const Item*, int> occurrences;
			size_t steps = 0;
			ContainerIterator traversal = root->iterator();
			while (traversal.hasNext()) {
				auto item = *traversal;
				ASSERT_NE(item, nullptr);
				const auto index = traversal.getCurrentIndex();
				++occurrences[item.get()];
				ASSERT_LE(++steps, itemCount + 1) << "iteration did not terminate after removals";
				if (rng() % 3 == 0) {
					root->removeItemByIndex(index, 1); // removes exactly the yielded item
				}
				traversal.advance();
			}

			for (const auto &[item, count] : occurrences) {
				EXPECT_EQ(1, count) << "item " << item << " observed " << count << " times across removals (trial=" << trial << ")";
			}
		}
	}

} // namespace
