/**
 * Canary - A free and open-source MMORPG server emulator
 * Copyright (©) 2019–present OpenTibiaBR <opentibiabr@outlook.com>
 * Repository: https://github.com/opentibiabr/canary
 * License: https://github.com/opentibiabr/canary/blob/main/LICENSE
 * Contributors: https://github.com/opentibiabr/canary/graphs/contributors
 * Website: https://docs.opentibiabr.com/
 */

#pragma once

#include <cstdint>

// In-process fences for player persistence. The transaction owner keeps its
// durable receipt and passes the same operation through every retry and reload.
namespace PendingSettlements {
	using Operation = uint64_t;

	[[nodiscard]] Operation newOperation();
	[[nodiscard]] bool has(uint32_t guid);
	void hold(uint32_t guid, Operation operation);
	void release(uint32_t guid, Operation operation);

	inline constexpr auto loginMessage = "A financial transaction is being verified. Please try again later.";
}
