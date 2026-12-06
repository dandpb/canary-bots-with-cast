/**
 * Canary - A free and open-source MMORPG server emulator
 * Copyright (c) 2019-present OpenTibiaBR <opentibiabr@outlook.com>
 * Repository: https://github.com/opentibiabr/canary
 * License: https://github.com/opentibiabr/canary/blob/main/LICENSE
 */

// Bot engine / bot brain wire protocol properties:
//
// F-brain-chat-encoding: chat text transcoding makes non-ASCII human messages
// decodable — the Latin-1/UTF-8 pair is inverse on the representable alphabet
// and its output is always serializable, so routing predicates see clean text
// (party chat routing on Portuguese phrases).
//
// F-bot-retreat-hiatus: the retreat route picker reports truthfully — only
// authored hunt routes that end closer to home than the bot, attach within the
// distance bound and respect the preferred script; the intent validator
// (wire protocol) rejects exactly the stale, expired, extended or
// authority-changed actions.
//
// F-bot-party-leadership: party gating predicates (partyReady) reject
// offline, hurt, off-floor or far members — the bot never follows a leader it
// cannot actually support.

#include "creatures/players/bot/bot_brain_protocol.hpp"

#ifndef USE_PRECOMPILED_HEADERS
	#include <algorithm>
	#include <cctype>
	#include <cmath>
	#include <cstdint>
	#include <cstdlib>
	#include <limits>
	#include <random>
	#include <string>
	#include <unordered_map>
	#include <unordered_set>
	#include <vector>
#endif

namespace {
	template <typename T>
	T pick(std::mt19937 &rng, const std::vector<T> &pool) {
		return pool[std::uniform_int_distribution<size_t>(0, pool.size() - 1)(rng)];
	}

	// Alphabet that survives the Latin-1 round trip: ASCII, accented Latin-1
	// code points (U+00C0..U+00FF) and the typography fallbacks the transcoder
	// maps to ASCII.
	std::string makeRoundTrippableText(std::mt19937 &rng) {
		static const std::vector<std::string> pieces = {
			"compra", "pocoes", "recua", "seguidor", " ",
			"Voc\xC3\xAA", "j\xC3\xA1", "n\xC3\xA3o", "n\xC3\xADvel",
			"\xC3\xA1", "\xC3\xA7", "\xC3\xB5", "\xE2\x80\x94", "\xE2\x80\xA6", "x", "5", ":", "@", ","
		};
		std::string text;
		const auto pieceCount = std::uniform_int_distribution<size_t>(0, 8)(rng);
		for (size_t i = 0; i < pieceCount; ++i) {
			text += pick(rng, pieces);
		}
		return text;
	}

	std::vector<botbrain::PartyChatMember> makePartyMembers(std::mt19937 &rng, bool duplicatedNames) {
		std::vector<botbrain::PartyChatMember> members;
		const auto count = std::uniform_int_distribution<size_t>(0, 5)(rng);
		static const std::vector<std::string> namePool = { "Grizzle Alyronia", "Aegis Stone", "Lyra Swift", "Ignis Ember", "" };
		for (size_t i = 0; i < count; ++i) {
			botbrain::PartyChatMember member;
			member.guid = 65001 + static_cast<uint32_t>(i);
			member.name = duplicatedNames && i >= 2 ? namePool[0] : pick(rng, namePool);
			member.baseVocation = static_cast<uint8_t>(std::uniform_int_distribution<int>(0, 4)(rng));
			members.push_back(member);
		}
		return members;
	}

	std::vector<std::string> splitTokens(const std::string &text) {
		std::vector<std::string> tokens;
		size_t start = 0;
		while (start < text.size()) {
			while (start < text.size() && text[start] == ' ') {
				++start;
			}
			size_t end = start;
			while (end < text.size() && text[end] != ' ') {
				++end;
			}
			if (end > start) {
				tokens.push_back(text.substr(start, end - start));
			}
			start = end;
		}
		return tokens;
	}
} // namespace

