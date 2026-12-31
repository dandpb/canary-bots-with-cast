#include <gtest/gtest.h>
#include "creatures/players/bot/bot_brain_travel_catalog.hpp"

#ifndef USE_PRECOMPILED_HEADERS
	#include <cstdint>
	#include <string>
	#include <vector>
#endif

namespace {
	struct Script {
		uint32_t townId = 22;
		uint32_t levelMin = 500;
		uint32_t levelMax = 750;
		uint32_t vocationMask = 15;
		bool enabled = true;
		bool isQuest = false;
		std::string scriptCategory = "hunt";
		std::vector<int> patrolWaypoints { 1 };
	};

	constexpr uint32_t knight = 8;
	constexpr uint32_t issavi = 22;

	TEST(BotBrainTravelCatalog, IssaviHasNoHuntForMidLevelKnights) {
		const std::vector<Script> scripts { { issavi, 500, 9999 }, { issavi, 500, 750 }, { 12, 150, 200, knight } };
		for (auto level : { 168U, 177U, 499U }) {
			EXPECT_FALSE(botbrain::hasCompatibleHunt(scripts, issavi, level, knight));
		}
		EXPECT_TRUE(botbrain::hasCompatibleHunt(scripts, issavi, 500, knight));
		EXPECT_TRUE(botbrain::hasCompatibleHunt(scripts, issavi, 751, knight));
		EXPECT_FALSE(botbrain::hasCompatibleHunt(scripts, 12, 177, 1));
		EXPECT_TRUE(botbrain::hasCompatibleHunt(scripts, 12, 200, knight));
		EXPECT_FALSE(botbrain::hasCompatibleHunt(scripts, 12, 201, knight));
	}

	TEST(BotBrainTravelCatalog, OnlyPlayableHuntsCountTowardsLocalCompatibility) {
		Script bounded { 12, 150, 200, knight };
		EXPECT_TRUE(botbrain::compatibleHunt(bounded, 150, 200, knight));
		EXPECT_FALSE(botbrain::compatibleHunt(bounded, 149, 200, knight));
		EXPECT_FALSE(botbrain::compatibleHunt(bounded, 150, 201, knight));
		Script script { issavi, 0, 0, 0 };
		EXPECT_TRUE(botbrain::compatibleHunt(script, 168, 177, knight));
		script.enabled = false;
		EXPECT_FALSE(botbrain::compatibleHunt(script, 168, 177, knight));
		script.enabled = true;
		script.isQuest = true;
		EXPECT_FALSE(botbrain::compatibleHunt(script, 168, 177, knight));
		script.isQuest = false;
		script.scriptCategory = "traveling";
		EXPECT_FALSE(botbrain::compatibleHunt(script, 168, 177, knight));
		script.scriptCategory = "hunt";
		script.patrolWaypoints.clear();
		EXPECT_FALSE(botbrain::compatibleHunt(script, 168, 177, knight));
	}

	TEST(BotBrainTravelCatalog, MissingOriginOrPlayerFactsNeverEnableTravel) {
		const std::vector<Script> scripts { { 12, 0, 0, 0 } };
		auto allow = [](const auto &) { return true; };
		EXPECT_TRUE(botbrain::huntDestinations(scripts, 0, 177, knight, allow, allow).empty());
		EXPECT_TRUE(botbrain::huntDestinations(scripts, issavi, 0, knight, allow, allow).empty());
		EXPECT_TRUE(botbrain::huntDestinations(scripts, issavi, 177, 0, allow, allow).empty());
	}

	TEST(BotBrainTravelCatalog, CompatibleButBusyLocalRouteDoesNotTriggerTravel) {
		const std::vector<Script> scripts { { 12, 150, 200, knight }, { issavi, 500, 750 }, { issavi, 150, 200, knight } };
		int probes = 0;
		auto destinations = botbrain::huntDestinations(scripts, issavi, 177, knight,
			[&](uint32_t) { ++probes; return true; },
			[&](const Script &script) { ++probes; return script.townId != issavi; });
		EXPECT_TRUE(destinations.empty());
		EXPECT_EQ(probes, 0);
	}

	TEST(BotBrainTravelCatalog, RanksDistinctReachableTownsAndChecksEachTransportOnce) {
		const std::vector<Script> scripts {
			{ 17, 50, 450 }, { 12, 150, 200, knight }, { 12, 50, 200, knight },
			{ 11, 150, 200 }, { 11, 50, 200 }, { 8, 150, 200 }, { 9, 150, 200 },
			{ issavi, 500, 750 }, { 10, 1, 20 }, { 15, 1, 200, 4 },
		};
		int boatChecks = 0;
		int routeChecks = 0;
		auto destinations = botbrain::huntDestinations(scripts, issavi, 177, knight,
			[&](uint32_t town) { ++boatChecks; return town != 11; },
			[&](const Script &script) { ++routeChecks; return script.townId != 9; });
		EXPECT_EQ(boatChecks, 5);
		EXPECT_EQ(routeChecks, 5);
		ASSERT_EQ(destinations.size(), 3U);
		EXPECT_EQ(destinations[0].townId, 12U);
		EXPECT_EQ(destinations[0].huntOptions, 2U);
		EXPECT_EQ(destinations[1].townId, 8U);
		EXPECT_EQ(destinations[2].townId, 17U);
		EXPECT_EQ(destinations[2].huntOptions, 1U);
	}
} // namespace
