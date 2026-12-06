/**
 * Canary - A free and open-source MMORPG server emulator
 * Copyright (©) 2019–present OpenTibiaBR <opentibiabr@outlook.com>
 * Repository: https://github.com/opentibiabr/canary
 * License: https://github.com/opentibiabr/canary/blob/main/LICENSE
 * Contributors: https://github.com/opentibiabr/canary/graphs/contributors
 * Website: https://docs.opentibiabr.com/
 */

// Property tests for the imbuement slot state machine on items.
//
// Families covered here:
//   F-imbuement-contract — an item's imbuement slots report exactly the
//     first free slot, never an occupied one and never past the slot count;
//     the free-slot cursor advances one step per applied imbuement
//     (dd0347999 duplicate-apply, ff78b2c19 empty-slot check).
//   F-imbuement-state — apply/clear are inverse operations on a slot, the
//     stored duration decodes exactly for every duration in the uint24
//     encoding domain, applying with duration 0 is a clear, and applied
//     state (imbuement + duration) survives the persistence round-trip
//     (2a5a0e74d, aeafadcde, b10b3f47a).

#ifndef USE_PRECOMPILED_HEADERS
	#include <filesystem>
	#include <optional>
	#include <random>
	#include <string>
#endif

#include <gtest/gtest.h>

#include "creatures/players/imbuements/imbuements.hpp"
#include "io/fileloader.hpp"
#include "items/item.hpp"
#include "items/items.hpp"

#include "../../../shared/imbuements/imbuements_test_fixture.hpp"
#include "item_properties_fixture.hpp"

namespace {

	using test::properties::items::kImbuementItemId;
	using ImbuementPropertyTestBase = test::imbuements::ImbuementsTestBase;

	// item.cpp encodes slot keys as "500 + slot" (its private
	// ITEM_IMBUEMENT_SLOT define); the item API never exposes it, so the
	// tests observe slots through getImbuementInfo only.
	constexpr uint8_t kImbuementSlots = 3;
	constexpr uint16_t kPrecisionImbuementId = 1;
	constexpr uint16_t kSecondImbuementId = 2;

	class ImbuementPropertyTest : public ImbuementPropertyTestBase {
	protected:
		void SetUp() override {
			ImbuementPropertyTestBase::SetUp();

			auto &registry = Item::items.getItems();
			originalItemsSize_ = registry.size();
			if (kImbuementItemId < registry.size()) {
				originalItem_.emplace(std::move(registry[kImbuementItemId]));
			}
			if (registry.size() <= kImbuementItemId) {
				registry.resize(static_cast<size_t>(kImbuementItemId) + 1);
			}
			auto &imbued = registry[kImbuementItemId];
			imbued = ItemType {};
			imbued.id = kImbuementItemId;
			imbued.name = "props imbuement item";
			imbued.pickupable = true;
			imbued.imbuementSlot = kImbuementSlots;

			ASSERT_NE(nullptr, g_imbuements().getImbuement(kPrecisionImbuementId)) << "fixture must load imbuement id 1";
			ASSERT_NE(nullptr, g_imbuements().getImbuement(kSecondImbuementId)) << "fixture must load imbuement id 2";
		}

		void TearDown() override {
			auto &registry = Item::items.getItems();
			if (originalItem_) {
				registry[kImbuementItemId] = std::move(*originalItem_);
			}
			if (registry.size() > originalItemsSize_) {
				registry.resize(originalItemsSize_);
			}
			ImbuementPropertyTestBase::TearDown();
		}

		static bool slotOccupied(const std::shared_ptr<Item> &item, uint8_t slot) {
			ImbuementInfo info;
			return item->getImbuementInfo(slot, &info);
		}

		static std::shared_ptr<Item> newImbuableItem() {
			return Item::CreateItem(kImbuementItemId, 1);
		}

		static std::shared_ptr<Item> roundTrip(const std::shared_ptr<Item> &item) {
			PropWriteStream stream;
			item->serializeAttr(stream);
			size_t size = 0;
			const char* data = stream.getStream(size);
			PropStream in;
			in.init(data, size);
			auto loaded = Item::CreateItem(item->getID(), 1);
			EXPECT_NE(loaded, nullptr);
			if (loaded) {
				EXPECT_TRUE(loaded->unserializeAttr(in));
			}
			return loaded;
		}

		size_t originalItemsSize_ = 0;
		std::optional<ItemType> originalItem_;
	};

