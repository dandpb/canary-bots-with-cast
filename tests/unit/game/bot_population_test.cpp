#include <gtest/gtest.h>
#include <map>
#include "game/bot_population.hpp"

namespace {
	struct PopulationRoster {
		size_t registered, active, hibernated;

		size_t countTotalBots() const { return registered; }
		size_t countActiveBots() const { return active; }
		size_t getHibernatedBotCount() const { return hibernated; }
	};

	struct PopulationPlayer {
		bool isBot;
		unsigned realViewers;
		bool schedulingViewer;

		bool isBotPlayer() const { return isBot; }
		unsigned getRealCastViewerCount() const { return realViewers; }
		bool countsAsSchedulingViewer() const { return schedulingViewer; }
	};

	using PopulationWorld = std::map<unsigned, const PopulationPlayer *>;
}

TEST(BotPopulation, AllFiveHundredHibernatedWithNoAnchors) {
	const auto census = captureBotPopulation(PopulationRoster { 500, 500, 500 }, PopulationWorld {});
	EXPECT_EQ(census.registered, 500u);
	EXPECT_EQ(census.active, 500u);
	EXPECT_EQ(census.hibernated, 500u);
	EXPECT_EQ(census.awake(), 0u);
	EXPECT_EQ(census.materialized, 0u);
	EXPECT_EQ(census.humans, 0u);
	EXPECT_EQ(census.anchors, 0u);
}

TEST(BotPopulation, DeathPauseAndInactiveRegistrationKeepDistinctCounts) {
	// One sleeping, one active in death pause, two registered but inactive.
	const auto census = captureBotPopulation(PopulationRoster { 4, 2, 1 }, PopulationWorld {});
	EXPECT_EQ(census.registered, 4u);
	EXPECT_EQ(census.active, 2u);
	EXPECT_EQ(census.awake(), 1u);
	EXPECT_EQ(census.materialized, 0u);
}

TEST(BotPopulation, TwoViewersOnOneBotCountAsOneAnchorAndNoHumans) {
	const PopulationPlayer watched { true, 2, true };
	const auto census = captureBotPopulation(PopulationRoster { 1, 1, 0 }, PopulationWorld { { 1, &watched } });
	EXPECT_EQ(census.materialized, 1u);
	EXPECT_EQ(census.humans, 0u);
	EXPECT_EQ(census.watchedBots, 1u);
	EXPECT_EQ(census.viewers, 2u);
	EXPECT_EQ(census.anchors, 1u);
}

TEST(BotPopulation, SyntheticObservationOnlyAddsAnAnchorAndHumanCastsHaveViewers) {
	const PopulationPlayer synthetic { true, 0, true };
	const PopulationPlayer ordinaryBot { true, 0, false };
	const PopulationPlayer human { false, 1, true };
	const auto census = captureBotPopulation(PopulationRoster { 2, 1, 0 },
		PopulationWorld { { 1, &synthetic }, { 2, &ordinaryBot }, { 3, &human } });
	EXPECT_EQ(census.awake(), 1u);
	EXPECT_EQ(census.materialized, 2u);
	EXPECT_EQ(census.humans, 1u);
	EXPECT_EQ(census.watchedBots, 0u);
	EXPECT_EQ(census.viewers, 1u);
	EXPECT_EQ(census.anchors, 2u);
}
