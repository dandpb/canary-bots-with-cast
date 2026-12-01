/**
 * Canary - A free and open-source MMORPG server emulator
 * Copyright (©) 2019–present OpenTibiaBR <opentibiabr@outlook.com>
 * Repository: https://github.com/opentibiabr/canary
 * License: https://github.com/opentibiabr/canary/blob/main/LICENSE
 * Contributors: https://github.com/opentibiabr/canary/graphs/contributors
 * Website: https://docs.opentibiabr.com/
 */

#pragma once

#include <cstddef>

struct BotPopulationCensus {
	std::size_t registered = 0;
	std::size_t active = 0;
	std::size_t hibernated = 0;
	std::size_t materialized = 0;
	std::size_t humans = 0;
	std::size_t watchedBots = 0;
	std::size_t viewers = 0;
	std::size_t anchors = 0;

	std::size_t awake() const {
		return active - hibernated;
	}
};

// Called on the dispatcher. Hibernation flags describe the engine roster, while
// the game player registry describes physical presence, even during death or load.
inline BotPopulationCensus captureBotPopulation(const auto &engine, const auto &players) {
	BotPopulationCensus census;
	census.registered = engine.countTotalBots();
	census.active = engine.countActiveBots();
	census.hibernated = engine.getHibernatedBotCount();
	for (const auto &[id, player] : players) {
		if (!player) {
			continue;
		}
		const auto realViewers = player->getRealCastViewerCount();
		census.viewers += realViewers;
		if (player->isBotPlayer()) {
			++census.materialized;
			if (realViewers > 0) {
				++census.watchedBots;
			}
		} else {
			++census.humans;
		}
		// A sampled real session already establishes an anchor. The scheduling
		// predicate also covers humans and synthetic-only performance cameras.
		if (realViewers > 0 || player->countsAsSchedulingViewer()) {
			++census.anchors;
		}
	}
	return census;
}
