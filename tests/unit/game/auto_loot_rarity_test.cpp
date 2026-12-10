/**
 * Canary - A free and open-source MMORPG server emulator
 * Copyright (©) 2019–present OpenTibiaBR <opentibiabr@outlook.com>
 * Repository: https://github.com/opentibiabr/canary
 * License: https://github.com/opentibiabr/canary/blob/main/LICENSE
 * Contributors: https://github.com/opentibiabr/canary/graphs/contributors
 * Website: https://docs.opentibiabr.org/
 */

// AutoLoot under a rarity floor (autoLootMinRarity): which item ids of a loot
// table qualify, and what the corpse collection leaves behind.

#ifndef USE_PRECOMPILED_HEADERS
	#include <cstdint>
	#include <memory>
	#include <set>
	#include <vector>
#endif

#include <gtest/gtest.h>

#include "creatures/creatures_definitions.hpp"
#include "creatures/players/player.hpp"
#include "enums/object_category.hpp"
#include "game/game.hpp"
#include "items/containers/container.hpp"
#include "items/item.hpp"

// Owns the config load containers need and the test item types; restored on teardown.
#include "../properties/items/item_properties_fixture.hpp"

namespace {
	using test::properties::items::kContainerIdBase;
	using test::properties::items::kPlainItemId;
	using test::properties::items::kStackItemId;

	// Base drop chances (100000 = 100%) standing in for the bestiary loot classes.
	constexpr uint32_t VERY_RARE_CHANCE = 100;
	constexpr uint32_t SEMI_RARE_CHANCE = 1000;
	constexpr uint32_t UNCOMMON_CHANCE = 5000;
	constexpr uint32_t COMMON_CHANCE = 30000;

	LootBlock loot(uint16_t id, uint32_t chance) {
		LootBlock block;
		block.id = id;
		block.chance = chance;
		return block;
	}

	uint64_t amountOf(const std::shared_ptr<Container> &container, uint16_t id) {
		uint64_t amount = 0;
		for (const auto &item : container->getItems(true)) {
			if (item->getID() == id) {
				amount += item->getItemCount();
			}
		}
		return amount;
	}
}

TEST(AutoLootRarityTest, ZeroFloorKeepsEveryId) {
	const std::vector<LootBlock> lootList = {
		loot(1, VERY_RARE_CHANCE),
		loot(2, COMMON_CHANCE),
		loot(3, 100000),
	};

	EXPECT_EQ((std::set<uint16_t> { 1, 2, 3 }), Game::autoLootRareItemIds(0, lootList));
}

TEST(AutoLootRarityTest, FloorKeepsTheEntriesTheBestiaryClassesAtOrAboveIt) {
	const std::vector<LootBlock> lootList = {
		loot(1, VERY_RARE_CHANCE),
		loot(2, SEMI_RARE_CHANCE),
		loot(3, UNCOMMON_CHANCE),
		loot(4, COMMON_CHANCE),
	};

	EXPECT_EQ((std::set<uint16_t> { 1 }), Game::autoLootRareItemIds(4, lootList));
	EXPECT_EQ((std::set<uint16_t> { 1 }), Game::autoLootRareItemIds(3, lootList));
	EXPECT_EQ((std::set<uint16_t> { 1, 2 }), Game::autoLootRareItemIds(2, lootList));
	EXPECT_EQ((std::set<uint16_t> { 1, 2, 3 }), Game::autoLootRareItemIds(1, lootList));
}

TEST(AutoLootRarityTest, ItemIsOnlyAsRareAsItsMostCommonEntry) {
	// The same id dropped by a rare and by a common entry: whichever rolled, the drop is common.
	const std::vector<LootBlock> mixed = {
		loot(1, VERY_RARE_CHANCE),
		loot(1, COMMON_CHANCE),
	};
	EXPECT_TRUE(Game::autoLootRareItemIds(1, mixed).empty());

	const std::vector<LootBlock> bothRare = {
		loot(2, VERY_RARE_CHANCE),
		loot(2, 150),
	};
	EXPECT_EQ((std::set<uint16_t> { 2 }), Game::autoLootRareItemIds(4, bothRare));
}

