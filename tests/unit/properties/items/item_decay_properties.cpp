/**
 * Canary - A free and open-source MMORPG server emulator
 * Copyright (©) 2019–present OpenTibiaBR <opentibiabr@outlook.com>
 * Repository: https://github.com/opentibiabr/canary
 * License: https://github.com/opentibiabr/canary/blob/main/LICENSE
 * Contributors: https://github.com/opentibiabr/canary/graphs/contributors
 * Website: https://docs.opentibiabr.com/
 */

// Property tests for the item decay timer and creation-time transforms.
//
// Families covered here:
//   F-item-decay-lifecycle — a paused item's duration is exactly the stored
//     value; a decaying item's remaining duration is clamped into
//     [0, stored] (never negative, 5c6498f4c), counts down across calls and
//     is preserved by the persistence round-trip (15275499e).
//   F-item-equipment-normalization — creating an item whose type is in the
//     active equipment state must normalize it to its inactive base type
//     with no running timer, for every transform/decay flag combination
//     (item_parse MOVE_EVENT_DEEQUIP -> hasDeEquipEvent). This is the
//     creation-side twin of the decay transform-loop guard.

#ifndef USE_PRECOMPILED_HEADERS
	#include <limits>
	#include <random>
#endif

#include <gtest/gtest.h>

#include "items/item.hpp"
#include "items/items.hpp"
#include "utils/tools.hpp"

#include "item_properties_fixture.hpp"

namespace {

	using test::properties::items::ItemPropertiesTest;
	using test::properties::items::kActiveEquipmentId;
	using test::properties::items::kPausedEquipmentId;
	using test::properties::items::kPlainItemId;

	class ItemDecayPropertyTest : public ItemPropertiesTest {
	protected:
		static std::shared_ptr<Item> roundTrip(const std::shared_ptr<Item> &item) {
			PropWriteStream stream;
			item->serializeAttr(stream);
			size_t size = 0;
			const char* data = stream.getStream(size);
			PropStream in;
			in.init(data, size);
			auto loaded = Item::CreateItem(item->getID(), static_cast<uint16_t>(item->getSubType()));
			EXPECT_NE(loaded, nullptr);
			if (loaded) {
				EXPECT_TRUE(loaded->unserializeAttr(in));
			}
			return loaded;
		}
	};

	// F-item-decay-lifecycle
	// Paused durations are exact; decaying durations are clamped into
	// [0, stored], never negative, never grow between two reads; setting the
	// decay state back to false drops the expiry timestamp entirely.
	TEST_F(ItemDecayPropertyTest, DecayDurationIsExactWhenPausedAndClampedWhileDecaying) {
		SCOPED_TRACE("durations {0,1,1000,86400000,INT32_MAX}; deterministic");
		for (const int32_t paused : { 0, 1, 1000, 86400000, std::numeric_limits<int32_t>::max() }) {
			auto item = Item::CreateItem(kPlainItemId, 1);
			ASSERT_NE(item, nullptr);
			item->setDuration(paused);
			EXPECT_EQ(paused, item->getDuration()) << "paused duration not preserved";
			EXPECT_EQ(DECAYING_FALSE, item->getDecaying());

			// Persistence: the stored duration must survive save->load.
			auto loaded = roundTrip(item);
			ASSERT_NE(loaded, nullptr);
			EXPECT_EQ(paused, loaded->getDuration()) << "duration corrupted by save->load";
		}

		{
			SCOPED_TRACE("decaying with future expiry");
			auto item = Item::CreateItem(kPlainItemId, 1);
			ASSERT_NE(item, nullptr);
			constexpr int32_t stored = 86400000; // one day in ms
			item->setDuration(stored);
			item->setDecaying(DECAYING_TRUE);
			item->setAttribute(ItemAttribute_t::DURATION_TIMESTAMP, static_cast<int64_t>(OTSYS_TIME()) + stored);

			const auto first = item->getDuration();
			EXPECT_GE(first, 0) << "remaining duration went negative";
			EXPECT_LE(first, stored) << "remaining duration exceeded the stored value";
			const auto second = item->getDuration();
			EXPECT_GE(first, second) << "remaining duration grew between reads";
			EXPECT_LE(second, stored);

			// Expired timestamp: remaining must clamp to exactly zero.
			item->setAttribute(ItemAttribute_t::DURATION_TIMESTAMP, static_cast<int64_t>(OTSYS_TIME()) - 1);
			EXPECT_EQ(0, item->getDuration()) << "expired decay reported a negative or non-zero remaining time";
		}

		{
			SCOPED_TRACE("decay stop clears the timestamp");
			auto item = Item::CreateItem(kPlainItemId, 1);
			ASSERT_NE(item, nullptr);
			item->setDuration(5000);
			item->setDecaying(DECAYING_TRUE);
			item->setAttribute(ItemAttribute_t::DURATION_TIMESTAMP, static_cast<int64_t>(OTSYS_TIME()) + 5000);
			item->setDecaying(DECAYING_FALSE);
			EXPECT_EQ(5000, item->getDuration()) << "stopping decay did not restore the stored duration";
			EXPECT_FALSE(item->hasAttribute(ItemAttribute_t::DURATION_TIMESTAMP)) << "stale expiry timestamp kept after decay stop";
		}

		{
			SCOPED_TRACE("decaying item persists its remaining time and pending state");
			auto item = Item::CreateItem(kPlainItemId, 1);
			ASSERT_NE(item, nullptr);
			item->setDuration(5000);
			item->setDecaying(DECAYING_TRUE);
			item->setAttribute(ItemAttribute_t::DURATION_TIMESTAMP, static_cast<int64_t>(OTSYS_TIME()) + 5000);
			const auto remaining = item->getDuration();

			auto loaded = roundTrip(item);
			ASSERT_NE(loaded, nullptr);
			EXPECT_EQ(DECAYING_PENDING, loaded->getDecaying())
				<< "decaying item loaded without its decay state";
			EXPECT_EQ(remaining, loaded->getDuration()) << "remaining duration not preserved across save->load";
		}
	}

