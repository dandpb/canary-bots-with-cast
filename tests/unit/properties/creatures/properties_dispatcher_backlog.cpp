/**
 * Canary - A free and open-source MMORPG server emulator
 * Copyright (c) 2019-present OpenTibiaBR <opentibiabr@outlook.com>
 * Repository: https://github.com/opentibiabr/canary
 * License: https://github.com/opentibiabr/canary/blob/main/LICENSE
 */

// F-dispatcher-backlog-warning: a warning fires only for sustained
// player-visible backlog — online players present, queue non-empty and the
// oldest ready age at/above the threshold for BACKLOG_WINDOWS_TO_WARN
// consecutive windows, then rate-limited by the repeat interval. Any recovery
// or idle window resets the streak. Pure state machine over queue snapshots.

#include "game/scheduling/dispatcher_policy.hpp"

#ifndef USE_PRECOMPILED_HEADERS
	#include <chrono>
	#include <cstdint>
	#include <random>
	#include <string>
	#include <string_view>
	#include <vector>
#endif

namespace {
	using Clock = DispatcherBacklogWarningPolicy::Clock;
	using TimePoint = Clock::time_point;
	using Micros = std::chrono::microseconds;

	constexpr TimePoint baseTime(int64_t minutes) {
		return TimePoint(std::chrono::duration_cast<Clock::duration>(std::chrono::minutes(minutes)));
	}

	DispatcherQueueSnapshot snapshot(size_t queued, Micros oldestReadyAge) {
		DispatcherQueueSnapshot snap;
		snap.queued = queued;
		snap.oldestReadyAge = oldestReadyAge;
		snap.oldestContext = queued > 0 ? "task" : std::string_view {};
		return snap;
	}

	template <typename T>
	T pick(std::mt19937 &rng, const std::vector<T> &pool) {
		return pool[std::uniform_int_distribution<size_t>(0, pool.size() - 1)(rng)];
	}
} // namespace

// For any generated sequence of (online, backlog) windows, a warning only
// appears after at least BACKLOG_WINDOWS_TO_WARN consecutive qualifying
// windows, repeats at most once per repeat interval, and never appears on a
// non-qualifying window.
TEST(DispatcherBacklogProperty, WarningOnlyAfterSustainedQualifyingWindowsAndRateLimited) {
	constexpr Micros threshold = std::chrono::milliseconds(500);
	constexpr std::chrono::milliseconds repeat = std::chrono::seconds(30);
	constexpr uint8_t windowsToWarn = 4;

	for (unsigned seed = 1; seed <= 20; ++seed) {
		SCOPED_TRACE("seed = " + std::to_string(seed));
		std::mt19937 rng(seed * 911u);

		DispatcherBacklogWarningPolicy policy;
		TimePoint now = baseTime(0);
		int64_t lastWarningSecond = -1;
		uint8_t qualifyingStreak = 0;

		// Ten-second windows keep back-to-back windows inside the 30 s repeat
		// interval, so a missing rate limit is observable.
		constexpr int64_t windowSeconds = 10;
		const auto windowCount = std::uniform_int_distribution<int>(10, 200)(rng);
		for (int window = 0; window < windowCount; ++window) {
			const bool online = std::uniform_int_distribution<int>(0, 9)(rng) != 0;
			const size_t queued = std::uniform_int_distribution<size_t>(0, 3)(rng);
			const auto oldest = std::uniform_int_distribution<int64_t>(0, 2'000'000)(rng);
			const bool qualifies = online && queued > 0 && Micros(oldest) >= threshold;

			const bool warned = policy.update(online, snapshot(queued, Micros(oldest)), now, threshold, repeat);

			qualifyingStreak = qualifies ? static_cast<uint8_t>(std::min<int>(qualifyingStreak + 1, windowsToWarn)) : 0;

			EXPECT_FALSE(warned && !qualifies) << "warning on a non-qualifying window at " << window;

			const auto elapsedSeconds = std::chrono::duration_cast<std::chrono::seconds>(now.time_since_epoch()).count();
			if (warned) {
				ASSERT_GE(qualifyingStreak, windowsToWarn) << "early warning after " << static_cast<int>(qualifyingStreak) << " windows at " << window;
				if (lastWarningSecond >= 0) {
					const auto repeatSeconds = std::chrono::duration_cast<std::chrono::seconds>(repeat).count();
					EXPECT_GE(elapsedSeconds - lastWarningSecond, repeatSeconds)
						<< "warning repeated inside the rate limit at " << window;
				}
				lastWarningSecond = elapsedSeconds;
			}

			now += std::chrono::duration_cast<Clock::duration>(std::chrono::seconds(windowSeconds));
		}
	}
}