TEST(AutoLootRarityTest, FloorIsClampedToTheClassScale) {
	const std::vector<LootBlock> lootList = {
		loot(1, VERY_RARE_CHANCE),
		loot(2, COMMON_CHANCE),
	};

	EXPECT_EQ((std::set<uint16_t> { 1, 2 }), Game::autoLootRareItemIds(-5, lootList));
	EXPECT_EQ(Game::autoLootRareItemIds(4, lootList), Game::autoLootRareItemIds(99, lootList));
}

TEST(AutoLootRarityTest, EmptyLootTableHasNothingToCollect) {
	EXPECT_TRUE(Game::autoLootRareItemIds(3, {}).empty());
	EXPECT_TRUE(Game::autoLootRareItemIds(0, {}).empty());
}

class AutoLootCorpseTest : public test::properties::items::ItemPropertiesTest {
protected:
	// A corpse holding one rare and one common drop, and a player whose managed loot container
	// (the quick loot destination) is a backpack for both categories.
	struct Scenario {
		std::shared_ptr<Player> player;
		std::shared_ptr<Container> corpse;
		std::shared_ptr<Container> backpack;
	};

	static Scenario corpseWithOneRareAndOneCommonDrop() {
		Scenario scenario;
		scenario.player = std::make_shared<Player>();
		// A loaded player always has a group; without one hasFlag() dereferences a null group.
		scenario.player->setGroup(std::make_shared<Group>());
		scenario.backpack = Container::create(kContainerIdBase + 5); // capacity 32
		scenario.corpse = Container::create(kContainerIdBase + 5);

		const auto rare = Item::CreateItem(kPlainItemId, 1);
		const auto common = Item::CreateItem(kStackItemId, 7);
		// A non-premium player's loot always goes to the container of the default category.
		scenario.player->refreshManagedContainer(OBJECTCATEGORY_DEFAULT, scenario.backpack, true);
		for (const auto &item : { rare, common }) {
			scenario.player->refreshManagedContainer(g_game().getObjectCategory(item), scenario.backpack, true);
		}
		scenario.corpse->addItem(rare);
		scenario.corpse->addItem(common);
		return scenario;
	}
};

TEST_F(AutoLootCorpseTest, RarityFloorCollectsTheListedIdsAndLeavesTheRestOnTheCorpse) {
	const auto scenario = corpseWithOneRareAndOneCommonDrop();
	const std::set<uint16_t> autoLootOnly = { kPlainItemId };

	g_game().playerQuickLootCorpse(scenario.player, scenario.corpse, Position(), false, &autoLootOnly);

	EXPECT_EQ(1, amountOf(scenario.backpack, kPlainItemId));
	EXPECT_EQ(0, amountOf(scenario.backpack, kStackItemId));
	EXPECT_EQ(7, amountOf(scenario.corpse, kStackItemId));
	EXPECT_EQ(0, amountOf(scenario.corpse, kPlainItemId));
}

TEST_F(AutoLootCorpseTest, EmptyAllowListCollectsNothing) {
	const auto scenario = corpseWithOneRareAndOneCommonDrop();
	const std::set<uint16_t> autoLootOnly;

	g_game().playerQuickLootCorpse(scenario.player, scenario.corpse, Position(), false, &autoLootOnly);

	EXPECT_EQ(0, scenario.backpack->getItemHoldingCount());
	EXPECT_EQ(1, amountOf(scenario.corpse, kPlainItemId));
	EXPECT_EQ(7, amountOf(scenario.corpse, kStackItemId));
}

TEST_F(AutoLootCorpseTest, WithoutAnAllowListTheWholeCorpseIsCollected) {
	const auto scenario = corpseWithOneRareAndOneCommonDrop();

	g_game().playerQuickLootCorpse(scenario.player, scenario.corpse, Position(), false);

	EXPECT_EQ(1, amountOf(scenario.backpack, kPlainItemId));
	EXPECT_EQ(7, amountOf(scenario.backpack, kStackItemId));
	EXPECT_TRUE(scenario.corpse->empty());
}