	// F-item-equipment-normalization
	// For every (hasDeEquipEvent, decayTime, decayTo) combination, creating
	// the active equipment type yields exactly its inactive base type, that
	// base type is not itself active (no self-perpetuating transform chain),
	// and the created item starts paused with zero duration.
	TEST_F(ItemDecayPropertyTest, CreatingActiveEquipmentNormalizesToItsInactiveBaseType) {
		for (int trial = 0; trial < 16; ++trial) {
			const bool hasDeEquipEvent = (trial % 2) == 0;
			const uint32_t decayTime = (trial % 4) < 2 ? 3600 : 0;
			const bool decayToTarget = (trial % 8) < 4;

			auto &registry = Item::items.getItems();
			auto &active = registry[kActiveEquipmentId];
			active = ItemType {};
			active.id = kActiveEquipmentId;
			active.name = "props active equipment";
			active.pickupable = true;
			active.transformDeEquipTo = kPausedEquipmentId;
			active.decayTime = decayTime;
			active.hasDeEquipEvent = hasDeEquipEvent;
			active.decayTo = decayToTarget ? static_cast<int32_t>(kPausedEquipmentId) : -1;

			SCOPED_TRACE(testing::Message() << "trial=" << trial << " hasDeEquipEvent=" << hasDeEquipEvent << " decayTime=" << decayTime << " decayTo=" << active.decayTo);

			const bool expectedActive = active.isActiveEquipment();
			const uint16_t expectedCreated = expectedActive ? kPausedEquipmentId : kActiveEquipmentId;

			auto item = Item::CreateItem(kActiveEquipmentId, 1);
			ASSERT_NE(item, nullptr);
			EXPECT_EQ(expectedCreated, item->getID()) << "creation did not normalize the active equipment state";

			const auto &createdType = Item::items.getItemType(item->getID());
			EXPECT_FALSE(createdType.isActiveEquipment()) << "created item type is itself active equipment: transform chain can loop";
			if (expectedActive) {
				// Normalized to the paused base type: no running timer.
				EXPECT_EQ(0, item->getDuration()) << "created item did not start paused";
			} else {
				// Non-active types keep their own paused duration.
				EXPECT_EQ(static_cast<uint32_t>(decayTime * 1000), static_cast<uint32_t>(item->getDuration()))
					<< "created item duration diverged from its type's decay time";
			}
			EXPECT_EQ(DECAYING_FALSE, item->getDecaying()) << "created item must never start decaying";
		}
	}

} // namespace
