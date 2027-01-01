#include <gtest/gtest.h>
#include "creatures/players/bot/bot_brain_protocol.hpp"

#ifndef USE_PRECOMPILED_HEADERS
	#include <fstream>
	#include <string>
	#include <vector>
#endif

TEST(BotBrainProtocol, AwakeRolloutKeepsAStableCohort) {
	size_t tenPercent = 0;
	size_t thirtyPercent = 0;
	for (uint32_t guid = 65001; guid <= 65500; ++guid) {
		const bool inTen = botbrain::inAwakeRollout(guid, 10);
		const bool inThirty = botbrain::inAwakeRollout(guid, 30);
		tenPercent += inTen;
		thirtyPercent += inThirty;
		EXPECT_FALSE(botbrain::inAwakeRollout(guid, 0));
		EXPECT_TRUE(botbrain::inAwakeRollout(guid, 100));
		if (inTen) {
			EXPECT_TRUE(inThirty);
		}
	}
	EXPECT_EQ(tenPercent, 50);
	EXPECT_EQ(thirtyPercent, 150);
}

TEST(BotBrainProtocol, RejectsAnActionAfterFloorOrPartyAuthorityChanges) {
	using nlohmann::json;
	json offered = { { "world", "a" }, { "lease", "l" }, { "objective_generation", 2 }, { "sequence", 10 }, { "captured_ms", 1000 }, { "bot", { { "id", 7 }, { "position", { 100, 100, 7 } }, { "alive", true } } }, { "party", { { "leader_id", 9 } } }, { "actions", { { { "id", "follow" }, { "action", "follow" }, { "ttl_ms", 500 } } } } };
	json intent = { { "version", 1 }, { "type", "intent" }, { "world", "a" }, { "lease", "l" }, { "action_id", "one" }, { "bot_id", 7 }, { "objective_generation", 2 }, { "observation_sequence", 10 }, { "candidate_id", "follow" }, { "expires_ms", 1500 } };
	EXPECT_EQ(botbrain::validate(intent, offered, offered, 1100), "");
	auto changed = offered;
	changed["bot"]["position"][2] = 8;
	EXPECT_EQ(botbrain::validate(intent, offered, changed, 1100), "floor_changed");
	changed = offered;
	changed["party"]["leader_id"] = 10;
	EXPECT_EQ(botbrain::validate(intent, offered, changed, 1100), "authority_changed");
	EXPECT_EQ(botbrain::validate(intent, offered, offered, 1501), "expired");
	changed = offered;
	changed["world"] = "new-engine";
	EXPECT_EQ(botbrain::validate(intent, offered, changed, 1100), "obsolete_generation");
	changed = offered;
	changed["actions"] = json::array();
	EXPECT_EQ(botbrain::validate(intent, offered, changed, 1100), "candidate_no_longer_eligible");
	changed = intent;
	changed["expires_ms"] = 1501;
	EXPECT_EQ(botbrain::validate(changed, offered, offered, 1100), "extended_deadline");
	changed = intent;
	changed["admin_command"] = "teleport";
	EXPECT_EQ(botbrain::validate(changed, offered, offered, 1100), "invalid_contract");
	changed = offered;
	changed["party"] = nullptr;
	EXPECT_EQ(botbrain::validate(intent, offered, changed, 1100), "invalid_contract");
}

TEST(BotBrainProtocol, AutonomousActionsNeedNoPartyButCannotCrossAuthorityChanges) {
	using nlohmann::json;
	json offered = { { "world", "a" }, { "lease", "l" }, { "objective_generation", 2 }, { "sequence", 10 }, { "captured_ms", 1000 }, { "autonomous", true }, { "bot", { { "id", 7 }, { "position", { 100, 100, 7 } }, { "alive", true } } }, { "party", nullptr }, { "actions", { { { "id", "resupply" }, { "action", "resupply" }, { "ttl_ms", 500 } } } } };
	json intent = { { "version", 1 }, { "type", "intent" }, { "world", "a" }, { "lease", "l" }, { "action_id", "solo" }, { "bot_id", 7 }, { "objective_generation", 2 }, { "observation_sequence", 10 }, { "candidate_id", "resupply" }, { "expires_ms", 1500 } };
	EXPECT_EQ(botbrain::validate(intent, offered, offered, 1100), "");
	auto ordinary = offered;
	ordinary["autonomous"] = false;
	EXPECT_NE(botbrain::validate(intent, ordinary, ordinary, 1100), "");
	auto grouped = offered;
	grouped["party"] = { { "leader_id", 9 } };
	EXPECT_NE(botbrain::validate(intent, offered, grouped, 1100), "");
}

TEST(BotBrainProtocol, PrudentHuntRequiresHealthyOnlineMembersOnTheSameFloor) {
	using nlohmann::json;
	json members = { { { "id", 9 }, { "health", 100 }, { "online", true }, { "position", { 100, 101, 7 } } } };
	EXPECT_TRUE(botbrain::partyReady(members, { 100, 100, 7 }));
	members[0]["health"] = 7; // observed 20/260 HP human leader
	EXPECT_FALSE(botbrain::partyReady(members, { 100, 100, 7 }));
	members[0]["health"] = 100;
	members[0]["position"][2] = 8;
	EXPECT_FALSE(botbrain::partyReady(members, { 100, 100, 7 }));
	members[0]["position"] = { 110, 100, 7 };
	EXPECT_FALSE(botbrain::partyReady(members, { 100, 100, 7 }));
	members[0]["position"] = { 100, 101, 7 };
	members[0]["online"] = false;
	EXPECT_FALSE(botbrain::partyReady(members, { 100, 100, 7 }));
}

TEST(BotBrainProtocol, ScriptedRetreatKeepsTheOriginalBudgetOnTheLastWalkHome) {
	// Port Hope completed the authored prefix after 403 s. The independent
	// home leg still belongs to that objective and uses the same start time.
	EXPECT_GT(botbrain::objectiveTimeoutMs("retreat", 31), 403175);
	EXPECT_EQ(botbrain::objectiveTimeoutMs("retreat", 31), 600000);
	EXPECT_EQ(botbrain::objectiveTimeoutMs("retreat", 0), 300000);
	EXPECT_EQ(botbrain::objectiveTimeoutMs("resupply", 31), 300000);
	EXPECT_EQ(botbrain::objectiveTimeoutMs("hunt", 0), 1800000);
}

TEST(BotBrainProtocol, EnclosedTempleAndBlockedLegKeepTheAuthoredTarget) {
	using Point = botbrain::RetreatWaypoint;
	const Point temple { 32786, 31273, 7 };
	const Point entry { 32765, 31250, 7 };
	EXPECT_TRUE(botbrain::needsHuntApproach(temple, entry, 0, 0, true));
	EXPECT_FALSE(botbrain::needsHuntApproach({ 32784, 31268, 6 }, entry, 0, 0, true));
	EXPECT_FALSE(botbrain::needsHuntApproach({ 32766, 31250, 7 }, entry, 0, 0, true));

	const Point bank { 32645, 32768, 7 };
	const Point next { 32690, 32778, 7 };
	EXPECT_FALSE(botbrain::needsHuntApproach(bank, next, 1, 0, true));
	EXPECT_TRUE(botbrain::needsHuntApproach(bank, next, 1, 1, true));
	EXPECT_FALSE(botbrain::needsHuntApproach(bank, { 32690, 32778, 7, true }, 1, 1, true));
	EXPECT_TRUE(botbrain::needsHuntApproach({ 32689, 32778, 7 }, next, 2, 1, false));
	EXPECT_FALSE(botbrain::needsHuntApproach(next, next, 2, 1, false));
}

