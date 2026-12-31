/**
 * Canary - A free and open-source MMORPG server emulator
 * License: https://github.com/opentibiabr/canary/blob/main/LICENSE
 */

#pragma once

#ifndef USE_PRECOMPILED_HEADERS
	#include <algorithm>
	#include <cstdint>
	#include <map>
	#include <vector>
#endif

namespace botbrain {
	// Keep permanent eligibility separate from temporary reservations, blocked paths
	// and the explorer's current position. None of those changes the level range.
	template <typename Script>
	bool compatibleHunt(const Script &script, uint32_t minimumLevel, uint32_t maximumLevel, uint32_t vocationMask) {
		return script.enabled && !script.isQuest && script.scriptCategory == "hunt" && !script.patrolWaypoints.empty()
		    && (!script.levelMin || minimumLevel >= script.levelMin)
		    && (!script.levelMax || maximumLevel <= script.levelMax)
		    && (!script.vocationMask || (script.vocationMask & vocationMask));
	}

	template <typename Script>
	bool hasCompatibleHunt(const std::vector<Script> &scripts, uint32_t townId, uint32_t level, uint32_t vocationMask) {
		return std::any_of(scripts.begin(), scripts.end(), [&](const auto &script) {
			return script.townId == townId && compatibleHunt(script, level, level, vocationMask);
		});
	}

	struct HuntDestination {
		uint32_t townId;
		uint32_t huntOptions;
	};

	template <typename Script, typename CanTravelTo, typename CanHunt>
	std::vector<HuntDestination> huntDestinations(const std::vector<Script> &scripts, uint32_t originTownId, uint32_t level,
	                                              uint32_t vocationMask, CanTravelTo canTravelTo, CanHunt canHunt) {
		if (!originTownId || !level || !vocationMask || hasCompatibleHunt(scripts, originTownId, level, vocationMask)) {
			return {};
		}

		struct Town {
			bool reachable = false;
			uint32_t options = 0;
		};
		std::map<uint32_t, Town> towns;
		for (const auto &script : scripts) {
			if (!script.townId || script.townId == originTownId || !compatibleHunt(script, level, level, vocationMask)) {
				continue;
			}
			auto [it, inserted] = towns.try_emplace(script.townId);
			auto &town = it->second;
			if (inserted) {
				town.reachable = canTravelTo(script.townId);
			}
			if (town.reachable && canHunt(script)) {
				++town.options;
			}
		}

		std::vector<HuntDestination> destinations;
		for (const auto &[id, town] : towns) {
			if (town.options) {
				destinations.push_back({ id, town.options });
			}
		}
		std::sort(destinations.begin(), destinations.end(), [](const auto &a, const auto &b) {
			return a.huntOptions != b.huntOptions ? a.huntOptions > b.huntOptions : a.townId < b.townId;
		});
		return destinations;
	}
} // namespace botbrain