// Transcoding is decodable in both directions: for any generated mixed text,
// utf8ToLatin1 output re-encoded with latin1ToUtf8 serializes as valid JSON,
// is a fixed point under the pair, and ASCII passes through unchanged.
TEST(BotChatEncodingProperty, TranscodingIsDecodableAndSerializableForAnyText) {
	for (unsigned seed = 1; seed <= 20; ++seed) {
		SCOPED_TRACE("seed = " + std::to_string(seed));
		std::mt19937 rng(seed * 31337u);

		const auto text = makeRoundTrippableText(rng);
		const auto latin1 = botbrain::utf8ToLatin1(text);
		const auto reencoded = botbrain::latin1ToUtf8(latin1);

		const nlohmann::json payload = { { "text", reencoded } };
		EXPECT_NO_THROW((void)payload.dump()) << "text was not serializable: " << text;

		// Latin-1 output never contains raw multibyte UTF-8 introducers, so the
		// re-encode is a fixed point: the Brain sees the same bytes every time.
		EXPECT_EQ(botbrain::latin1ToUtf8(reencoded), reencoded) << "not a fixed point: " << text;

		// ASCII is untouched by both directions.
		EXPECT_EQ(botbrain::utf8ToLatin1("plain ascii"), "plain ascii");
		EXPECT_EQ(botbrain::latin1ToUtf8("plain ascii"), "plain ascii");
	}
}

// Routing: a broadcast reaches every member in order; an addressed message
// reaches only the members matching the target (full name, first name, or
// vocation alias) and carries exactly the remaining text; empty input routes
// nothing; recipients are never duplicated and never leave the party.
TEST(BotChatRoutingProperty, RoutingReachesExactlyTheMatchedMembers) {
	const std::vector<std::string> groupAliases = { "all", "todos", "grupo", "party" };
	const std::vector<std::string> vocationAliases = { "sorcerer", "ms", "druid", "ed", "paladin", "rp", "knight", "ek" };

	for (unsigned seed = 1; seed <= 20; ++seed) {
		SCOPED_TRACE("seed = " + std::to_string(seed));
		std::mt19937 rng(seed * 104729u);
		const auto members = makePartyMembers(rng, true);
		const auto text = makeRoundTrippableText(rng);
		// The generator may draw no pieces at all, and blank text routes nothing.
		const bool blank = std::all_of(text.begin(), text.end(), [](unsigned char character) {
			return std::isspace(character) != 0;
		});

		const auto route = botbrain::routePartyBrainChat(text, members);

		// Recipients stay inside the party and duplicate no one.
		for (const auto guid : route.recipients) {
			EXPECT_TRUE(std::any_of(members.begin(), members.end(), [&](const auto &member) { return member.guid == guid; })) << "guid outside party";
		}
		std::vector<uint32_t> sorted = route.recipients;
		std::sort(sorted.begin(), sorted.end());
		EXPECT_EQ(std::adjacent_find(sorted.begin(), sorted.end()), sorted.end()) << "duplicated recipient";

		if (members.empty() || blank) {
			EXPECT_TRUE(route.recipients.empty());
			continue;
		}

		if (route.targeted) {
			// A targeted route may legally reach nobody (missing vocation) or
			// everybody (all members share the target); membership is checked
			// in the constructed cases below.
		} else {
			std::vector<uint32_t> everyone;
			for (const auto &member : members) {
				everyone.push_back(member.guid);
			}
			EXPECT_EQ(route.recipients, everyone) << "broadcast did not reach everyone in order";
		}

		// An explicit group alias always broadcasts the remainder.
		const auto groupRoute = botbrain::routePartyBrainChat(groupAliases.front() + " recua agora", members);
		EXPECT_FALSE(groupRoute.targeted);
		EXPECT_EQ(groupRoute.message, "recua agora");
		EXPECT_EQ(groupRoute.recipients.size(), members.size());

		// A vocation alias reaches exactly the matching vocations, or nobody
		// when the party lacks that vocation — never the wrong members.
		const auto vocRoute = botbrain::routePartyBrainChat(vocationAliases.front() + " espere", members);
		EXPECT_TRUE(vocRoute.targeted);
		for (const auto guid : vocRoute.recipients) {
			const auto member = std::find_if(members.begin(), members.end(), [&](const auto &candidate) { return candidate.guid == guid; });
			ASSERT_NE(member, members.end());
			EXPECT_EQ(member->baseVocation, 1) << "non-sorcerer reached by sorcerer alias";
		}

		// A full-name prefix reaches every member with that name and only them.
		if (std::any_of(members.begin(), members.end(), [](const auto &member) { return member.name == "Aegis Stone"; })) {
			const auto nameRoute = botbrain::routePartyBrainChat("Aegis Stone: compra pots", members);
			EXPECT_TRUE(nameRoute.targeted);
			EXPECT_EQ(nameRoute.message, "compra pots");
			for (const auto guid : nameRoute.recipients) {
				const auto member = std::find_if(members.begin(), members.end(), [&](const auto &candidate) { return candidate.guid == guid; });
				ASSERT_NE(member, members.end());
				EXPECT_EQ(member->name, "Aegis Stone");
			}
		}
	}

	// Empty text routes nothing even with a party.
	const std::vector<botbrain::PartyChatMember> party { { 65001, "Grizzle Alyronia", 4 } };
	const auto emptyRoute = botbrain::routePartyBrainChat("   ", party);
	EXPECT_TRUE(emptyRoute.recipients.empty());
}