TEST(BotBrainProtocol, PortHopeCaveKeepsItsAuthoredTempleAcrossTownBoundaries) {
	using Point = botbrain::RetreatWaypoint;
	const Point portHope { 32594, 32745, 7 };
	const Point ankrahmun { 33194, 32853, 8 };
	// Sampled from the Giant Spider Caverns return, preserving both floor changes.
	const std::vector<Point> steps {
		{ 32886, 32876, 9 }, { 32875, 32909, 9 }, { 32843, 32887, 9 },
		{ 32837, 32890, 8 }, { 32851, 32870, 8 }, { 32811, 32865, 7 },
		{ 32728, 32829, 7 }, { 32658, 32807, 7 }
	};
	const auto project = [](Point p) { return p; };
	for (const auto at : { Point { 32912, 32925, 9 }, Point { 32909, 32929, 9 } }) {
		ASSERT_LT(botbrain::routeDistance(at, ankrahmun), botbrain::routeDistance(at, portHope));
		EXPECT_TRUE(botbrain::linkedHuntReturn(at, portHope, steps, project));
		EXPECT_FALSE(botbrain::linkedHuntReturn(at, ankrahmun, steps, project));
	}
	EXPECT_FALSE(botbrain::linkedHuntReturn({ 32912, 32925, 10 }, portHope, steps, project));
	EXPECT_FALSE(botbrain::linkedHuntReturn({ 32947, 32925, 9 }, portHope, steps, project));
	EXPECT_FALSE(botbrain::linkedHuntReturn({ 32912, 32925, 9 }, {}, steps, project));
	auto broken = steps;
	broken[3].teleport = true;
	EXPECT_FALSE(botbrain::linkedHuntReturn({ 32912, 32925, 9 }, portHope, broken, project));
	// A destination after arriving home belongs to the next trip.
	const std::vector<Point> onward { portHope, { 32695, 32745, 7, true } };
	EXPECT_FALSE(botbrain::linkedHuntReturn({ 32695, 32745, 7 }, portHope, onward, project));
}

TEST(BotBrainProtocol, SelectRetreatRoutePrefersLastHuntAndRejectsNonTownLoops) {
	const botbrain::RetreatWaypoint pos { 32704, 32282, 7 };
	const botbrain::RetreatWaypoint home { 32958, 32077, 7 }; // Venore temple

	botbrain::RetreatRouteCandidate nonTownLoop {
		1258,
		false,
		"hunt",
		{ { 32770, 32342, 7 }, { 32709, 32279, 7 }, { 32770, 32342, 7 } }
	};
	botbrain::RetreatRouteCandidate scriptSeven {
		7,
		false,
		"hunt",
		{ { 32615, 32426, 9 }, { 32693, 32281, 7 }, { 33014, 32053, 6 } }
	};
	botbrain::RetreatRouteCandidate closerValid {
		401,
		false,
		"hunt",
		{ { 32700, 32280, 7 }, { 32960, 32080, 7 } }
	};

	// Non-town loop (1258) is closer to pos (dist 5 vs 11), so it must be rejected in favor of script 7.
	const auto withoutPreferred = botbrain::selectRetreatRoute(pos, home, 0, { nonTownLoop, scriptSeven });
	ASSERT_TRUE(withoutPreferred.has_value());
	EXPECT_EQ(withoutPreferred->scriptId, 7U);
	EXPECT_EQ(withoutPreferred->waypointIndex, 1U);

	// Preferred lastHuntScript (7) wins over closerValid (401) when both end near home.
	const auto withPreferred = botbrain::selectRetreatRoute(pos, home, 7, { nonTownLoop, closerValid, scriptSeven });
	ASSERT_TRUE(withPreferred.has_value());
	EXPECT_EQ(withPreferred->scriptId, 7U);
	EXPECT_EQ(withPreferred->waypointIndex, 1U);

	// Returns nullopt when no waypoint on pos.z is within maxAttachDist (60 tiles).
	botbrain::RetreatRouteCandidate farOrWrongFloor {
		99,
		false,
		"hunt",
		{ { 32704, 32282, 8 }, { 32800, 32282, 7 }, { 32960, 32080, 7 } }
	};
	EXPECT_FALSE(botbrain::selectRetreatRoute(pos, home, 99, { farOrWrongFloor }).has_value());
}

TEST(BotBrainProtocol, FarmineRetreatStopsAtTempleBeforeTheIntercityTransfer) {
	using Point = botbrain::RetreatWaypoint;
	const Point temple { 33023, 31521, 11 };
	// Script 1223, abbreviated at unchanged-floor stretches. The final use_with
	// goes to another town. The old last-point test discarded this entire path.
	const std::vector<Point> travel { { 33025, 31452, 11 }, { 33018, 31459, 10 }, { 33035, 31477, 11 } };
	const std::vector<Point> hunt { { 33040, 31471, 11 }, { 33036, 31483, 12 }, { 33037, 31483, 11 } };
	const std::vector<Point> back {
		{ 33039, 31483, 12 }, { 33037, 31483, 11 }, { 33030, 31482, 10 },
		{ 33024, 31528, 11 }, { 33029, 31521, 11 }, { 32210, 32298, 6 }, { 32200, 32293, 7 }
	};
	auto point = [](Point p) { return p; };
	const auto check = botbrain::checkHuntRoute(temple, temple, travel, hunt, back, point,
	                                          [](Point, Point) { return true; });
	ASSERT_TRUE(check.eligible);
	EXPECT_EQ(check.checks, travel.size() + hunt.size() + 4);
	ASSERT_EQ(check.returnSteps, 4U);
	botbrain::RetreatRouteCandidate route { 1223, false, "hunt", back };
	EXPECT_FALSE(botbrain::selectRetreatRoute(hunt[1], temple, 1223, { route }));
	route.travelFrom.resize(check.returnSteps);
	const auto selected = botbrain::selectRetreatRoute(hunt[1], temple, 1223, { route });
	ASSERT_TRUE(selected);
	EXPECT_EQ(selected->waypointIndex, 0U);
	EXPECT_EQ(selected->waypointLimit, 4U);
	EXPECT_LE(botbrain::routeDistance(route.travelFrom.back(), temple), 8);
}

TEST(BotBrainProtocol, MissingReturnCrossingRejectsAnOtherwiseReachableQuaraHunt) {
	using Point = botbrain::RetreatWaypoint;
	const Point home { 32300, 32861, 7 };
	const std::vector<Point> travel { home, { 32211, 32882, 7 } };
	const std::vector<Point> patrol { { 32206, 32883, 7 }, { 32199, 32884, 8 } };
	const std::vector<Point> inbound { { 32206, 32884, 8 }, { 32211, 32882, 7 }, { 32297, 32867, 7 } };
	auto point = [](Point p) { return p; };
	const auto blocked = botbrain::checkHuntRoute(home, home, travel, patrol, inbound, point,
	                                             [](Point from, Point to) { return from.z <= to.z; });
	EXPECT_FALSE(blocked.eligible);
	EXPECT_STREQ(blocked.reason, "return_unavailable");
	const auto allowed = botbrain::checkHuntRoute(home, home, travel, patrol, inbound, point,
	                                             [](Point, Point) { return true; });
	EXPECT_TRUE(allowed.eligible);
	EXPECT_TRUE(botbrain::canRetargetStep(patrol.back(), { 32203, 32885, 8 }, true, false));
	EXPECT_FALSE(botbrain::canRetargetStep(patrol.back(), { 32203, 32885, 8 }, true, true));
	EXPECT_FALSE(botbrain::canRetargetStep(patrol.back(), { 32203, 32885, 8 }, false, false));
	EXPECT_FALSE(botbrain::canRetargetStep(patrol.back(), { 32203, 32885, 7 }, true, false));
	EXPECT_FALSE(botbrain::canRetargetStep(patrol.back(), { 32203, 32885, 8, true }, true, false));
}

