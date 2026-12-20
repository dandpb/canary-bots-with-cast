/**
 * Canary - A free and open-source MMORPG server emulator
 * Copyright (©) 2019–present OpenTibiaBR <opentibiabr@outlook.com>
 * Repository: https://github.com/opentibiabr/canary
 * License: https://github.com/opentibiabr/canary/blob/main/LICENSE
 * Contributors: https://github.com/opentibiabr/canary/graphs/contributors
 * Website: https://docs.opentibiabr.com/
 */

#include "config/configmanager.hpp"
#include "lib/di/container.hpp"
#include "lib/logging/in_memory_logger.hpp"

#ifndef USE_PRECOMPILED_HEADERS
	#include <gtest/gtest.h>

	#include <filesystem>
	#include <fstream>
	#include <memory>
	#include <random>
	#include <string>
#endif

namespace di = boost::di;

namespace {
	// reload() must say which file changes it applied and which it had to keep from
	// boot: load() never re-reads its boot-only block, so a reload would otherwise
	// return success while silently keeping old startup values. Both records name the
	// keys by their config.lua identifier.
	class ConfigManagerReloadTest : public ::testing::Test {
	protected:
		void SetUp() override {
			previousContainer = DI::getTestContainer();
			injector = std::make_unique<di::extension::injector<>>();
			InMemoryLogger::install(*injector);
			DI::setTestContainer(injector.get());
			logger = &dynamic_cast<InMemoryLogger &>(g_logger());
			logger->reset();

			// A fresh container owns a fresh ConfigManager, so the load() below runs the
			// boot-only block no matter which tests ran before this one.
			tempDirectory = std::filesystem::temp_directory_path() / ("canary-config-reload-" + std::to_string(std::random_device{}()));
			ASSERT_TRUE(std::filesystem::create_directory(tempDirectory));
			configFilePath = tempDirectory / "config.lua";
			(void)g_configManager().setConfigFileLua(configFilePath.string());
			writeConfigFile("botPlayersOnline = 250\nbotNavJitterMask = 3\n");
			ASSERT_TRUE(g_configManager().load());
		}

		void TearDown() override {
			DI::setTestContainer(previousContainer);
			injector.reset();
			std::error_code ec;
			std::filesystem::remove_all(tempDirectory, ec);
		}

		void writeConfigFile(const std::string &content) const {
			std::ofstream configFile(configFilePath);
			ASSERT_TRUE(configFile.is_open());
			configFile << content;
			configFile.flush();
		}

		// The reload file changes both keys; only botNavJitterMask may follow it.
		static constexpr auto reloadWarning = "[ConfigManager::reload] - 1 config key(s) changed in the file but kept from boot (startup-only keys are not reloaded): botPlayersOnline";
		static constexpr auto reloadInfo = "[ConfigManager::reload] - 1 config key(s) reapplied from the file: botNavJitterMask";

		void checkSingleLoad() {
			const auto marker = tempDirectory / "runs";
			writeConfigFile("local f = assert(io.open([[" + marker.generic_string() + "]], 'a'))\nf:write('x')\nf:close()\nbotNavJitterMask = 3\n");
			logger->reset();
			ASSERT_TRUE(g_configManager().reload());
			EXPECT_EQ(1U, std::filesystem::file_size(marker));
			EXPECT_EQ(250, g_configManager().getNumber(BOT_PLAYERS_ONLINE));
			EXPECT_TRUE(logger->hasLogEntry("warning", std::string(reloadWarning)));
		}

		InMemoryLogger* logger = nullptr;

	private:
		di::extension::injector<>* previousContainer = nullptr;
		std::unique_ptr<di::extension::injector<>> injector;
		std::filesystem::path tempDirectory;
		std::filesystem::path configFilePath;
	};

	TEST_F(ConfigManagerReloadTest, BootOnlyKeyChangedInFileIsNamedAsKeptFromBootAndNotApplied) {
		const auto bootValue = g_configManager().getNumber(BOT_PLAYERS_ONLINE);
		ASSERT_EQ(250, bootValue);

		writeConfigFile("botPlayersOnline = 300\nbotNavJitterMask = 5\n");
		logger->reset();
		ASSERT_TRUE(g_configManager().reload());

		EXPECT_EQ(bootValue, g_configManager().getNumber(BOT_PLAYERS_ONLINE));
		EXPECT_TRUE(logger->hasLogEntry("warning", std::string(reloadWarning)));
	}

	TEST_F(ConfigManagerReloadTest, XMacroKeyChangedInFileIsReappliedAndRecorded) {
		ASSERT_EQ(3, g_configManager().getNumber(BOT_NAV_JITTER_MASK));

		writeConfigFile("botPlayersOnline = 300\nbotNavJitterMask = 5\n");
		logger->reset();
		ASSERT_TRUE(g_configManager().reload());

		EXPECT_EQ(5, g_configManager().getNumber(BOT_NAV_JITTER_MASK));
		EXPECT_TRUE(logger->hasLogEntry("info", std::string(reloadInfo)));
	}
	TEST_F(ConfigManagerReloadTest, RemovedStartupKeyIsReportedWithoutRunningLuaTwice) {
		checkSingleLoad();
	}
} // namespace
