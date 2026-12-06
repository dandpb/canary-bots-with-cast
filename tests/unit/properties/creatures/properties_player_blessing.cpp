/**
 * Canary - A free and open-source MMORPG server emulator
 * Copyright (c) 2019-present OpenTibiaBR <opentibiabr@outlook.com>
 * Repository: https://github.com/opentibiabr/canary
 * License: https://github.com/opentibiabr/canary/blob/main/LICENSE
 */

// F-blessing-client-count: death-loss blessing math counts all 8 blessings
// regardless of client/OS (the old 6-blessing branch double-penalized modern
// clients).
//
// F-blessing-formula: exp loss == experience × deathLossPercent with no extra
// scaling — loss is monotone non-increasing in the blessing count, reaches 0
// on the config path, and the level<24 clamp (0.40 → 0.50 reduction) applies
// exactly where documented.

#define private public
	#include "config/configmanager.hpp"
	#include "creatures/players/player.hpp"
#undef private

#include "creatures/players/vocations/vocation.hpp"

#ifndef USE_PRECOMPILED_HEADERS
	#include <algorithm>
	#include <cmath>
	#include <cstdint>
	#include <vector>
#endif

namespace {
	// The blessing scan is inclusive of blessing 8 by contract. Index 1 is the
	// PvP blessing, which never reduces experience loss, so seven blessings
	// protect experience and the properties below run from zero to seven.
	constexpr uint8_t kMinBlessing = 2;
	constexpr uint8_t kMaxBlessing = 8;
	constexpr int kProtectiveBlessings = kMaxBlessing - kMinBlessing + 1;

	void setBlessings(Player &player, int count) {
		for (int i = 0; i < 10; ++i) {
			player.blessings[static_cast<size_t>(i)] = 0;
		}
		for (int i = kMinBlessing; i <= kMaxBlessing && count > 0; ++i, --count) {
			player.addBlessing(static_cast<uint8_t>(i), 1);
		}
	}

	void setPlayerShape(Player &player, bool promoted) {
		player.vocation = std::make_shared<Vocation>(promoted ? 5 : 0);
		player.level = 30;
		player.levelPercent = 0;
		player.experience = 100000000ULL;
	}

	void seedWorldType() {
		g_configManager().m_configString[WORLD_TYPE] = "open";
	}
} // namespace

// On the configured-loss path the loss is exactly
// max(0, deathLosePercent - 3*promoted - blessings) / 100, for every blessing
// count from 0 through 7 — the count must cover all seven protective blessings.
TEST(PlayerBlessingProperty, ConfigPathLossIsExactAndCoversAllProtectiveBlessings) {
	seedWorldType();
	for (const auto configured : { 0, 5, 10, 25 }) {
		for (const bool promoted : { false, true }) {
			for (int blessings = 0; blessings <= kProtectiveBlessings; ++blessings) {
				Player player;
				setPlayerShape(player, promoted);
				setBlessings(player, blessings);
				g_configManager().m_configInteger[DEATH_LOSE_PERCENT] = configured;

				const auto loss = player.getLostPercent();
				const int expectedPercent = std::max(0, configured - (promoted ? 3 : 0) - blessings);
				EXPECT_NEAR(loss, expectedPercent / 100.0, 1e-12) << "config " << configured << " promoted " << promoted << " blessings " << blessings;
				EXPECT_GE(loss, 0.0);
				EXPECT_LE(loss, 0.25);
			}
		}
	}
}

// On the formula path (config == -1) a player at level >= 24 loses strictly
// less for every additional blessing, all seven of them, and promotion reduces
// the loss by exactly 30 percent of the remaining value.
TEST(PlayerBlessingProperty, FormulaPathLossDecreasesForEveryProtectiveBlessing) {
	seedWorldType();
	g_configManager().m_configInteger[DEATH_LOSE_PERCENT] = -1;

	for (const bool promoted : { false, true }) {
		std::vector<double> losses;
		for (int blessings = 0; blessings <= kProtectiveBlessings; ++blessings) {
			Player player;
			setPlayerShape(player, promoted);
			setBlessings(player, blessings);
			const auto loss = player.getLostPercent();
			ASSERT_GE(loss, 0.0) << "blessings " << blessings;
			ASSERT_TRUE(std::isfinite(loss)) << "blessings " << blessings;
			ASSERT_LE(loss, 0.05) << "blessings " << blessings;
			losses.push_back(loss);
		}

		for (size_t i = 1; i < losses.size(); ++i) {
			EXPECT_LT(losses[i], losses[i - 1]) << "blessing " << i << " did not reduce the loss further";
		}

		// Promotion subtracts exactly 30% from the reduction factor.
		Player plain;
		Player promotedPlayer;
		setPlayerShape(plain, false);
		setPlayerShape(promotedPlayer, true);
		setBlessings(plain, 0);
		setBlessings(promotedPlayer, 0);
		const auto base = plain.getLostPercent();
		const auto withPromotion = promotedPlayer.getLostPercent();
		EXPECT_NEAR(withPromotion, base * 0.70, 1e-12);
	}
}

// At level < 24 the base loss is 10 percent; the reduction clamp snaps any
// blessing reduction of 0.40 or more up to 0.50, so the loss is
// non-increasing across blessings and exactly 5 percent from the fifth
// blessing on.
TEST(PlayerBlessingProperty, LowLevelLossAppliesTheDocumentedClampExactly) {
	seedWorldType();
	g_configManager().m_configInteger[DEATH_LOSE_PERCENT] = -1;

	for (int blessings = 0; blessings <= kProtectiveBlessings; ++blessings) {
		Player player;
		setPlayerShape(player, false);
		setBlessings(player, blessings);
		player.level = 23;
		player.experience = 1000000ULL;

		const auto loss = player.getLostPercent();
		const double reduction = (blessings * 8) / 100.0;
		const double applied = reduction >= 0.40 ? 0.50 : reduction;
		EXPECT_NEAR(loss, 10 * (1 - applied) / 100.0, 1e-12) << "blessings " << blessings;
		EXPECT_GE(loss, 0.0);
	}
}
