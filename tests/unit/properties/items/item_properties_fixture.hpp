/**
 * Canary - A free and open-source MMORPG server emulator
 * Copyright (©) 2019–present OpenTibiaBR <opentibiabr@outlook.com>
 * Repository: https://github.com/opentibiabr/canary
 * License: https://github.com/opentibiabr/canary/blob/main/LICENSE
 * Contributors: https://github.com/opentibiabr/canary/graphs/contributors
 * Website: https://docs.opentibiabr.com/
 */

#pragma once

#ifndef USE_PRECOMPILED_HEADERS
	#include <filesystem>
	#include <optional>
	#include <string>
#endif

#include <gtest/gtest.h>

#include "config/configmanager.hpp"
#include "items/item.hpp"
#include "items/items.hpp"
#include "lib/di/container.hpp"
#include "lib/logging/in_memory_logger.hpp"

namespace test::properties::items {

	// Test item ids. They live above the real id space used by canary_props
	// (which never loads appearances.dat) and below the ids used by
	// tests/unit/items/item_creation_test.cpp (64998+), so the two suites can
	// never fight over the same ItemType slots.
	constexpr uint16_t kPlainItemId = 63500; // pickupable, non-stackable
	constexpr uint16_t kStackItemId = 63501; // pickupable, stackable (stackSize 100)
	constexpr uint16_t kChargedItemId = 63502; // non-stackable, 5 charges
	constexpr uint16_t kFluidItemId = 63503; // fluid container
	constexpr uint16_t kContainerIdBase = 63510; // + i, maxItems = capacityOfIndex(i)
	constexpr uint16_t kActiveEquipmentId = 63520; // transformDeEquipTo -> paused
	constexpr uint16_t kPausedEquipmentId = 63521; // de-equip target
	constexpr uint16_t kImbuementItemId = 63522; // 3 imbuement slots

	/**
	 * Fixture shared by every items/ property test.
	 *
	 * Registers the test ItemTypes above into the global Items registry and
	 * restores the previous entries on teardown, so the tests stay independent
	 * and never leak registrations into other suites. It also points the config
	 * manager at an existing fixture config: Container depends on configured
	 * defaults (maxItem, maxContainerDepth) that are only registered by a
	 * config load, and a fresh test process never loads one on its own.
	 */
	class ItemPropertiesTest : public ::testing::Test {
	protected:
		static constexpr size_t kRegisteredIds[] = {
			kPlainItemId,
			kStackItemId,
			kChargedItemId,
			kFluidItemId,
			kContainerIdBase,
			kContainerIdBase + 1,
			kContainerIdBase + 2,
			kContainerIdBase + 3,
			kContainerIdBase + 4,
			kContainerIdBase + 5,
			kActiveEquipmentId,
			kPausedEquipmentId,
			kImbuementItemId,
		};

		void SetUp() override {
			previousPath_ = std::filesystem::current_path();
			const auto repoRoot = detectRepoRoot(previousPath_);
			ASSERT_FALSE(repoRoot.empty()) << "Could not locate repository root from " << previousPath_.string();
			std::filesystem::current_path(repoRoot);

			previousConfigFile_ = g_configManager().getConfigFileLua();
			(void)g_configManager().setConfigFileLua("tests/fixture/config/events_scheduler_test.lua");
			ASSERT_TRUE(g_configManager().reload());

			auto &registry = Item::items.getItems();
			originalItemsSize_ = registry.size();
			for (const auto id : kRegisteredIds) {
				if (id < registry.size()) {
					originalItems_[slotOf(id)].emplace(std::move(registry[id]));
				}
			}
			const auto maxId = kRegisteredIds[std::size(kRegisteredIds) - 1];
			if (registry.size() <= maxId) {
				registry.resize(static_cast<size_t>(maxId) + 1);
			}

			registerTestItemTypes();
		}