TEST(BotBrainProtocol, SameFloorGapsRejectTheAffectedLegWithoutScanningBeyondTheGap) {
	using Point = botbrain::RetreatWaypoint;
	using Leg = std::vector<Point>;
	const Point home { 100, 100, 7 };
	const Leg outward { { 110, 100, 7 }, { 120, 100, 7 }, { 130, 100, 7 } };
	const Leg patrol { { 140, 100, 7 } };
	const Leg back { { 130, 100, 7 }, { 120, 100, 7 }, { 110, 100, 7 }, home };
	auto point = [](Point p) { return p; };
	auto inspect = [&](const Leg &outbound, const Leg &loop, const Leg &inbound) {
		return botbrain::checkHuntRoute(home, home, outbound, loop, inbound, point,
		                                [](Point, Point next) { return next.x != 120; });
	};
	const auto blocked = inspect(outward, patrol, back);
	EXPECT_FALSE(blocked.eligible);
	EXPECT_STREQ(blocked.reason, "outward_unavailable");
	EXPECT_EQ(blocked.checks, 2U);
	const Leg detour { outward.front(), { 121, 100, 7 }, outward.back() };
	const auto noReturn = inspect(detour, patrol, back);
	EXPECT_FALSE(noReturn.eligible);
	EXPECT_STREQ(noReturn.reason, "return_unavailable");
	EXPECT_EQ(noReturn.checks, 6U);
	EXPECT_FALSE(inspect(detour, outward, { home }).eligible);
	EXPECT_TRUE(inspect(detour, patrol, { home }).eligible);

	// The work bound is per authored leg, plus the final temple check.
	const Leg limit(botbrain::maxRouteSteps, Point { 110, 100, 7 });
	size_t probes = 0;
	const auto valid = botbrain::checkHuntRoute(home, home, limit, limit, limit, point,
	                                           [&](Point, Point) { ++probes; return true; });
	EXPECT_TRUE(valid.eligible);
	EXPECT_EQ(probes, 3 * botbrain::maxRouteSteps + 1);
}

TEST(BotBrainProtocol, BrokenLegsAndForcedTransfersNeverEnterTheOffer) {
	using Point = botbrain::RetreatWaypoint;
	using Leg = std::vector<Point>;
	const Point home { 33023, 31521, 11 };
	auto inspect = [&](const Leg &out, const Leg &hunt, const Leg &back) {
		return botbrain::checkHuntRoute(home, home, out, hunt, back, [](Point p) { return p; },
		                                [](Point, Point) { return true; });
	};
	const auto chosen = inspect({ home, { 33061, 31529, 10 }, { 32993, 31548, 4 } }, { home }, { home });
	EXPECT_FALSE(chosen.eligible);
	EXPECT_STREQ(chosen.reason, "outward_unavailable");
	EXPECT_EQ(chosen.checks, 3U);
	EXPECT_FALSE(inspect({ home }, { home }, {}).eligible);
	EXPECT_FALSE(inspect({ home }, { home }, { { 33024, 31524, 11, true } }).eligible);
	EXPECT_FALSE(inspect({ home }, { { 33024, 31524, 11, true } }, { home }).eligible);
	EXPECT_FALSE(inspect({ home }, { home }, { { 33040, 31546, 12 }, { 33042, 31545, 7 } }).eligible);
	EXPECT_FALSE(inspect({ home }, { home }, { { 33145, 31521, 11 } }).eligible);
	const auto oversize = inspect(Leg(botbrain::maxRouteSteps + 1, home), { home }, { home });
	EXPECT_FALSE(oversize.eligible);
	EXPECT_EQ(oversize.checks, 0U);
}

TEST(BotBrainProtocol, RetreatAlternativeStaysOnTempleFloorAndBoundsItsWork) {
	using Point = botbrain::RetreatWaypoint;
	const Point home { 33023, 31521, 11 };
	const Point current { 33023, 31537, 12 };
	size_t checks = 0;
	const auto stand = botbrain::alternativeArrival(current, home, [&](Point p) {
		++checks;
		EXPECT_EQ(p.z, home.z);
		EXPECT_EQ(botbrain::routeDistance(home, p), 3);
		return p.x == home.x && p.y > home.y;
	});
	ASSERT_TRUE(stand);
	EXPECT_EQ(stand->y, 31524);
	EXPECT_LE(checks, 8U);
	checks = 0;
	EXPECT_FALSE(botbrain::alternativeArrival(current, home, [&](Point) { ++checks; return false; }));
	EXPECT_EQ(checks, 8U);
}

TEST(BotBrainProtocol, RouteCooldownIsSessionLocalAndExpiresIndependently) {
	botbrain::RouteCooldown first, second;
	first.record(390, 1000);
	first.record(2068, 1200);
	EXPECT_TRUE(first.blocked(390, 300999));
	EXPECT_FALSE(first.blocked(390, 301000));
	EXPECT_TRUE(first.blocked(2068, 301000));
	EXPECT_FALSE(first.blocked(1223, 2000));
	EXPECT_FALSE(second.blocked(390, 2000));
}

TEST(BotBrainProtocol, FormatsHuntCatalogDescriptionWithDeterministicMetadata) {
	const auto sameFloor = botbrain::formatHuntDescription(
		"Venore East Coryms",
		60,
		240,
		45,
		6,
		6,
		{ "corym charlatan", "corym skirmisher", "corym charlatan", "corym vanguard", "little corym charlatan" }
	);
	EXPECT_EQ(
		sameFloor,
		"Guide a prudent party hunt: Venore East Coryms (lvl 60-240, dist 45, same floor, targets: corym charlatan, corym skirmisher, corym vanguard)"
	);

	const auto adjacentFloor = botbrain::formatHuntDescription("Venore Coryms", 60, 0, 52, 7, 6, {});
	EXPECT_EQ(adjacentFloor, "Guide a prudent party hunt: Venore Coryms (lvl 60+, dist 52, floor 7)");

	const auto openBounds = botbrain::formatHuntDescription("Thais Rats", 0, 0, -5, 7, 7, { "", "rat" });
	EXPECT_EQ(openBounds, "Guide a prudent party hunt: Thais Rats (any lvl, dist 0, same floor, targets: rat)");

	const auto maxBounded = botbrain::formatHuntDescription("Dawnport", 0, 20, 12, 7, 7, {});
	EXPECT_EQ(maxBounded, "Guide a prudent party hunt: Dawnport (lvl <=20, dist 12, same floor)");

	const auto truncated = botbrain::formatHuntDescription(
		std::string(140, 'X'),
		100,
		300,
		88,
		7,
		7,
		{ "very long monster alpha", "very long monster beta", "very long monster gamma" }
	);
	EXPECT_LE(truncated.size(), 180U);
	EXPECT_EQ(truncated.substr(truncated.size() - 3), "...");
}