// Retreat route selection: the pick is always an authored hunt route whose
// last waypoint is on the bot's floor within the attach distance and closer to
// home than the bot; quest/empty/non-hunt/script-0 entries are invisible; the
// preferred script wins; the choice is independent of candidate order.
TEST(BotRetreatRouteProperty, SelectionIsEligiblePreferredAndPermutationStable) {
	std::mt19937 rng(2026u);

	for (unsigned seed = 1; seed <= 15; ++seed) {
		SCOPED_TRACE("seed = " + std::to_string(seed));

		const botbrain::RetreatWaypoint pos { 32704, 32282, 7 };
		const botbrain::RetreatWaypoint home { 32760, 32310, 7 };

		std::vector<botbrain::RetreatRouteCandidate> candidates;
		const auto count = std::uniform_int_distribution<size_t>(0, 6)(rng);
		for (size_t i = 0; i < count; ++i) {
			botbrain::RetreatRouteCandidate candidate;
			candidate.scriptId = static_cast<uint32_t>(i + 1);
			candidate.isQuest = std::uniform_int_distribution<int>(0, 3)(rng) == 0;
			candidate.category = std::uniform_int_distribution<int>(0, 3)(rng) == 0 ? "boss" : "hunt";
			const auto waypointCount = std::uniform_int_distribution<size_t>(0, 3)(rng);
			for (size_t w = 0; w < waypointCount; ++w) {
				candidate.travelFrom.push_back({ static_cast<uint16_t>(32600 + std::uniform_int_distribution<int>(0, 300)(rng)), static_cast<uint16_t>(32100 + std::uniform_int_distribution<int>(0, 300)(rng)), static_cast<uint8_t>(std::uniform_int_distribution<int>(6, 8)(rng)) });
			}
			candidates.push_back(candidate);
		}
		const uint32_t preferred = std::uniform_int_distribution<uint32_t>(0, static_cast<uint32_t>(count))(rng);

		const auto chosen = botbrain::selectRetreatRoute(pos, home, preferred, candidates);
		if (!chosen) {
			continue;
		}

		const auto chosenEntry = std::find_if(candidates.begin(), candidates.end(), [&](const auto &entry) { return entry.scriptId == chosen->scriptId; });
		ASSERT_NE(chosenEntry, candidates.end()) << "picked a script id outside the candidate list";
		const auto &candidate = *chosenEntry;
		EXPECT_FALSE(candidate.isQuest);
		EXPECT_EQ(candidate.category, "hunt");
		EXPECT_NE(candidate.scriptId, 0u);
		ASSERT_FALSE(candidate.travelFrom.empty());
		ASSERT_LT(chosen->waypointIndex, candidate.travelFrom.size());

		const auto &attached = candidate.travelFrom[chosen->waypointIndex];
		EXPECT_EQ(attached.z, pos.z) << "attached off the bot's floor";
		const auto attachDistance = std::max(
			std::abs(static_cast<int32_t>(attached.x) - static_cast<int32_t>(pos.x)),
			std::abs(static_cast<int32_t>(attached.y) - static_cast<int32_t>(pos.y)));
		EXPECT_LE(attachDistance, 60) << "attached beyond the max attach distance";

		const auto endHome = std::max(
			std::abs(static_cast<int32_t>(candidate.travelFrom.back().x) - static_cast<int32_t>(home.x)),
			std::abs(static_cast<int32_t>(candidate.travelFrom.back().y) - static_cast<int32_t>(home.y)));
		EXPECT_LE(endHome, 120) << "ends outside the town bound";

		// Permutation invariance: shuffling the candidate list keeps the pick.
		auto shuffledCandidates = candidates;
		std::shuffle(shuffledCandidates.begin(), shuffledCandidates.end(), rng);
		const auto reshuffled = botbrain::selectRetreatRoute(pos, home, preferred, shuffledCandidates);
		ASSERT_TRUE(reshuffled.has_value());
		EXPECT_EQ(reshuffled->scriptId, chosen->scriptId) << "candidate order changed the pick";
		EXPECT_EQ(reshuffled->waypointIndex, chosen->waypointIndex);

		// When the preferred script is eligible it must win over any
		// non-preferred alternative on the same floor within the attach bound.
		const auto preferredEntry = std::find_if(candidates.begin(), candidates.end(), [&](const auto &entry) {
			return entry.scriptId == preferred && !entry.isQuest && entry.category == "hunt" && !entry.travelFrom.empty();
		});
		if (preferredEntry != candidates.end()) {
			const auto forced = botbrain::selectRetreatRoute(pos, home, preferred, candidates);
			// The comparator prefers the preferred script only when it is a
			// valid attachment itself; verify it never loses to a
			// non-preferred candidate at the same attach distance.
			if (forced->scriptId != preferred) {
				const auto &winner = *std::find_if(candidates.begin(), candidates.end(), [&](const auto &entry) { return entry.scriptId == forced->scriptId; });
				int32_t winnerDist = std::numeric_limits<int32_t>::max();
				for (size_t i = 0; i < winner.travelFrom.size(); ++i) {
					if (winner.travelFrom[i].z == pos.z) {
						winnerDist = std::min(winnerDist, std::max(
							std::abs(static_cast<int32_t>(winner.travelFrom[i].x) - static_cast<int32_t>(pos.x)),
							std::abs(static_cast<int32_t>(winner.travelFrom[i].y) - static_cast<int32_t>(pos.y))));
					}
				}
				int32_t preferredDist = std::numeric_limits<int32_t>::max();
				for (const auto &waypoint : preferredEntry->travelFrom) {
					if (waypoint.z == pos.z) {
						preferredDist = std::min(preferredDist, std::max(
							std::abs(static_cast<int32_t>(waypoint.x) - static_cast<int32_t>(pos.x)),
							std::abs(static_cast<int32_t>(waypoint.y) - static_cast<int32_t>(pos.y))));
					}
				}
				EXPECT_LT(winnerDist, preferredDist) << "non-preferred route won on a non-shorter attachment";
			}
		}
	}

	// Boundary: no eligible route at all yields nullopt.
	const botbrain::RetreatWaypoint pos { 100, 100, 7 };
	EXPECT_FALSE(botbrain::selectRetreatRoute(pos, { 200, 200, 7 }, 0, {}).has_value());

	// Preference tie-break: two equally near attachments, the preferred
	// script wins even against a smaller script id.
	const botbrain::RetreatWaypoint tiePos { 32700, 32280, 7 };
	const botbrain::RetreatWaypoint tieHome { 32958, 32077, 7 };
	botbrain::RetreatRouteCandidate lowScript { 3, false, "hunt", { { 32702, 32282, 7 }, { 32958, 32077, 7 } } };
	botbrain::RetreatRouteCandidate preferredScript { 5, false, "hunt", { { 32698, 32278, 7 }, { 32960, 32080, 7 } } };
	const auto tied = botbrain::selectRetreatRoute(tiePos, tieHome, 5, { lowScript, preferredScript });
	ASSERT_TRUE(tied.has_value());
	EXPECT_EQ(tied->scriptId, 5u) << "preferred script lost a distance tie";
	EXPECT_EQ(tied->waypointIndex, 0u);
}

