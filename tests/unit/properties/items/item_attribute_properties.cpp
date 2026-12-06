/**
 * Canary - A free and open-source MMORPG server emulator
 * Copyright (©) 2019–present OpenTibiaBR <opentibiabr@outlook.com>
 * Repository: https://github.com/opentibiabr/canary
 * License: https://github.com/opentibiabr/canary/blob/main/LICENSE
 * Contributors: https://github.com/opentibiabr/canary/graphs/contributors
 * Website: https://docs.opentibiabr.com/
 */

// Property tests for item attributes, sub-types and the fluid-type clamp.
//
// Families covered here:
//   F-item-attribute-roundtrip — every attribute (built-in or custom, of any
//     declared type string/bool/double/int64) must survive
//     serializeAttr -> unserializeAttr unchanged (49de5d618, 3255a6349).
//   F-container-slot-contract — the sub-type (fluid type, stack count,
//     charges) must be preserved through the persistence round-trip,
//     including the empty-fluid-container case (a4bc45594).
//   F-bounds-enum-clamp — whatever count a fluid container is created with,
//     the stored FLUIDTYPE stays inside the clamped enum domain
//     (c8f7233c1 / 5c4b79d03).

#ifndef USE_PRECOMPILED_HEADERS
	#include <magic_enum/magic_enum.hpp>
	#include <random>
	#include <string>
#endif

#include <gtest/gtest.h>

#include "io/fileloader.hpp"
#include "items/item.hpp"
#include "items/items.hpp"

#include "item_properties_fixture.hpp"

namespace {

	using test::properties::items::ItemPropertiesTest;
	using test::properties::items::kChargedItemId;
	using test::properties::items::kFluidItemId;
	using test::properties::items::kPlainItemId;
	using test::properties::items::kStackItemId;