TEST(BotBrainProtocol, RoutesPartyBrainChatToGroupOrTargetByNameOrVocation) {
	const std::vector<botbrain::PartyChatMember> members {
		{ 65001, "Grizzle Alyronia", 4 },
		{ 65002, "Aegis Stone", 2 },
		{ 65003, "Lyra Swift", 3 },
		{ 65004, "Ignis Ember", 2 },
	};

	const auto broadcast = botbrain::routePartyBrainChat("compra pocoes", members);
	EXPECT_FALSE(broadcast.targeted);
	EXPECT_EQ(broadcast.message, "compra pocoes");
	EXPECT_EQ(broadcast.recipients, (std::vector<uint32_t> { 65001, 65002, 65003, 65004 }));

	const auto explicitGroup = botbrain::routePartyBrainChat("todos recua", members);
	EXPECT_FALSE(explicitGroup.targeted);
	EXPECT_EQ(explicitGroup.message, "recua");
	EXPECT_EQ(explicitGroup.recipients, (std::vector<uint32_t> { 65001, 65002, 65003, 65004 }));

	const auto druidTarget = botbrain::routePartyBrainChat("druid espera", members);
	EXPECT_TRUE(druidTarget.targeted);
	EXPECT_EQ(druidTarget.message, "espera");
	EXPECT_EQ(druidTarget.recipients, (std::vector<uint32_t> { 65002, 65004 }));

	const auto ekColonTarget = botbrain::routePartyBrainChat("ek: compra pots", members);
	EXPECT_TRUE(ekColonTarget.targeted);
	EXPECT_EQ(ekColonTarget.message, "compra pots");
	EXPECT_EQ(ekColonTarget.recipients, (std::vector<uint32_t> { 65001 }));

	const auto rpAtTarget = botbrain::routePartyBrainChat("@rp recua", members);
	EXPECT_TRUE(rpAtTarget.targeted);
	EXPECT_EQ(rpAtTarget.message, "recua");
	EXPECT_EQ(rpAtTarget.recipients, (std::vector<uint32_t> { 65003 }));

	const auto missingSorc = botbrain::routePartyBrainChat("ms foca", members);
	EXPECT_TRUE(missingSorc.targeted);
	EXPECT_EQ(missingSorc.message, "foca");
	EXPECT_TRUE(missingSorc.recipients.empty());

	const auto fullNameTarget = botbrain::routePartyBrainChat("Grizzle Alyronia recua", members);
	EXPECT_TRUE(fullNameTarget.targeted);
	EXPECT_EQ(fullNameTarget.message, "recua");
	EXPECT_EQ(fullNameTarget.recipients, (std::vector<uint32_t> { 65001 }));

	const auto firstNameColon = botbrain::routePartyBrainChat("grizzle: espera", members);
	EXPECT_TRUE(firstNameColon.targeted);
	EXPECT_EQ(firstNameColon.message, "espera");
	EXPECT_EQ(firstNameColon.recipients, (std::vector<uint32_t> { 65001 }));

	const auto firstNameAt = botbrain::routePartyBrainChat("@Aegis compra pots", members);
	EXPECT_TRUE(firstNameAt.targeted);
	EXPECT_EQ(firstNameAt.message, "compra pots");
	EXPECT_EQ(firstNameAt.recipients, (std::vector<uint32_t> { 65002 }));

	const auto bareToken = botbrain::routePartyBrainChat("druid", members);
	EXPECT_FALSE(bareToken.targeted);
	EXPECT_EQ(bareToken.message, "druid");
	EXPECT_EQ(bareToken.recipients, (std::vector<uint32_t> { 65001, 65002, 65003, 65004 }));
}

TEST(BotBrainProtocol, SelectsDynamicPartyPilotsDeterministicallyUpToCap) {
	std::vector<botbrain::DynamicPartyCandidate> candidates {
		{ 65001, 10, true, false },
		{ 65010, 10, false, false },
		{ 65020, 10, false, true },
	};
	for (uint32_t guid = 65101; guid <= 65112; ++guid) {
		candidates.push_back({ guid, 10, false, false });
	}
	candidates.push_back({ 65200, 20, false, false });

	const auto selected = botbrain::selectDynamicPartyPilots(candidates, 10, 10);
	EXPECT_EQ(selected.size(), 10U);
	// Previously dynamic 65020 comes before lower GUIDs 65010 and 65101..
	EXPECT_EQ(selected.front(), 65020U);
	// Static 65001 already occupies 1 of party 10's 10 slots, so only 9 dynamic slots remain for leader 10; 10th goes to leader 20.
	EXPECT_EQ(std::count(selected.begin(), selected.end(), 65001U), 0);
	EXPECT_EQ(std::count(selected.begin(), selected.end(), 65200U), 1);
	EXPECT_EQ(std::count(selected.begin(), selected.end(), 65010U), 1);
	EXPECT_EQ(std::count(selected.begin(), selected.end(), 65107U), 1);
	EXPECT_EQ(std::count(selected.begin(), selected.end(), 65108U), 0);
}

TEST(BotBrainProtocol, TranscodesUtf8AndLatin1ForTibiaChat) {
	const std::string utf8Sample = "Vou seguir voc\xC3\xAA; j\xC3\xA1 chegamos, n\xC3\xA3o h\xC3\xA1 n\xC3\xADvel \xE2\x80\x94 tudo certo\xE2\x80\xA6";
	const std::string latin1 = botbrain::utf8ToLatin1(utf8Sample);
	EXPECT_EQ(latin1, "Vou seguir voc\xEA; j\xE1 chegamos, n\xE3o h\xE1 n\xEDvel - tudo certo...");
	EXPECT_EQ(latin1.find("\xC3"), std::string::npos);

	const std::string rawLatin1In = "compra po\xE7\xF5" "es";
	const std::string decodedUtf8 = botbrain::latin1ToUtf8(rawLatin1In);
	EXPECT_EQ(decodedUtf8, "compra po\xC3\xA7\xC3\xB5" "es");
	// Valid UTF-8 input passes through unchanged and serializes cleanly via nlohmann::json.
	EXPECT_EQ(botbrain::latin1ToUtf8(utf8Sample), utf8Sample);
	const nlohmann::json payload = { { "text", decodedUtf8 } };
	EXPECT_NO_THROW((void)payload.dump());
}

TEST(BotBrainProtocol, RetreatRejectsTheFailedLandingEvenIfItStillLooksWalkable) {
	using Point = botbrain::RetreatWaypoint;
	const Point home { 100, 100, 7 };
	const auto allowed = [](Point p) { return p.y == 100 && (p.x == 97 || p.x == 103); };
	for (const auto x : { 90, 110 }) {
		const Point from { static_cast<uint16_t>(x), 100, 7 };
		const auto first = botbrain::alternativeArrival(from, home, allowed);
		ASSERT_TRUE(first);
		const auto second = botbrain::alternativeArrival(from, home, allowed, first);
		ASSERT_TRUE(second);
		EXPECT_NE(first->x, second->x);
		EXPECT_EQ(second->x, x == 90 ? 103 : 97);
		EXPECT_FALSE(botbrain::alternativeArrival(from, home, [&](Point p) {
			return allowed(p) && p.x == first->x;
		}, first));
	}
}