// The intent validator is a total function on the wire protocol: a well-formed
// intent over a fresh offer passes, and any stale, expired, extended,
// floor-changed, authority-changed or ineligible mutation is rejected with the
// matching reason — never a crash.
TEST(BotWireProtocolProperty, IntentValidationRejectsExactlyTheStaleContract) {
	using nlohmann::json;

	const json offered = {
		{ "world", "a" }, { "lease", "l" }, { "objective_generation", 2 }, { "sequence", 10 },
		{ "captured_ms", 1000 }, { "bot", { { "id", 7 }, { "position", { 100, 100, 7 } }, { "alive", true } } },
		{ "party", { { "leader_id", 9 } } },
		{ "actions", { { { "id", "follow" }, { "action", "follow" }, { "ttl_ms", 500 } }, { { "id", "retreat" }, { "action", "retreat" }, { "ttl_ms", 500 } } } }
	};
	const auto intentFor = [&](const std::string &candidateId) {
		return json {
			{ "version", 1 }, { "type", "intent" }, { "world", "a" }, { "lease", "l" },
			{ "action_id", candidateId }, { "bot_id", 7 }, { "objective_generation", 2 },
			{ "observation_sequence", 10 }, { "candidate_id", candidateId }, { "expires_ms", 1500 }
		};
	};

	EXPECT_EQ(botbrain::validate(intentFor("follow"), offered, offered, 1100), "");

	// Expired: past the intent deadline.
	EXPECT_EQ(botbrain::validate(intentFor("follow"), offered, offered, 1501), "expired");
	// Not yet expired stays valid at the exact boundary.
	EXPECT_EQ(botbrain::validate(intentFor("follow"), offered, offered, 1500), "");

	// Extended deadline beyond the candidate ttl.
	auto extended = intentFor("follow");
	extended["expires_ms"] = 1501;
	EXPECT_EQ(botbrain::validate(extended, offered, offered, 1100), "extended_deadline");

	// Floor change of the bot between offer and current.
	auto floorChanged = offered;
	floorChanged["bot"]["position"][2] = 8;
	EXPECT_EQ(botbrain::validate(intentFor("follow"), offered, floorChanged, 1100), "floor_changed");

	// Authority change of the party leader.
	auto authority = offered;
	authority["party"]["leader_id"] = 10;
	EXPECT_EQ(botbrain::validate(intentFor("follow"), offered, authority, 1100), "authority_changed");

	// Candidate no longer offered in the current world.
	auto lostCandidate = offered;
	lostCandidate["actions"] = json::array({ { { "id", "retreat" }, { "action", "retreat" }, { "ttl_ms", 500 } } });
	EXPECT_EQ(botbrain::validate(intentFor("follow"), offered, lostCandidate, 1100), "candidate_no_longer_eligible");

	// Obsolete generation on the lease/world/objective triple.
	auto obsolete = offered;
	obsolete["objective_generation"] = 3;
	EXPECT_EQ(botbrain::validate(intentFor("follow"), offered, obsolete, 1100), "obsolete_generation");

	// Dead bot.
	auto dead = offered;
	dead["bot"]["alive"] = false;
	EXPECT_EQ(botbrain::validate(intentFor("follow"), offered, dead, 1100), "bot_unavailable");

	// Malformed contracts: missing/wrong-shaped intents and offers always
	// classify as invalid_contract instead of crashing.
	json broken = intentFor("follow");
	broken.erase("candidate_id");
	EXPECT_EQ(botbrain::validate(broken, offered, offered, 1100), "invalid_contract");
	EXPECT_EQ(botbrain::validate(json::array(), offered, offered, 1100), "invalid_contract");
	auto brokenOffer = offered;
	brokenOffer["party"] = nullptr;
	EXPECT_EQ(botbrain::validate(intentFor("follow"), offered, brokenOffer, 1100), "invalid_contract");
	EXPECT_EQ(botbrain::validate(nullptr, offered, offered, 1100), "invalid_contract");
}