		void TearDown() override {
			auto &registry = Item::items.getItems();
			for (const auto id : kRegisteredIds) {
				if (originalItems_[slotOf(id)]) {
					registry[id] = std::move(*originalItems_[slotOf(id)]);
				}
			}
			if (registry.size() > originalItemsSize_) {
				registry.resize(originalItemsSize_);
			}

			(void)g_configManager().setConfigFileLua(previousConfigFile_);
			(void)g_configManager().reload();
			std::filesystem::current_path(previousPath_);
		}

		// Capacities indexed by kContainerIdBase + i.
		static constexpr uint16_t containerCapacityOf(size_t index) {
			constexpr uint16_t capacities[] = { 0, 1, 2, 4, 8, 32 };
			return capacities[index];
		}

	private:
		void registerTestItemTypes() {
			auto &registry = Item::items.getItems();

			auto &plain = registry[kPlainItemId];
			plain = ItemType {};
			plain.id = kPlainItemId;
			plain.name = "props plain item";
			plain.pickupable = true;
			plain.movable = true; // movable items persist ACTIONID through save->load

			auto &stackable = registry[kStackItemId];
			stackable = ItemType {};
			stackable.id = kStackItemId;
			stackable.name = "props stack item";
			stackable.pickupable = true;
			stackable.movable = true;
			stackable.stackable = true;
			stackable.stackSize = 100;

			auto &charged = registry[kChargedItemId];
			charged = ItemType {};
			charged.id = kChargedItemId;
			charged.name = "props charged item";
			charged.pickupable = true;
			charged.movable = true;
			charged.charges = 5;

			auto &fluid = registry[kFluidItemId];
			fluid = ItemType {};
			fluid.id = kFluidItemId;
			fluid.name = "props fluid container";
			fluid.pickupable = true;
			fluid.movable = true;
			fluid.group = ITEM_GROUP_FLUID;

			for (size_t index = 0; index <= 5; ++index) {
				const auto id = static_cast<uint16_t>(kContainerIdBase + index);
				auto &containerType = registry[id];
				containerType = ItemType {};
				containerType.id = id;
				containerType.name = "props container " + std::to_string(index);
				containerType.group = ITEM_GROUP_CONTAINER;
				containerType.maxItems = containerCapacityOf(index);
			}

			auto &paused = registry[kPausedEquipmentId];
			paused = ItemType {};
			paused.id = kPausedEquipmentId;
			paused.name = "props paused equipment";
			paused.pickupable = true;

			// The active variant of the paused equipment: de-equips (and, when
			// timed, decays) into the paused type.
			auto &active = registry[kActiveEquipmentId];
			active = ItemType {};
			active.id = kActiveEquipmentId;
			active.name = "props active equipment";
			active.pickupable = true;
			active.transformDeEquipTo = kPausedEquipmentId;
			active.decayTime = 3600;
			active.hasDeEquipEvent = true;

			auto &imbued = registry[kImbuementItemId];
			imbued = ItemType {};
			imbued.id = kImbuementItemId;
			imbued.name = "props imbuement item";
			imbued.pickupable = true;
			imbued.imbuementSlot = 3;
		}

		static size_t slotOf(uint16_t id) {
			for (size_t index = 0; index < std::size(kRegisteredIds); ++index) {
				if (kRegisteredIds[index] == id) {
					return index;
				}
			}
			return 0;
		}

		[[nodiscard]] static std::filesystem::path detectRepoRoot(const std::filesystem::path &start) {
			const auto configPath = std::filesystem::path("tests/fixture/config/events_scheduler_test.lua");
			auto current = start;
			while (true) {
				std::error_code ec;
				if (std::filesystem::exists(current / configPath, ec)) {
					return current;
				}
				if (!current.has_parent_path() || current.parent_path() == current) {
					break;
				}
				current = current.parent_path();
			}
			return {};
		}

		size_t originalItemsSize_ = 0;
		std::array<std::optional<ItemType>, std::size(kRegisteredIds)> originalItems_;
		std::string previousConfigFile_;
		std::filesystem::path previousPath_;
	};

} // namespace test::properties::items
