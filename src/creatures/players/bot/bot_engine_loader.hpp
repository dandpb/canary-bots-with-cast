/**
 * Canary - A free and open-source MMORPG server emulator
 * Copyright (C) 2019-present OpenTibiaBR <opentibiabr@outlook.com>
 * Repository: https://github.com/opentibiabr/canary
 * License: https://github.com/opentibiabr/canary/blob/main/LICENSE
 */

#pragma once

#include "creatures/players/bot/bot_engine_interface.hpp"

#include <filesystem>
#include <memory>

class BotEngineLoader {
public:
	static BotEngineLoader& getInstance();

	// Load the engine for the first time.
	//
	// Linux: dlopen()s the shared library at soPath.
	// Windows: the engine is STATICALLY linked into canary.exe (see the long note in
	//          src/creatures/CMakeLists.txt), so soPath is ignored and the extern "C"
	//          factory is called directly. Never fails for a missing file.
	bool load(const std::string& soPath = "./libbot_engine.so");
	bool initialize(bool inheritDanger = false);

	// True only where the engine can be swapped without restarting the server, i.e.
	// where it is a real shared library. Callers must consult this BEFORE treating a
	// false from reload() as an error -- on Windows reload is unsupported, not broken.
	static constexpr bool supportsHotReload() {
#ifdef _WIN32
		return false;
#else
		return true;
#endif
	}

	// Prepare a distinct module first, then hand off the roster on the dispatcher.
	// Any failure before the ownership swap preserves the active engine.
	bool reload();

	// Snapshot and verify the ABI marker before loading any module code.
	bool checkLibrary(std::string& detail);

	void discardLibraryCheck() {
		dropPreflightCopy();
	}

	// Why the last load()/reload() failed or was refused (empty after a success).
	const std::string& lastError() const {
		return lastError_;
	}

	// Prepare owns the validated, initialized module until the matching ticket commits or cancels.
	bool prepareReload();
	bool commitReload(uint64_t ticket);
	void cancelReload(uint64_t ticket);
	uint64_t preparedTicket() const {
		return preparedTicket_;
	}
	const std::string& phase() const {
		return phase_;
	}
	IBotEngine* tryGetEngine() const;

	// Get the active engine instance (asserts loaded)
	IBotEngine& getEngine();

	// Check if .so is loaded and engine is valid
	bool isLoaded() const;

	// Clean shutdown
	void unload();

	BotEngineLoader(const BotEngineLoader&) = delete;
	BotEngineLoader& operator=(const BotEngineLoader&) = delete;

private:
	friend struct std::default_delete<BotEngineLoader>;
	BotEngineLoader() = default;
	~BotEngineLoader();

	bool verifyLibraryFile(const std::string& path, std::string& detail) const;
	bool openVerified(const std::string& soPath); // dlopen + factories; marker already checked
	// #114: copy soPath_ to a fresh unique temp path (fresh inode for dlopen). On failure no
	// partial file is left behind and detail says why.
	bool stageCopy(std::string& outPath, std::string& detail) const;
	void dropPreflightCopy();
	void removeStaleTempCopies() const; // leftovers of a crash, at startup

	void* soHandle_ = nullptr;
	IBotEngine* engine_ = nullptr;
	std::string soPath_;
	std::string loadedCopyPath_; // temp copy path used during hot-reload (unique inode)
	std::string lastError_;
	std::string preflightCopyPath_;

	// Factory function types exported by the .so
	using CreateFunc = IBotEngine* (*)();
	using DestroyFunc = void (*)(IBotEngine*);

	CreateFunc createFunc_ = nullptr;
	DestroyFunc destroyFunc_ = nullptr;

	// Ticket/phase state for the prepare/commit/cancel API (our fork).
	std::string phase_ = "idle";
	uint64_t preparedTicket_ = 0;
	uint64_t nextTicket_ = 0;
	std::unique_ptr<BotEngineLoader> candidate_;
	// One-shot guard: loadHuntData() runs exactly once per engine instance. reload()
	// initializes the fresh engine before restoring the captured roster, so the
	// initialize() call in commitReload() afterwards must be a no-op rather than a
	// second CSV reload (which would null every restored bot's currentPOI).
	bool engineInitialized_ = false;
};