// Boundaries: zero and sub-1µs thresholds are floored to a positive value
// (never divide/skip), an empty queue never qualifies, the exact threshold
// qualifies (>=), and a single qualifying window below the streak warns
// nothing.
TEST(DispatcherBacklogProperty, BoundaryWindowsNeverWarnEarlyOrWithoutBacklog) {
	DispatcherBacklogWarningPolicy policy;
	const TimePoint start = baseTime(0);

	// No online players: never warns even under a huge backlog.
	for (int i = 0; i < 10; ++i) {
		EXPECT_FALSE(policy.update(false, snapshot(5, std::chrono::hours(1)), start + std::chrono::duration_cast<Clock::duration>(std::chrono::minutes(i)), std::chrono::microseconds(1), std::chrono::seconds(30)));
	}

	// Empty queue: never warns.
	for (int i = 0; i < 10; ++i) {
		EXPECT_FALSE(policy.update(true, snapshot(0, std::chrono::hours(1)), start + std::chrono::duration_cast<Clock::duration>(std::chrono::minutes(i)), std::chrono::microseconds(1), std::chrono::seconds(30)));
	}

	// Sustained backlog at exactly the threshold: first warning at window 4.
	DispatcherBacklogWarningPolicy exactPolicy;
	for (int i = 0; i < 3; ++i) {
		EXPECT_FALSE(exactPolicy.update(true, snapshot(1, std::chrono::milliseconds(500)), start + std::chrono::duration_cast<Clock::duration>(std::chrono::minutes(i)), std::chrono::milliseconds(500), std::chrono::seconds(30)));
	}
	EXPECT_TRUE(exactPolicy.update(true, snapshot(1, std::chrono::milliseconds(500)), start + std::chrono::duration_cast<Clock::duration>(std::chrono::minutes(3)), std::chrono::milliseconds(500), std::chrono::seconds(30)));

	// Below the threshold by one microsecond: never qualifies.
	DispatcherBacklogWarningPolicy belowPolicy;
	for (int i = 0; i < 10; ++i) {
		EXPECT_FALSE(belowPolicy.update(true, snapshot(1, std::chrono::milliseconds(500) - std::chrono::microseconds(1)), start + std::chrono::duration_cast<Clock::duration>(std::chrono::minutes(i)), std::chrono::milliseconds(500), std::chrono::seconds(30)));
	}

	// Recovery resets the streak: 3 windows, one recovered window, 3 more —
	// still no warning until a fourth consecutive window arrives.
	DispatcherBacklogWarningPolicy resetPolicy;
	for (int i = 0; i < 3; ++i) {
		EXPECT_FALSE(resetPolicy.update(true, snapshot(1, std::chrono::milliseconds(600)), start + std::chrono::duration_cast<Clock::duration>(std::chrono::minutes(i)), std::chrono::milliseconds(500), std::chrono::seconds(30)));
	}
	EXPECT_FALSE(resetPolicy.update(false, snapshot(1, std::chrono::milliseconds(600)), start + std::chrono::duration_cast<Clock::duration>(std::chrono::minutes(3)), std::chrono::milliseconds(500), std::chrono::seconds(30)));
	for (int i = 4; i < 7; ++i) {
		EXPECT_FALSE(resetPolicy.update(true, snapshot(1, std::chrono::milliseconds(600)), start + std::chrono::duration_cast<Clock::duration>(std::chrono::minutes(i)), std::chrono::milliseconds(500), std::chrono::seconds(30)));
	}
	EXPECT_TRUE(resetPolicy.update(true, snapshot(1, std::chrono::milliseconds(600)), start + std::chrono::duration_cast<Clock::duration>(std::chrono::minutes(7)), std::chrono::milliseconds(500), std::chrono::seconds(30)));
}
