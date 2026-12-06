/**
 * Canary - A free and open-source MMORPG server emulator
 * Copyright (©) 2019–present OpenTibiaBR <opentibiabr@outlook.com>
 * Repository: https://github.com/opentibiabr/canary
 * License: https://github.com/opentibiabr/canary/blob/main/LICENSE
 * Contributors: https://github.com/opentibiabr/canary/graphs/contributors
 * Website: https://docs.opentibiabr.com/
 */

// Property tests for the combat chance primitives every item/spell/charm
// proc depends on.
//
// Families covered here:
//   F-combat-rng-bias — probability rolls must be uniform over the full
//     stated range: degenerate ranges are exact, results never leave
//     [min, max] (including swapped arguments), and both endpoints of the
//     charm/loot proc range [0, 10000] are reachable (11301bf12, 714fd2ff7,
//     61464f9d9).
//   F-bounds-index-off-by-one — the item conversion table from CombatType_t
//     to ability-array index must be total, identity and in-domain for every
//     combat type; a wrong mapping sent elemental damage to the wrong
//     element slot or indexed past the arrays (ee946aa9a, 10b19dfce).

#ifndef USE_PRECOMPILED_HEADERS
	#include <magic_enum/magic_enum.hpp>
	#include <cmath>
	#include <random>
#endif

#include <gtest/gtest.h>

#include "creatures/creatures_definitions.hpp"
#include "items/weapons/weapons.hpp"
#include "utils/tools.hpp"

namespace {

	class CombatChancePropertyTest : public testing::Test { };

	// F-combat-rng-bias
	// uniform_random over [a, b]: exact for degenerate ranges, inside
	// [min(a,b), max(a,b)] for every pair (including swapped and extreme
	// ones), and over many rolls it reaches both endpoints of the proc range
	// with a mean consistent with uniformity.
	TEST_F(CombatChancePropertyTest, UniformRandomStaysInBoundsAndReachesBothEndpoints) {
		// Degenerate ranges are exact — chance 0% and 100% are these calls.
		for (const int32_t fixed : { std::numeric_limits<int32_t>::min(), int32_t { -1 }, int32_t { 0 }, int32_t { 1 }, int32_t { 10000 }, std::numeric_limits<int32_t>::max() }) {
			EXPECT_EQ(fixed, uniform_random(fixed, fixed)) << "degenerate range not exact";
		}

		// Bounds: every roll stays inside the stated range, whatever the
		// argument order or magnitude.
		std::mt19937 rng(20260413);
		for (int trial = 0; trial < 2000; ++trial) {
			const int32_t a = static_cast<int32_t>(rng());
			int32_t b = static_cast<int32_t>(rng());
			if (trial % 5 == 0) {
				b = a; // degenerate inside the grid too
			}
			const int32_t roll = uniform_random(a, b);
			EXPECT_LE(std::min(a, b), roll) << "roll below stated minimum (trial=" << trial << ")";
			EXPECT_GE(std::max(a, b), roll) << "roll above stated maximum (trial=" << trial << ")";
		}
		{
			// The charm proc call shape with swapped arguments.
			const int32_t roll = uniform_random(10000, 0);
			EXPECT_LE(0, roll);
			EXPECT_GE(10000, roll);
		}

		// Coverage and uniformity of the engine proc range [0, 10000].
		constexpr int32_t kRolls = 200000;
		bool sawMin = false;
		bool sawMax = false;
		int64_t total = 0;
		int64_t lowHalf = 0;
		for (int32_t i = 0; i < kRolls; ++i) {
			const int32_t roll = uniform_random(0, 10000);
			ASSERT_LE(0, roll);
			ASSERT_GE(10000, roll);
			sawMin = sawMin || roll == 0;
			sawMax = sawMax || roll == 10000;
			total += roll;
			lowHalf += roll <= 5000 ? 1 : 0;
		}
		EXPECT_TRUE(sawMin) << "endpoint 0 never reached in " << kRolls << " rolls: range is biased";
		EXPECT_TRUE(sawMax) << "endpoint 10000 never reached in " << kRolls << " rolls: range is exclusive at the top";

		// Statistical sanity with a tolerance a uniform generator passes with
		// overwhelming probability and any bias fails (5 sigma).
		constexpr double expectedMean = 5000.0;
		constexpr double meanSigma = std::sqrt((10000.0 * 10000.0 / 12.0) / static_cast<double>(kRolls));
		EXPECT_NEAR(expectedMean, static_cast<double>(total) / kRolls, 5.0 * meanSigma) << "proc roll mean is biased";
		const double lowP = 5001.0 / 10001.0;
		const double lowSigma = std::sqrt(lowP * (1.0 - lowP) / static_cast<double>(kRolls));
		EXPECT_NEAR(lowP, static_cast<double>(lowHalf) / kRolls, 5.0 * lowSigma) << "proc roll distribution is skewed";
	}

