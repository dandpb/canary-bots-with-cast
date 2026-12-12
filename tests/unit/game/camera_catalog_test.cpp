#include "game/camera_catalog.hpp"

#include <gtest/gtest.h>
#include <nlohmann/json.hpp>

#include <fstream>
#include <random>

namespace {
	class CameraPublication : public testing::Test {
	protected:
		const std::filesystem::path directory = std::filesystem::temp_directory_path() / ("canary-catalog-" + std::to_string(std::random_device{}()));
		const std::filesystem::path target = directory / "cameras.json";
		const std::filesystem::path staging = directory / "cameras.json.tmp";
		bool owned = false;

		void SetUp() override {
			owned = std::filesystem::create_directory(directory);
			ASSERT_TRUE(owned);
		}

		void TearDown() override {
			if (owned) {
				std::filesystem::remove(staging);
				std::filesystem::remove(target);
				std::filesystem::remove(directory);
			}
		}

		nlohmann::json read() const {
			std::ifstream stream(target);
			return nlohmann::json::parse(stream);
		}
	};
}

TEST_F(CameraPublication, ReplacesWholeGenerationWithoutExposingCharacterOrSessionData) {
	ASSERT_TRUE(CameraCatalog::publish({ 100, true, { 65001, 65002 }, { 44 }, { 44, 45 } }, target));
	const auto first = nlohmann::json::parse(R"({"version":1,"generated_at":100,"allowPlayerCast":true,"bots":[65001,65002],"cast":[44],"livestream":[44,45]})");
	EXPECT_EQ(read(), first);
	ASSERT_TRUE(CameraCatalog::publish({ 102, false, {}, {}, {} }, target));
	const auto second = nlohmann::json::parse(R"({"version":1,"generated_at":102,"allowPlayerCast":false,"bots":[],"cast":[],"livestream":[]})");
	EXPECT_EQ(read(), second);
	EXPECT_FALSE(std::filesystem::exists(staging));
}

TEST_F(CameraPublication, FailedWriteDoesNotRefreshOrTruncatePreviousGeneration) {
	ASSERT_TRUE(CameraCatalog::publish({ 100, false, { 65001 }, {}, {} }, target));
	const auto first = read();
	ASSERT_TRUE(std::filesystem::create_directory(staging));
	EXPECT_FALSE(CameraCatalog::publish({ 102, true, {}, { 44 }, {} }, target));
	EXPECT_EQ(read(), first);
}