TEST(BotBrainProtocol, RetreatCountsOnlyAdmittedSearchesWithoutRealDisplacement) {
	using Step = botbrain::RetreatProgress::Step;
	botbrain::RetreatProgress progress;
	const botbrain::RetreatWaypoint start { 100, 100, 7 };
	EXPECT_EQ(progress.observe(start, 100), Step::Wait);
	EXPECT_EQ(progress.observe({ 101, 101, 7 }, 12099), Step::Wait);
	EXPECT_EQ(progress.observe(start, 12100), Step::Search);
	// Deferred by the tick budget. No search was admitted.
	EXPECT_EQ(progress.observe(start, 28100), Step::Search);
	progress.recordSearch();
	EXPECT_EQ(progress.observe(start, 44099), Step::Wait);
	EXPECT_EQ(progress.observe(start, 44100), Step::Search);
	progress.recordSearch();
	EXPECT_EQ(progress.observe(start, 60100), Step::Exhausted);
	EXPECT_EQ(progress.observe({ 102, 100, 7 }, 60101), Step::Wait);
	EXPECT_TRUE(progress.changedFloor(6));
	EXPECT_FALSE(progress.changedFloor(7));
	EXPECT_EQ(progress.observe({ 102, 100, 6 }, 72102), Step::Wait);
	EXPECT_FALSE(progress.changedFloor(6));
	EXPECT_EQ(progress.observe({ 102, 100, 6 }, 84102), Step::Search);
}

TEST(BotBrainProtocol, RetreatRecoversTheStairBeforeTheSkippedLanding) {
	using Kind = botbrain::ReturnTile;
	using Point = botbrain::RetreatWaypoint;
	const std::vector<Point> steps { { 70, 110, 8 }, { 40, 103, 8 }, { 52, 95, 7 } };
	const auto choose = [&](Kind stair, size_t limit) {
		return botbrain::retreatAnchor(steps, limit, 2, { 100, 100, 8 }, { 151, 46, 7 },
		                                [](Point p) { return p; }, [stair](Point p) {
			                                return p.x == 40 ? stair : Kind::Node;
		                                });
	};
	EXPECT_EQ(choose(Kind::Upstairs, 3), 1U);
	EXPECT_FALSE(choose(Kind::Downstairs, 3));
	EXPECT_FALSE(choose(Kind::Upstairs, 2));
	EXPECT_FALSE(choose(Kind::Blocked, 3));
	EXPECT_FALSE(choose(Kind::Node, 4));
}

TEST(BotBrainProtocol, RetreatRejoinsOnlyPlainNodesInsideItsReturnPrefix) {
	using Kind = botbrain::ReturnTile;
	using Point = botbrain::RetreatWaypoint;
	std::vector<Point> steps { { 96, 103, 7 }, { 94, 103, 6 }, { 90, 103, 7 } };
	const auto choose = [&](Kind middle, size_t limit) {
		return botbrain::retreatAnchor(steps, limit, 1, { 100, 100, 7 }, { 10, 83, 7 },
		                                [](Point p) { return p; }, [middle](Point p) {
			                                return p.z == 6 ? middle : Kind::Node;
		                                });
	};
	EXPECT_EQ(choose(Kind::Stand, 3), 2U);
	EXPECT_FALSE(choose(Kind::Stand, 2));
	EXPECT_FALSE(choose(Kind::Blocked, 3));
	EXPECT_FALSE(choose(Kind::Upstairs, 3));
	steps[1].teleport = true;
	EXPECT_FALSE(choose(Kind::Stand, 3));
}

TEST(BotBrainProtocol, RetreatExitNeedsPermissionAndAnObservedLanding) {
	using Step = botbrain::RetreatExit::Step;
	const botbrain::RetreatWaypoint near { 32637, 32256, 7 };
	const botbrain::RetreatWaypoint far { 32648, 32261, 7 };
	const botbrain::RetreatWaypoint exit { 32331, 32089, 7 };
	botbrain::RetreatExit walk;
	EXPECT_EQ(walk.advance(far, true, 1000), Step::Approach);
	EXPECT_EQ(walk.advance(near, true, 2000), Step::Enter);
	EXPECT_EQ(walk.advance(near, true, 2500), Step::Wait);
	EXPECT_EQ(walk.advance(exit, true, 3000), Step::Landed);
	EXPECT_FALSE(walk.active());
	EXPECT_EQ(walk.advance(near, true, 4000), Step::Failed);
	botbrain::RetreatExit blocked;
	EXPECT_EQ(blocked.advance(near, false, 1000), Step::Failed);
	botbrain::RetreatExit changed;
	EXPECT_EQ(changed.advance(far, true, 1000), Step::Approach);
	EXPECT_EQ(changed.advance(near, false, 2000), Step::Failed);
	botbrain::RetreatExit missed;
	EXPECT_EQ(missed.advance(near, true, 1000), Step::Enter);
	EXPECT_EQ(missed.advance(near, true, 4000), Step::Failed);
	botbrain::RetreatExit wrongFloor;
	EXPECT_EQ(wrongFloor.advance({ near.x, near.y, 8 }, true, 1000), Step::Failed);
	botbrain::RetreatExit noPath;
	EXPECT_EQ(noPath.advance(far, true, 1000), Step::Approach);
	EXPECT_EQ(noPath.advance(far, true, 2000), Step::Failed);
	botbrain::RetreatExit wrongLanding;
	EXPECT_EQ(wrongLanding.advance(near, true, 1000), Step::Enter);
	EXPECT_EQ(wrongLanding.advance({ exit.x, exit.y, 8 }, true, 2000), Step::Failed);
	botbrain::RetreatExit unrelated;
	EXPECT_EQ(unrelated.advance({ 32650, 32256, 7 }, true, 1000), Step::Failed);
}

TEST(BotBrainProtocol, SoloRetreatRequiresARealTempleAndLivingPlayerOnItsFloor) {
	using Point = botbrain::RetreatWaypoint;
	const Point temple { 32424, 32445, 7 };
	EXPECT_FALSE(botbrain::atTemple({}, {}, true, true));
	EXPECT_FALSE(botbrain::atTemple(temple, temple, false, true));
	EXPECT_FALSE(botbrain::atTemple({ 32424, 32445, 8 }, temple, true, true));
	EXPECT_FALSE(botbrain::atTemple({ 32420, 32445, 7 }, temple, true, true));
	EXPECT_TRUE(botbrain::atTemple({ 32427, 32442, 7 }, temple, true, true));
	EXPECT_TRUE(botbrain::atTemple(temple, temple, true, true));
}

TEST(BotBrainProtocol, RetreatChecksActualLandingEvenWhenTheNextMovementTickWasDelayed) {
	using Exit = botbrain::RetreatExit;
	const botbrain::RetreatWaypoint adjacent { 32637, 32256, 7 };
	Exit delayed;
	ASSERT_EQ(delayed.advance(adjacent, true, 1000), Exit::Step::Enter);
	EXPECT_EQ(delayed.advance(Exit::landing, true, 6000), Exit::Step::Landed);
	Exit timeout;
	ASSERT_EQ(timeout.advance(adjacent, true, 1000), Exit::Step::Enter);
	EXPECT_EQ(timeout.advance(adjacent, true, 4000), Exit::Step::Failed);
	EXPECT_EQ(timeout.advance(Exit::landing, true, 4500), Exit::Step::Failed);
}

TEST(BotBrainProtocol, YalaharRetreatRequiresProtectionOnTheOccupiedTile) {
	const botbrain::RetreatWaypoint temple { 32787, 31276, 7 };
	EXPECT_FALSE(botbrain::atTemple({ 32786, 31273, 7 }, temple, true, false));
	EXPECT_FALSE(botbrain::atTemple(temple, temple, true, false));
	EXPECT_TRUE(botbrain::atTemple({ 32786, 31274, 7 }, temple, true, true));
}