	// F-bounds-index-off-by-one
	// combatTypeToIndex drives every abilities array access on items and
	// creatures: for every in-domain combat type it must return the type's
	// own index, strictly below COMBAT_COUNT. A mapping that answers
	// COMBAT_NONE (255) for a real type both shifts elements between slots
	// and indexes outside the arrays.
	TEST_F(CombatChancePropertyTest, CombatTypeToIndexMapsEveryCombatTypeToItsOwnSlot) {
		for (int underlying = 0; underlying < static_cast<int>(COMBAT_COUNT); ++underlying) {
			const auto combatType = static_cast<CombatType_t>(underlying);
			SCOPED_TRACE(testing::Message() << "combatType=" << underlying);

			const auto mapped = combatTypeToIndex(combatType);
			const auto expected = magic_enum::enum_index(combatType);
			ASSERT_TRUE(expected.has_value()) << "enum index missing for in-domain combat type " << underlying;

			EXPECT_EQ(expected.value(), mapped) << "combat type " << underlying << " mapped to another slot";
			EXPECT_LT(mapped, static_cast<size_t>(COMBAT_COUNT)) << "mapped index outside the abilities arrays";
		}
	}

	// F-combat-formula-range
	// The weapon damage ceiling is a pure function of (level, skill, attack,
	// factor): zero attack must yield exactly zero melee damage (the atk-0
	// crash class), the ceiling must never be negative, and it must be
	// monotone in every argument — a weapon can never get weaker by getting
	// better.
	TEST_F(CombatChancePropertyTest, MaxWeaponDamageIsZeroOnZeroAttackAndMonotoneInEveryArgument) {
		EXPECT_EQ(0, Weapons::getMaxWeaponDamage(10, 50, 0, 1.0f, true)) << "melee attack 0 must not produce damage";
		EXPECT_EQ(0, Weapons::getMaxWeaponDamage(0, 0, 0, 1.0f, true));
		EXPECT_EQ(0, Weapons::getMaxWeaponDamage(10, 50, -5, 1.0f, true)) << "negative attack must not produce damage";

		std::mt19937 rng(20260415);
		for (int trial = 0; trial < 500; ++trial) {
			const auto level = 1 + rng() % 2000;
			const auto skill = static_cast<int32_t>(rng() % 200);
			const auto attack = 1 + static_cast<int32_t>(rng() % 100);
			const float factor = 0.5f + static_cast<float>(rng() % 100) / 100.0f;

			const auto base = Weapons::getMaxWeaponDamage(level, skill, attack, factor, true);
			EXPECT_GE(base, 0) << "negative damage ceiling (trial=" << trial << ")";

			EXPECT_GE(Weapons::getMaxWeaponDamage(level + 1, skill, attack, factor, true), base)
				<< "ceiling dropped when level rose (trial=" << trial << ")";
			EXPECT_GE(Weapons::getMaxWeaponDamage(level, skill + 1, attack, factor, true), base)
				<< "ceiling dropped when skill rose (trial=" << trial << ")";
			EXPECT_GE(Weapons::getMaxWeaponDamage(level, skill, attack + 1, factor, true), base)
				<< "ceiling dropped when attack rose (trial=" << trial << ")";
		}
	}

} // namespace