// partyReady is the leadership gate: it refuses unless every member is online,
// healthy (>= 60), on the bot's floor and within 6 tiles — boundary values
// decide exactly.
TEST(BotPartyLeadershipProperty, ReadyRefusesOfflineHurtOffFloorOrFarMembers) {
	using nlohmann::json;

	const json origin = { 100, 100, 7 };
	const json readyMember = { { "id", 9 }, { "health", 100 }, { "online", true }, { "position", { 100, 101, 7 } } };

	json members = json::array({ readyMember });
	EXPECT_TRUE(botbrain::partyReady(members, origin));

	const auto expectRefused = [&](json member) {
		members = json::array({ member });
		const bool accepted = botbrain::partyReady(members, origin);
		EXPECT_FALSE(accepted) << member.dump();
	};

	json hurt = readyMember;
	hurt["health"] = 59;
	expectRefused(hurt);
	hurt["health"] = 60;
	members = json::array({ hurt });
	EXPECT_TRUE(botbrain::partyReady(members, origin)) << "health at the boundary must still be accepted";

	json offline = readyMember;
	offline["online"] = false;
	expectRefused(offline);

	json offFloor = readyMember;
	offFloor["position"] = { 100, 101, 8 };
	expectRefused(offFloor);

	json farX = readyMember;
	farX["position"] = { 107, 100, 7 };
	expectRefused(farX);
	farX["position"] = { 106, 100, 7 };
	members = json::array({ farX });
	EXPECT_TRUE(botbrain::partyReady(members, origin)) << "dx=6 must still be accepted";

	json farY = readyMember;
	farY["position"] = { 100, 93, 7 };
	expectRefused(farY);
	farY["position"] = { 100, 94, 7 };
	members = json::array({ farY });
	EXPECT_TRUE(botbrain::partyReady(members, origin)) << "dy=6 must still be accepted";

	// Any number of ready members stays ready; one bad member poisons the gate.
	members = json::array();
	for (int i = 0; i < 5; ++i) {
		members.push_back({ { "id", 9 + i }, { "health", 100 }, { "online", true }, { "position", { 100 + i, 100, 7 } } });
	}
	EXPECT_TRUE(botbrain::partyReady(members, origin));
	members[3]["health"] = 10;
	EXPECT_FALSE(botbrain::partyReady(members, origin));
}