TEST(BotBrainProtocol, RejoinAfterChangingFloorsRequiresANearbyNodeAndTempleBoundRoute) {
	using Kind = botbrain::ReturnTile;
	using Point = botbrain::RetreatWaypoint;
	const Point home { 32957, 32076, 7 };
	std::vector<Point> steps { { 33004, 32095, 7 }, { 33001, 32096, 6 }, { 32999, 32096, 6 }, home };
	const auto choose = [&](Point at) {
		return botbrain::nearbyReturnNode(steps, at, home, [](Point p) { return p; }, [](Point p) {
			return p.x == 33001 ? Kind::Node : Kind::Blocked;
		});
	};
	EXPECT_EQ(choose({ 33004, 32096, 6 }), 1U);
	EXPECT_FALSE(choose({ 33004, 32096, 7 }));
	EXPECT_FALSE(choose({ 33010, 32096, 6 }));
	EXPECT_FALSE(choose({ 32998, 32096, 6 }));
	EXPECT_FALSE(choose({ 33001, 32096, 6 }));
	steps.back().x += 10;
	EXPECT_FALSE(choose({ 33004, 32096, 6 }));
}

TEST(BotBrainProtocol, InjuredSoloPilotCanRetreatUntilProtectedArrival) {
	const botbrain::RetreatWaypoint home { 32594, 32745, 7 };
	const botbrain::RetreatWaypoint edge { 32597, 32748, 7 };
	for (bool awake : { false, true }) {
		EXPECT_TRUE(botbrain::offerSoloRetreat(edge, home, false, 77, awake));
		EXPECT_FALSE(botbrain::offerSoloRetreat(edge, home, true, 77, awake));
		EXPECT_TRUE(botbrain::offerSoloRetreat({ 32598, 32748, 7 }, home, true, 77, awake));
		EXPECT_FALSE(botbrain::offerSoloRetreat(edge, {}, false, 77, awake));
	}
	EXPECT_TRUE(botbrain::offerSoloRetreat(edge, home, false, 80, false));
	EXPECT_FALSE(botbrain::offerSoloRetreat(edge, home, false, 80, true));
}

TEST(BotBrainWire, FixtureMatchesTheBuilders) {
	std::ifstream golden(std::string(TESTS_SOURCE_DIR) + "/tests/contracts/brain-wire.jsonl");
	ASSERT_TRUE(golden) << "Missing brain wire contract fixture";

	std::vector<nlohmann::json> samples;
	std::string protocolSha;
	for (std::string line; std::getline(golden, line);) {
		if (line.empty()) {
			continue;
		}
		const auto parsed = nlohmann::json::parse(line);
		if (parsed.contains("protocol_sha256")) {
			protocolSha = parsed.at("protocol_sha256").get<std::string>();
		} else {
			samples.push_back(parsed);
		}
	}
	ASSERT_FALSE(samples.empty());
	EXPECT_EQ(protocolSha, BRAIN_WIRE_PROTOCOL_SHA256)
		<< "protocol.py changed without regenerating tests/contracts/brain-wire.jsonl; see the fixture README";

	nlohmann::json observation;
	for (const auto &sample : samples) {
		const auto type = sample.at("type").get<std::string>();
		if (type == "observation") {
			const auto &bot = sample.at("bot");
			observation = botbrain::observation(sample.at("world").get<std::string>(), sample.at("sequence").get<uint64_t>(), sample.at("captured_ms").get<int64_t>(), sample.at("lease").get<std::string>(), sample.at("objective_generation").get<uint32_t>(), sample.at("mode").get<std::string>(), botbrain::observationBot(bot.at("id").get<uint32_t>(), bot.at("name").get<std::string>(), bot.at("level").get<uint32_t>(), bot.at("vocation").get<uint8_t>(), bot.at("state").get<std::string>(), bot.at("position"), bot.at("health").get<int>(), bot.at("mana").get<int>(), bot.at("potions").get<uint32_t>(), bot.at("xp").get<uint64_t>(), bot.at("alive").get<bool>(), bot.at("objective").get<std::string>(), bot.at("objective_running").get<bool>(), bot.at("objective_defeats").get<uint32_t>()), sample.at("party"), sample.at("autonomous").get<bool>(), sample.at("actions"), sample.at("nearby"), sample.at("messages"));
			EXPECT_EQ(observation, sample) << type;
		} else if (type == "telemetry") {
			EXPECT_EQ(botbrain::telemetry(sample.at("world").get<std::string>(), sample.at("bot_id").get<uint32_t>(), sample.at("sequence").get<uint64_t>(), sample.at("captured_ms").get<int64_t>(), sample.at("deaths").get<uint64_t>(), sample.at("phase").get<std::string>(), sample.at("model_owned").get<bool>()), sample) << type;
		} else if (type == "telemetry_status") {
			EXPECT_EQ(botbrain::telemetryStatus(sample.at("world").get<std::string>(), sample.at("bot_id").get<uint32_t>(), sample.at("captured_ms").get<int64_t>(), sample.at("issued_sequence").get<uint64_t>(), sample.at("accepted_sequence").get<uint64_t>(), sample.at("pending_frames").get<uint64_t>(), sample.at("pending_bytes").get<uint64_t>(), sample.at("overflow_frames").get<uint64_t>(), sample.at("discarded_frames").get<uint64_t>()), sample) << type;
		} else if (type == "outcome") {
			EXPECT_EQ(botbrain::outcome(sample.at("world").get<std::string>(), sample.at("bot_id").get<uint32_t>(), sample.at("action_id").get<std::string>(), sample.at("status").get<std::string>(), sample.at("reason").get<std::string>(), sample.at("metrics")), sample) << type;
		} else if (type == "intent") {
			ASSERT_FALSE(observation.empty()) << "the intent sample must follow the observation sample";
			EXPECT_EQ(botbrain::validate(sample, observation, observation, sample.at("expires_ms").get<int64_t>() - 1), "") << "the Python-produced intent must be accepted next to its observation";
		} else {
			FAIL() << "Unknown brain wire sample type " << type;
		}
	}
}

TEST(BotBrainProtocol, RecoveryPrefersHuntOverStaleNavigationAndRespawn) {
	const auto available = [](uint32_t id) { return id != 99; };
	EXPECT_EQ(botbrain::recoveryTown(7, 9, 23, available), 7U);
	EXPECT_EQ(botbrain::recoveryTown(9, 7, 23, available), 9U);
	EXPECT_EQ(botbrain::recoveryTown(0, 15, 23, available), 15U);
	EXPECT_EQ(botbrain::recoveryTown(99, 15, 23, available), 15U);
	EXPECT_EQ(botbrain::recoveryTown(0, 23, 8, available), 8U);
	EXPECT_EQ(botbrain::recoveryTown(23, 23, 23, available), 0U);
	EXPECT_EQ(botbrain::recoveryTown(99, 0, 23, available), 0U);
}

TEST(BotBrainProtocol, TravelIsBoundToTheSoloDepartureTown) {
	using nlohmann::json;
	auto bot = botbrain::observationBot(65001, "Test", 177, 4, "IDLE", { 33921, 31477, 5 }, 100, 90, 40, 0, true, "follow", false, 0);
	bot["town_id"] = 22;
	const json travel = { { "id", "travel:17" }, { "action", "travel" }, { "ttl_ms", 1500 } };
	const auto offer = botbrain::observation("w", 42, 1000, "l", 1, "active", bot, nullptr, true, json::array({ travel }), {}, {});
	const json intent = { { "version", 1 }, { "type", "intent" }, { "world", "w" }, { "lease", "l" }, { "action_id", "t" },
	                      { "bot_id", 65001 }, { "objective_generation", 1 }, { "observation_sequence", 42 }, { "candidate_id", "travel:17" }, { "expires_ms", 2200 } };
	EXPECT_EQ(botbrain::validate(intent, offer, offer, 1100), "");
	auto current = offer;
	current["bot"]["town_id"] = 13;
	EXPECT_EQ(botbrain::validate(intent, offer, current, 1100), "departure_changed");
	current = offer;
	current["bot"]["objective_running"] = true;
	EXPECT_NE(botbrain::validate(intent, offer, current, 1100), "");
	current = offer;
	current["party"] = { { "leader_id", 9 } };
	EXPECT_NE(botbrain::validate(intent, current, current, 1100), "");
	current = offer;
	current["bot"].erase("town_id");
	EXPECT_NE(botbrain::validate(intent, current, current, 1100), "");
	current = offer;
	current["actions"] = json::array();
	EXPECT_EQ(botbrain::validate(intent, offer, current, 1100), "candidate_no_longer_eligible");
	EXPECT_EQ(botbrain::objectiveTimeoutMs("travel", 0), 300000);
}