	class ItemAttributePropertyTest : public ItemPropertiesTest {
	protected:
		// Serializes the item and loads the byte stream into a fresh item of
		// the same type — the persistence round-trip used by every property
		// below.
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
				EXPECT_TRUE(loaded->unserializeAttr(in)) << "unserializeAttr rejected its own serialization";
			}
			return loaded;
		}

		static std::string randomString(std::mt19937 &rng, size_t length) {
			static const char alphabet[] = "abcXYZ019-_ {}%\\\"'é";
			std::string out;
			out.reserve(length);
			for (size_t i = 0; i < length; ++i) {
				out.push_back(alphabet[rng() % (sizeof(alphabet) - 1)]);
			}
			return out;
		}
	};

	// F-item-attribute-roundtrip
	// For any generated attribute assignment, save->load must be the identity:
	// every built-in attribute keeps its exact value and every custom
	// attribute keeps its declared type and value.
	TEST_F(ItemAttributePropertyTest, SerializeUnserializeRoundTripsEveryAttributeTypeExactly) {
		std::mt19937 rng(20260410);
		for (int trial = 0; trial < 24; ++trial) {
			SCOPED_TRACE(testing::Message() << "seed=20260410 trial=" << trial);
			auto item = Item::CreateItem(kPlainItemId, 1);
			ASSERT_NE(item, nullptr);

			const uint16_t actionId = static_cast<uint16_t>(1 + rng() % 65535);
			const uint32_t weight = 1 + (static_cast<uint32_t>(rng()) << 17 | trial);
			const int32_t attack = static_cast<int32_t>(rng() % 200) - 100;
			const int32_t defense = trial % 2 == 0 ? INT32_MAX : static_cast<int32_t>(rng() % 500);
			const int32_t duration = trial % 3 == 0 ? INT32_MAX : 1 + static_cast<int32_t>(rng() % 1000000);
			const auto text = randomString(rng, rng() % 300);
			const auto writer = randomString(rng, 1 + rng() % 20);
			const auto description = randomString(rng, 1 + rng() % 50);
			const uint64_t writtenDate = 1 + rng();

			item->setAttribute(ItemAttribute_t::ACTIONID, actionId);
			item->setAttribute(ItemAttribute_t::WEIGHT, weight);
			item->setAttribute(ItemAttribute_t::ATTACK, attack);
			item->setAttribute(ItemAttribute_t::DEFENSE, defense);
			item->setAttribute(ItemAttribute_t::DURATION, duration);
			item->setAttribute(ItemAttribute_t::TEXT, text);
			item->setAttribute(ItemAttribute_t::WRITER, writer);
			item->setAttribute(ItemAttribute_t::DESCRIPTION, description);
			item->setAttribute(ItemAttribute_t::DATE, writtenDate);
			item->setAttribute(ItemAttribute_t::NAME, "props name " + std::to_string(trial));

			// Custom attributes of every declared type, at their boundaries.
			const int64_t bigSigned = trial % 2 == 0 ? std::numeric_limits<int64_t>::max() : std::numeric_limits<int64_t>::min();
			item->setCustomAttribute("props.int", bigSigned);
			item->setCustomAttribute("props.zero.int", static_cast<int64_t>(0));
			item->setCustomAttribute("props.bool", (trial % 2) == 1);
			item->setCustomAttribute("props.double", trial % 2 == 0 ? -1.5 : 1234.5678);
			item->setCustomAttribute("props.string", randomString(rng, 1 + rng() % 40));

			auto loaded = roundTrip(item);
			ASSERT_NE(loaded, nullptr);

			EXPECT_EQ(actionId, loaded->getAttribute<uint16_t>(ItemAttribute_t::ACTIONID));
			EXPECT_EQ(weight, loaded->getAttribute<uint32_t>(ItemAttribute_t::WEIGHT));
			EXPECT_EQ(attack, loaded->getAttribute<int32_t>(ItemAttribute_t::ATTACK));
			EXPECT_EQ(defense, loaded->getAttribute<int32_t>(ItemAttribute_t::DEFENSE));
			EXPECT_EQ(duration, loaded->getAttribute<int32_t>(ItemAttribute_t::DURATION));
			EXPECT_EQ(text, loaded->getAttribute<std::string>(ItemAttribute_t::TEXT));
			EXPECT_EQ(writer, loaded->getAttribute<std::string>(ItemAttribute_t::WRITER));
			EXPECT_EQ(description, loaded->getAttribute<std::string>(ItemAttribute_t::DESCRIPTION));
			EXPECT_EQ(writtenDate, loaded->getAttribute<uint64_t>(ItemAttribute_t::DATE));

			ASSERT_NE(loaded->getCustomAttribute("props.int"), nullptr);
			EXPECT_EQ(bigSigned, loaded->getCustomAttribute("props.int")->getInteger());
			ASSERT_NE(loaded->getCustomAttribute("props.zero.int"), nullptr);
			EXPECT_EQ(0, loaded->getCustomAttribute("props.zero.int")->getInteger());
			ASSERT_NE(loaded->getCustomAttribute("props.bool"), nullptr);
			EXPECT_EQ((trial % 2) == 1, loaded->getCustomAttribute("props.bool")->getBool());
			ASSERT_NE(loaded->getCustomAttribute("props.double"), nullptr);
			EXPECT_EQ(trial % 2 == 0 ? -1.5 : 1234.5678, loaded->getCustomAttribute("props.double")->getDouble());
			const auto &expectedCustomString = item->getCustomAttribute("props.string")->getString();
			ASSERT_NE(loaded->getCustomAttribute("props.string"), nullptr);
			EXPECT_EQ(expectedCustomString, loaded->getCustomAttribute("props.string")->getString());
		}
	}

	// F-container-slot-contract
	// The sub-type is the load-bearing part of every stack, fluid container
	// and charged item: after save->load the sub-type must be exactly what it
	// was, including the empty fluid container (sub-type 0) that used to load
	// wrong.
	TEST_F(ItemAttributePropertyTest, SubTypesRoundTripThroughPersistenceIncludingEmptyFluids) {
		SCOPED_TRACE("fluid 0..22, stack 1..100, charges 0..5; deterministic grid");
		for (const uint16_t fluid : { uint16_t { 0 }, uint16_t { 1 }, uint16_t { 5 }, uint16_t { 20 }, uint16_t { 21 }, uint16_t { 22 }, uint16_t { 100 }, uint16_t { 255 }, uint16_t { 256 }, uint16_t { 65535 } }) {
			SCOPED_TRACE(testing::Message() << "fluid count=" << fluid);
			auto item = Item::CreateItem(kFluidItemId, fluid);
			ASSERT_NE(item, nullptr);
			const auto stored = item->getSubType();
			ASSERT_LE(stored, magic_enum::enum_count<Fluids_t>()) << "stored fluid type escaped the clamp domain";

			auto loaded = roundTrip(item);
			ASSERT_NE(loaded, nullptr);
			EXPECT_EQ(stored, loaded->getSubType()) << "fluid sub-type corrupted by save->load";
		}

		for (const uint16_t stack : { uint16_t { 1 }, uint16_t { 99 }, uint16_t { 100 } }) {
			SCOPED_TRACE(testing::Message() << "stack count=" << stack);
			auto item = Item::CreateItem(kStackItemId, stack);
			ASSERT_NE(item, nullptr);
			ASSERT_EQ(stack, item->getItemCount());

			auto loaded = roundTrip(item);
			ASSERT_NE(loaded, nullptr);
			EXPECT_EQ(stack, loaded->getItemCount()) << "stack count corrupted by save->load";
			EXPECT_EQ(stack, loaded->getSubType());
		}

		for (const uint16_t charges : { uint16_t { 0 }, uint16_t { 1 }, uint16_t { 3 }, uint16_t { 5 } }) {
			SCOPED_TRACE(testing::Message() << "charges=" << charges);
			auto item = Item::CreateItem(kChargedItemId, charges);
			ASSERT_NE(item, nullptr);
			const auto expected = charges == 0 ? 5 : charges; // count 0 means "default charges"
			EXPECT_EQ(expected, item->getSubType());

			auto loaded = roundTrip(item);
			ASSERT_NE(loaded, nullptr);
			EXPECT_EQ(expected, loaded->getSubType()) << "charges corrupted by save->load";
		}
	}

	// F-bounds-enum-clamp
	// A fluid container may be created with any uint16 count (Lua bindings,
	// talkactions): whatever the input, the stored FLUIDTYPE is the clamped
	// value min(count, enum bound) and never wraps or escapes the domain.
	TEST_F(ItemAttributePropertyTest, FluidTypeCreationClampsAnyCountIntoTheEnumDomain) {
		std::mt19937 rng(20260411);
		const auto bound = static_cast<uint16_t>(magic_enum::enum_count<Fluids_t>());

		for (const uint32_t count : { 0u, 1u, 20u, 21u, 22u, 100u, 255u, 256u, 65535u }) {
			SCOPED_TRACE(testing::Message() << "count=" << count);
			auto item = Item::CreateItem(kFluidItemId, static_cast<uint16_t>(count));
			ASSERT_NE(item, nullptr);
			const auto stored = item->getSubType();
			EXPECT_LE(stored, bound) << "stored fluid type " << stored << " outside the enum domain (count=" << count << ")";
			EXPECT_EQ(std::min<uint32_t>(count, bound), stored);
		}

		for (int trial = 0; trial < 64; ++trial) {
			const auto count = static_cast<uint16_t>(rng() % 65536);
			auto item = Item::CreateItem(kFluidItemId, count);
			ASSERT_NE(item, nullptr);
			EXPECT_LE(item->getSubType(), bound) << "random count=" << count << " stored " << item->getSubType();
		}
	}

} // namespace