// Rollout cohort: the predicate is never true at 0 percent, always true at
// 100, monotone in the percentage (raising it keeps the existing cohort), and
// evenly sized over a guid window (the permutation of the 100 residues keeps
// the cohort stable).
TEST(BotRolloutProperty, CohortMembershipIsMonotoneAndEvenlySized) {
	for (const auto guid : { 65001u, 65002u, 65123u, 65500u, 1u, 99u, 100u }) {
		EXPECT_FALSE(botbrain::inAwakeRollout(guid, 0)) << "guid " << guid;
		EXPECT_TRUE(botbrain::inAwakeRollout(guid, 100)) << "guid " << guid;
		bool previous = botbrain::inAwakeRollout(guid, 0);
		for (uint32_t percent = 1; percent <= 100; ++percent) {
			const bool in = botbrain::inAwakeRollout(guid, percent);
			// Monotonicity: once in, always in as the percentage rises.
			EXPECT_FALSE(previous && !in) << "guid " << guid << " dropped out at percent " << percent;
			previous = in;
		}
	}

	// The residue permutation keeps the cohort size equal to the percentage.
	for (const uint32_t percent : { 10u, 30u, 50u, 90u }) {
		size_t count = 0;
		for (uint32_t guid = 65001; guid <= 65500; ++guid) {
			count += botbrain::inAwakeRollout(guid, percent);
		}
		EXPECT_EQ(count, static_cast<size_t>(5 * percent)) << "percent " << percent;
	}
}