TEST(BotBrainProtocol, FarmineReturnChecksAccessAndBothSidesOfTheLift) {
	using Route = botbrain::FarmineReturn;
	using Stage = Route::Stage;
	const botbrain::RetreatWaypoint home { 33023, 31521, 11 };
	const botbrain::RetreatWaypoint incident { 33026, 31548, 5 };
	EXPECT_EQ(Route::entry(incident, home, 18), Stage::None);
	EXPECT_EQ(Route::entry(incident, { 33024, 31521, 11 }, 29), Stage::None);
	EXPECT_EQ(Route::entry({ 33026, 31548, 6 }, home, 29), Stage::None);
	EXPECT_EQ(Route::entry({ 33061, 31527, 10 }, home, 0), Stage::Door);
	EXPECT_EQ(Route::entry({ 33061, 31530, 10 }, home, 29), Stage::None);
	EXPECT_FALSE(botbrain::walkableLeg(Route::platform, Route::landing));
	Route route;
	route.stage = Route::entry(incident, home, 19);
	EXPECT_EQ(route.observe(incident, 0), Stage::EastRamp);
	EXPECT_EQ(route.observe({ 33013, 31554, 4 }, 1000), Stage::Ridge);
	EXPECT_EQ(route.observe({ 33008, 31554, 4 }, 2000), Stage::Ridge);
	EXPECT_EQ(route.observe({ 33008, 31555, 5 }, 3000), Stage::WestRamp);
	EXPECT_EQ(route.observe({ 33003, 31558, 4 }, 4000), Stage::Lift);
	EXPECT_EQ(route.observe(Route::platform, 5000), Stage::Lift);
	EXPECT_EQ(route.observe(Route::landing, 6000), Stage::Failed);
	route.stage = Stage::Boarded;
	EXPECT_EQ(route.observe(Route::landing, 7000), Stage::Door);
	EXPECT_EQ(route.observe({ 33061, 31531, 10 }, 8000), Stage::None);
}

TEST(BotBrainProtocol, FarmineReturnBoundsEachAttemptAndRejectsUnexpectedLandings) {
	using Route = botbrain::FarmineReturn;
	using Stage = Route::Stage;
	Route route;
	route.stage = Stage::Door;
	EXPECT_EQ(route.observe({ 33065, 31528, 10 }, 1000), Stage::Failed);
	route = {};
	route.stage = Stage::Boarded;
	EXPECT_EQ(route.observe({ 33061, 31527, 12 }, 1000), Stage::Failed);
	route = {};
	route.stage = Stage::Lift;
	EXPECT_EQ(route.observe(Route::platform, 1000), Stage::Lift);
	EXPECT_EQ(route.observe(Route::platform, 50000), Stage::Failed);
}

TEST(BotBrainProtocol, FarmineResumesBetweenNodesWithoutAdmittingOtherFloors) {
	using Route = botbrain::FarmineReturn;
	using Stage = Route::Stage;
	using Point = botbrain::RetreatWaypoint;
	for (const auto &at : { Point { 33023, 31548, 5 }, Point { 33018, 31554, 5 }, Point { 33017, 31555, 5 } }) {
		EXPECT_EQ(Route::entry(at, Route::temple, 19), Stage::EastRamp);
		EXPECT_EQ(Route::entry({ at.x, at.y, 4 }, Route::temple, 19), Stage::None);
	}
	for (const auto &at : { Point { 33001, 31555, 4 }, Point { 33001, 31554, 4 }, Point { 32998, 31552, 4 },
	                         Point { 32997, 31552, 4 }, Point { 32996, 31552, 4 } }) {
		EXPECT_EQ(Route::entry(at, Route::temple, 19), Stage::Lift);
		EXPECT_EQ(Route::entry(at, Route::temple, 18), Stage::None);
	}
	EXPECT_EQ(Route::entry({ 33018, 31556, 5 }, Route::temple, 19), Stage::None);
	EXPECT_EQ(Route::entry({ 32996, 31550, 5 }, Route::temple, 19), Stage::None);
}

TEST(BotBrainProtocol, SummitReturnRequiresTheWesternPocketAndVenoreTemple) {
	using namespace botbrain;
	const RetreatWaypoint home { 32957, 32076, 7 };
	size_t admitted = 0;
	for (uint16_t x = 33069; x <= 33077; ++x) {
		for (uint16_t y = 32167; y <= 32177; ++y) {
			if (SummitReturn::admits({ x, y, 4 }, home)) ++admitted;
		}
	}
	EXPECT_EQ(admitted, 15U);
	EXPECT_TRUE(SummitReturn::admits({ 33071, 32171, 4 }, home));
	EXPECT_TRUE(SummitReturn::admits({ 33074, 32174, 4 }, home));
	EXPECT_FALSE(SummitReturn::admits({ 33074, 32169, 4 }, home)); // ramp
	EXPECT_FALSE(SummitReturn::admits({ 33075, 32170, 4 }, home)); // wall
	EXPECT_FALSE(SummitReturn::admits({ 33076, 32170, 4 }, home)); // opposite room
	EXPECT_FALSE(SummitReturn::admits({ 33073, 32171, 3 }, home));
	EXPECT_FALSE(SummitReturn::admits({ 33073, 32171, 4 }, { 32957, 32076, 6 }));
	EXPECT_FALSE(SummitReturn::admits({ 33073, 32171, 4 }, { 32958, 32076, 7 }));
}

TEST(BotBrainProtocol, SummitReturnNeedsRealLandingsBeforeTheHomeLeg) {
	using namespace botbrain;
	SummitReturn route;
	const RetreatWaypoint ramp { 33075, 32169, 3 };
	const RetreatWaypoint origin { 33073, 32170, 4 };
	EXPECT_FALSE(route.observe(origin, ramp, 10));
	// A queued move, an empty queue or a deferred retry leaves the player here.
	EXPECT_FALSE(route.observe(origin, ramp, 19000));
	EXPECT_EQ(route.lastProgress, 10);
	EXPECT_EQ(route.step, 0U);
	EXPECT_FALSE(route.observe({ 33075, 32174, 3 }, ramp, 19500));
	EXPECT_TRUE(route.observe(ramp, ramp, 20000));
	const RetreatWaypoint next { 33075, 32166, 4 };
	EXPECT_FALSE(route.observe(ramp, next, 20500));
	EXPECT_TRUE(route.observe(next, next, 21000));
	EXPECT_TRUE(route.observe({ 33076, 32166, 5 }, { 33076, 32166, 5 }, 22000));
	EXPECT_TRUE(route.observe({ 33075, 32166, 6 }, { 33075, 32166, 6 }, 23000));
	EXPECT_LT(route.step, SummitReturn::exitSteps);
	EXPECT_TRUE(route.observe({ 33074, 32167, 7 }, { 33074, 32167, 7 }, 24000));
	EXPECT_EQ(route.step, SummitReturn::exitSteps);
	EXPECT_FALSE(atTemple({ 33074, 32167, 7 }, { 32957, 32076, 7 }, true, true));
}