	// F-imbuement-contract
	// Over any generated apply/clear sequence, the item reports exactly the
	// first free slot: it is inside [-1, slotCount), the reported slot is
	// empty, every slot below it is occupied, and applying into the reported
	// slot advances the cursor by exactly one step (or to -1 when full).
	TEST_F(ImbuementPropertyTest, FreeSlotCursorReportsExactlyTheFirstEmptySlot) {
		std::mt19937 rng(20260414);
		for (int trial = 0; trial < 12; ++trial) {
			auto item = newImbuableItem();
			ASSERT_NE(item, nullptr);
			SCOPED_TRACE(testing::Message() << "seed=20260414 trial=" << trial);

			for (int step = 0; step < 16; ++step) {
				const auto free = item->getFreeImbuementSlot();
				ASSERT_TRUE(free == -1 || (free >= 0 && free < static_cast<int8_t>(kImbuementSlots)))
					<< "free slot " << free << " outside [-1, " << kImbuementSlots << ")";

				for (int8_t slot = 0; slot < free; ++slot) {
					EXPECT_TRUE(slotOccupied(item, static_cast<uint8_t>(slot))) << "slot " << slot << " below the reported free slot is empty";
				}
				if (free >= 0) {
					EXPECT_FALSE(slotOccupied(item, static_cast<uint8_t>(free))) << "reported free slot is occupied";
				}

				// Advance through the reported free slot. When the state is a
				// pure prefix fill (everything above the free slot is empty),
				// the cursor must move exactly one occupied slot per apply.
				if (free >= 0) {
					const auto id = static_cast<uint16_t>((rng() % 2) == 0 ? kPrecisionImbuementId : kSecondImbuementId);
					const auto duration = static_cast<uint32_t>(1 + rng() % 1000000);

					bool purePrefix = true;
					for (uint8_t above = static_cast<uint8_t>(free + 1); above < kImbuementSlots; ++above) {
						purePrefix = purePrefix && !slotOccupied(item, above);
					}
					item->setImbuement(static_cast<uint8_t>(free), id, duration);

					if (purePrefix) {
						const auto next = item->getFreeImbuementSlot();
						EXPECT_TRUE(next == free + 1 || (free + 1 >= kImbuementSlots && next == -1))
							<< "cursor jumped from " << free << " to " << next << " after a single apply";
					}
				} else {
					// Full item: clear a random occupied slot and the cursor
					// must return to exactly that slot.
					const auto clearedSlot = static_cast<uint8_t>(rng() % kImbuementSlots);
					item->clearImbuement(clearedSlot, 0);
					EXPECT_EQ(clearedSlot, item->getFreeImbuementSlot()) << "clearing slot did not reopen exactly that slot";
				}
			}
		}
	}

	// F-imbuement-state
	// apply -> observe -> clear -> observe is the identity; the duration
	// round-trips exactly through the (duration << 8 | id) encoding for the
	// whole uint24 domain; apply with duration 0 clears; applied state
	// survives save->load with the same imbuement and duration.
	TEST_F(ImbuementPropertyTest, ApplyClearAreInverseAndDurationsRoundTripThroughPersistence) {
		for (const uint32_t duration : { 1u, 2u, 3600u, 1000000u, (1u << 24) - 1u }) {
			auto item = newImbuableItem();
			ASSERT_NE(item, nullptr);
			SCOPED_TRACE(testing::Message() << "duration=" << duration);

			ImbuementInfo info;
			EXPECT_FALSE(item->getImbuementInfo(0, &info)) << "fresh slot reported occupied";

			item->setImbuement(0, kPrecisionImbuementId, duration);
			ASSERT_TRUE(item->getImbuementInfo(0, &info)) << "apply did not occupy the slot";
			EXPECT_EQ(duration, info.duration) << "stored duration does not decode to the applied value";
			EXPECT_EQ(g_imbuements().getImbuement(kPrecisionImbuementId), info.imbuement) << "stored imbuement id does not decode to the applied imbuement";

			item->clearImbuement(0, kPrecisionImbuementId);
			EXPECT_FALSE(item->getImbuementInfo(0, &info)) << "clear did not empty the slot";

			item->setImbuement(0, kPrecisionImbuementId, duration);
			ASSERT_TRUE(item->getImbuementInfo(0, &info));
			EXPECT_EQ(duration, info.duration) << "re-apply diverged from the first apply";

			// Apply with duration 0 must equal clear (the encoding's empty
			// value is 0).
			item->setImbuement(0, kPrecisionImbuementId, 0);
			EXPECT_FALSE(item->getImbuementInfo(0, &info)) << "apply with duration 0 did not leave the slot empty";
		}

		{
			SCOPED_TRACE("persistence");
			auto item = newImbuableItem();
			ASSERT_NE(item, nullptr);
			item->setImbuement(1, kSecondImbuementId, 7200);
			item->setImbuement(2, kPrecisionImbuementId, 42);

			auto loaded = roundTrip(item);
			ASSERT_NE(loaded, nullptr);

			ImbuementInfo info;
			EXPECT_FALSE(loaded->getImbuementInfo(0, &info)) << "empty slot became occupied by save->load";
			ASSERT_TRUE(loaded->getImbuementInfo(1, &info));
			EXPECT_EQ(7200u, info.duration);
			EXPECT_EQ(g_imbuements().getImbuement(kSecondImbuementId), info.imbuement);
			ASSERT_TRUE(loaded->getImbuementInfo(2, &info));
			EXPECT_EQ(42u, info.duration);
			EXPECT_EQ(g_imbuements().getImbuement(kPrecisionImbuementId), info.imbuement);
		}
	}

} // namespace