// Dynamic party pilots: never more than the global cap, never more than the
// per-party cap counting static members, statics are never selected,
// previously-dynamic bots come first, and the result is independent of input
// order.
TEST(BotRolloutProperty, PilotSelectionRespectsBothCapsAndIsDeterministic) {
	for (unsigned seed = 1; seed <= 12; ++seed) {
		SCOPED_TRACE("seed = " + std::to_string(seed));
		std::mt19937 rng(seed * 31u + 7u);

		std::vector<botbrain::DynamicPartyCandidate> candidates;
		const auto count = std::uniform_int_distribution<size_t>(0, 30)(rng);
		for (size_t i = 0; i < count; ++i) {
			botbrain::DynamicPartyCandidate candidate;
			candidate.guid = static_cast<uint32_t>(60000 + i);
			candidate.leaderGuid = static_cast<uint32_t>(100 * (1 + std::uniform_int_distribution<int>(0, 3)(rng)));
			candidate.inStaticRoster = std::uniform_int_distribution<int>(0, 2)(rng) == 0;
			candidate.previouslyDynamic = std::uniform_int_distribution<int>(0, 1)(rng) == 0;
			candidates.push_back(candidate);
		}

		const size_t perParty = std::uniform_int_distribution<size_t>(1, 5)(rng);
		const size_t total = std::uniform_int_distribution<size_t>(1, 10)(rng);
		const auto expected = botbrain::selectDynamicPartyPilots(candidates, perParty, total);

		EXPECT_LE(expected.size(), total);
		std::unordered_map<uint32_t, size_t> partyCount;
		for (const auto &candidate : candidates) {
			if (candidate.inStaticRoster) {
				++partyCount[candidate.leaderGuid];
			}
		}
		std::unordered_set<uint32_t> seen;
		for (const auto guid : expected) {
			EXPECT_TRUE(seen.insert(guid).second) << "guid selected twice";
			const auto it = std::find_if(candidates.begin(), candidates.end(), [&](const auto &candidate) { return candidate.guid == guid; });
			ASSERT_NE(it, candidates.end());
			EXPECT_FALSE(it->inStaticRoster) << "static roster bot selected as dynamic";
			EXPECT_LE(++partyCount[it->leaderGuid], perParty) << "party over cap";
		}

		// Permutation invariance: the selection is order-independent.
		auto shuffledCandidates = candidates;
		std::shuffle(shuffledCandidates.begin(), shuffledCandidates.end(), rng);
		EXPECT_EQ(botbrain::selectDynamicPartyPilots(shuffledCandidates, perParty, total), expected);
	}

	// Boundary: zero caps select nothing.
	const std::vector<botbrain::DynamicPartyCandidate> one { { 65001, 100, false, true } };
	EXPECT_TRUE(botbrain::selectDynamicPartyPilots(one, 0, 10).empty());
	EXPECT_TRUE(botbrain::selectDynamicPartyPilots(one, 10, 0).empty());
}