TEST(BotBrainProtocol, SoloPotionKeepsTheNextSpellOnlyAfterRecovery) {
	using botbrain::holdHealAfterPotion;
	EXPECT_FALSE(holdHealAfterPotion(65, 65, 100, false)); // Mana only.
	EXPECT_FALSE(holdHealAfterPotion(20, 54, 100, false));
	EXPECT_TRUE(holdHealAfterPotion(20, 55, 100, false));
	EXPECT_FALSE(holdHealAfterPotion(20, 85, 100, true));
	EXPECT_FALSE(holdHealAfterPotion(0, 0, 0, false));
	EXPECT_TRUE(holdHealAfterPotion(20, INT32_MAX, INT32_MAX, false));
}

TEST(BotBrainProtocol, SummitProbesCannotAdvanceOrExtendTheDeadline) {
	using namespace botbrain;
	for (const auto step : { 5U, 7U }) {
		SummitReturn route;
		route.step = step;
		const RetreatWaypoint start { 33085, 32146, 7 };
		const RetreatWaypoint exit { 33098, 32137, 6 };
		EXPECT_FALSE(route.observe(start, exit, 1000));
		EXPECT_FALSE(route.needsProbe(3999));
		EXPECT_TRUE(route.needsProbe(4000));
		route.recordProbe(4000);
		EXPECT_FALSE(route.needsProbe(6999));
		EXPECT_TRUE(route.needsProbe(7000));
		EXPECT_FALSE(route.observe(start, exit, 22000));
		EXPECT_FALSE(route.expired(22000));
		route.recordProbe(39000);
		EXPECT_TRUE(route.expired(41001));
		EXPECT_EQ(route.step, step);
		EXPECT_EQ(route.lastProgress, 1000);
	}
	SummitReturn route;
	EXPECT_FALSE(route.observe({ 33072, 32170, 4 }, { 33075, 32169, 3 }, 1000));
	EXPECT_TRUE(route.expired(21001));
}

TEST(BotBrainProtocol, RecoveryPreservesAnAvailableSpellUntilDamageOrExpiry) {
	botbrain::RecoveryWindow w;
	EXPECT_TRUE(w.observe(1000, 48, 65, 100, 1000, true, false).hold);
	EXPECT_TRUE(w.observe(1200, 65, 65, 100, 800, false, false).hold);
	auto hit = w.observe(1400, 61, 61, 100, 600, false, false);
	EXPECT_FALSE(hit.hold);
	EXPECT_EQ(hit.predicted, 37);
	EXPECT_FALSE(w.observe(1600, 61, 61, 100, 400, true, false).hold);
	EXPECT_FALSE(w.observe(1800, 61, 78, 100, 1000, true, true).hold);
	EXPECT_EQ(w.observe(2000, 76, 76, 100, 0, false, false).predicted, 66);
	EXPECT_EQ(w.observe(3400, 60, 60, 100, 0, false, false).predicted, 60);
	EXPECT_TRUE(w.observe(3600, 53, 55, 100, 2500, true, false).hold);
	EXPECT_FALSE(w.observe(4600, 55, 55, 100, 1500, false, false).hold);
	EXPECT_FALSE(w.observe(4800, 20, 54, 100, 1000, true, false).hold);
	EXPECT_EQ(w.observe(5000, 50, 50, 80, 0, false, false).predicted, 62);
}

TEST(BotBrainProtocol, LateralBlockerMustOpenANewExit) {
	using namespace botbrain;
	const RetreatWaypoint at { 100, 100, 7 }, goal { 110, 100, 7 }, step { 100, 99, 7 };
	const auto corridor = [](const RetreatWaypoint &p) {
		return p.y == 98 && p.x >= 100 && p.x <= 102;
	};
	EXPECT_TRUE(opensRetreatExit(at, step, goal, corridor));
	EXPECT_FALSE(opensRetreatExit(at, step, goal, [](auto) { return false; }));
	EXPECT_FALSE(opensRetreatExit(at, step, goal, [](auto) { return true; }));
	EXPECT_FALSE(opensRetreatExit(at, step, goal, [&](auto p) { return corridor(p) && p.x < 102; }));
	EXPECT_FALSE(opensRetreatExit(at, { 100, 98, 7 }, goal, corridor));
	EXPECT_FALSE(opensRetreatExit(at, step, { 110, 100, 8 }, corridor));
}

TEST(BotBrainProtocol, PotionMustNotDelayAnUrgentSpell) {
	botbrain::RecoveryWindow w;
	w.observe(1000, 85, 85, 100, 0, false, false);
	auto danger = w.observe(1200, 35, 55, 100, 1000, true, false);
	EXPECT_EQ(danger.predicted, 0);
	EXPECT_FALSE(danger.hold);
	EXPECT_TRUE(w.observe(1400, 52, 60, 100, 1000, true, false).hold);
}

TEST(BotBrainProtocol, RidgeCanBacktrackFiveTilesAndApproachTheFirstBlocker) {
	using namespace botbrain;
	const RetreatWaypoint start { 33089, 32147, 7 }, goal { 33098, 32138, 7 };
	int hostiles = 2, visits = 0;
	bool alternate = false, sealed = false;
	const auto inspect = [&](const RetreatWaypoint &p) {
		++visits;
		if (alternate && p.y == 32147 && p.x > start.x && p.x < goal.x) return RidgeTile::Free;
		if (p.x == start.x && p.y > start.y && p.y <= 32152) {
			if (sealed && p.y == 32150) return RidgeTile::Closed;
			return p.y <= start.y + hostiles ? RidgeTile::Hostile : RidgeTile::Free;
		}
		if (p.y == 32152 && p.x > start.x && p.x <= goal.x) return RidgeTile::Free;
		if (p.x == goal.x && p.y > goal.y && p.y < 32152) return RidgeTile::Free;
		return RidgeTile::Closed;
	};
	const auto plan = ridgePlan(start, goal, inspect);
	ASSERT_TRUE(plan);
	EXPECT_EQ(plan->blocker.x, start.x);
	EXPECT_EQ(plan->blocker.y, 32148);
	EXPECT_EQ(routeDistance(plan->approach, start), 0);
	EXPECT_LE(visits, 1089);
	EXPECT_GT(routeDistance(plan->blocker, goal), routeDistance(start, goal));
	auto approach = ridgePlan({ 33088, 32146, 7 }, goal, [&](const auto &p) {
		return routeDistance(start, p) == 0 ? RidgeTile::Free : inspect(p);
	});
	ASSERT_TRUE(approach);
	EXPECT_EQ(routeDistance(approach->approach, start), 0);
	EXPECT_EQ(approach->blocker.y, 32148);
	sealed = true;
	EXPECT_FALSE(ridgePlan(start, goal, inspect));
	sealed = false;
	alternate = true;
	const auto detour = ridgePlan(start, goal, inspect);
	ASSERT_TRUE(detour);
	EXPECT_EQ(detour->blocker.x, 0);
	EXPECT_FALSE(ridgePlan(start, { goal.x, goal.y, 6 }, inspect));
	EXPECT_FALSE(ridgePlan(start, { 33106, goal.y, 7 }, inspect));
}
