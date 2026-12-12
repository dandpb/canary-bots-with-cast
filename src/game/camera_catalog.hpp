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
#include <filesystem>
#include <vector>

namespace CameraCatalog {
	struct Snapshot {
		int64_t generatedAt = 0;
		bool allowPlayerCast = false;
		std::vector<uint32_t> bots;
		std::vector<uint32_t> cast;
		std::vector<uint32_t> livestream;
	};

	// Dispatcher only. No player, engine or session handle escapes the capture.
	[[nodiscard]] Snapshot capture();
	// Single writer on the dedicated volume. Never called on the dispatcher.
	[[nodiscard]] bool publish(const Snapshot &snapshot, const std::filesystem::path &path);
	void start();
}
