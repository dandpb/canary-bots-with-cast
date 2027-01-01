/**
 * Canary - A free and open-source MMORPG server emulator
 * License: https://github.com/opentibiabr/canary/blob/main/LICENSE
 */

#include "creatures/players/bot/bot_engine_impl.hpp"
#include "creatures/players/bot/bot_brain_travel_catalog.hpp"
#include "creatures/players/bot/bot_potions.hpp"
#include "lua/scripts/scripts.hpp"
#ifndef USE_PRECOMPILED_HEADERS
	#include <charconv>
#endif
#if __has_include("gitmetadata.h")
#include "gitmetadata.h"
#else
#define GIT_HEAD_SHA1 "unknown"
#define GIT_IS_DIRTY 1
#endif

namespace {
	using Json = nlohmann::json;
	botbrain::RetreatWaypoint routePoint(const Waypoint &wp) {
		return { wp.pos.x, wp.pos.y, wp.pos.z, wp.type == WaypointType::TELEPORT };
	}

	// Some patrols end with the rope up to the first floor of travel_from.
	// A retreat can start before that climb. Only bridge the last hunt's
	// uninterrupted plain approach, never an arbitrary nearby floor change.
	std::optional<botbrain::PatrolRope> patrolRopeExit(const HuntScript &hunt, const botbrain::RetreatWaypoint &at,
	                                                  const botbrain::RetreatWaypoint &home, const botnav::ZPortalGraph *portals) {
		const auto &back = hunt.travelFromWaypoints;
		const auto &patrol = hunt.patrolWaypoints;
		if (!portals || back.empty() || patrol.empty() || patrol.size() > botbrain::maxRouteSteps
		    || back.front().pos.z + 1 != at.z || home.z >= at.z) return std::nullopt;
		const auto limit = botbrain::returnPrefix(back, home, routePoint);
		if (!limit) return std::nullopt;
		const auto plain = [](const Waypoint &wp) {
			return !wp.itemId && wp.extraData.empty() && !wp.isWalkOnFc;
		};
		size_t end = patrol.size();
		while (end && patrol[end - 1].type == WaypointType::NODE && plain(patrol[end - 1])
		       && patrol[end - 1].pos.z == back.front().pos.z) --end;
		if (!end) return std::nullopt;
		const auto &rope = patrol[end - 1];
		if (rope.type != WaypointType::ROPE || !plain(rope) || rope.pos.z != at.z) return std::nullopt;
		const auto spot = routePoint(rope);
		bool nearby = botbrain::routeDistance(at, spot) <= 1;
		for (size_t i = end - 1; i && !nearby; --i) {
			const auto &node = patrol[i - 1];
			if (node.type != WaypointType::NODE || node.pos.z != at.z || !plain(node)) break;
			nearby = botbrain::routeDistance(at, routePoint(node)) <= 8;
		}
		if (!nearby) return std::nullopt;
		std::optional<botbrain::PatrolRope> result;
		portals->forEachOnFloorNear(at.z, rope.pos, 0, [&](uint32_t, const botnav::ZPortal &portal) {
			const auto &to = portal.landing;
			const botbrain::RetreatWaypoint landing { to.x, to.y, to.z };
			if (portal.kind == botnav::ZPortalKind::ROPE_SPOT && to.z == back.front().pos.z
			    && botbrain::routeDistance(landing, routePoint(back.front())) <= botbrain::returnAttachDistance) {
				result = botbrain::PatrolRope { spot, landing, limit };
			}
		});
		return result;
	}

	botbrain::HuntRouteCheck inspectHuntRoute(const HuntScript &script, const Position &from, const Position &home,
	                                         const botnav::ZPortalGraph *portals) {
		return botbrain::checkHuntRoute(
			{ from.x, from.y, from.z }, { home.x, home.y, home.z },
			script.travelToWaypoints, script.patrolWaypoints, script.travelFromWaypoints,
			routePoint, [portals](const botbrain::RetreatWaypoint &last, const botbrain::RetreatWaypoint &at) {
				const Position target(at.x, at.y, at.z);
				const auto &tile = g_game().map.getTile(target);
				if (!tile || !tile->getGround()) return false;
				if (last.z == at.z) return true;
				if (!portals) return false;
				// Sample the existing directional index, not a new Dijkstra search per offer.
				// A down-only hole is insufficient evidence for a return trip upstairs.
				const Position source(last.x, last.y, last.z);
				const auto radius = std::clamp(botbrain::routeDistance(last, at) + 8, 16, 80);
				bool crossing = false;
				portals->forEachOnFloorNear(source.z, source, radius, [&](uint32_t, const botnav::ZPortal &portal) {
					if (portal.landing.z == target.z && botnav::zCheb(portal.landing, target) <= radius) crossing = true;
				});
				return crossing;
			});
	}

	std::deque<double> brainTickMicroseconds;
	std::unordered_map<uint32_t, bool> brainPreviousChase;
	struct BrainCombat {
		// Retain one attacked target until the next observation so removal from
		// Game cannot turn "out of sight" into a fabricated kill.
		std::shared_ptr<Creature> target;
		uint32_t defeats = 0;
	};
	std::unordered_map<uint32_t, BrainCombat> brainCombat;
	enum SupplyPhase : uint8_t { ApproachingShop,
		                         WaitingForGreeting,
		                         VerifyingPurchase,
		                         ReturningToParty };

	std::vector<ShopBlock> brainSupplyItems(const std::shared_ptr<Player> &player, const std::shared_ptr<Npc> &npc) {
		std::vector<ShopBlock> chosen;
		bool health = false, mana = false;
		const uint32_t bit = botsupplies::vocBit(player->getVocation()->getBaseId());
		const auto &shop = npc->getShopItemVector(player->getGUID());
		for (auto def = std::rbegin(botsupplies::kPotions); def != std::rend(botsupplies::kPotions); ++def) {
			if (player->getLevel() < def->level || (def->vocMask && !(def->vocMask & bit))
			    || !((def->heals && !health) || (def->restoresMana && !mana))) {
				continue;
			}
			auto item = std::find_if(shop.begin(), shop.end(), [&](const auto &entry) { return entry.itemId == def->id && entry.itemBuyPrice > 0; });
			if (item == shop.end()) {
				continue;
			}
			chosen.push_back(*item);
			health = health || def->heals;
			mana = mana || def->restoresMana;
			if (health && mana) {
				return chosen;
			}
		}
		return {};
	}

	Json brainPartyStatus(const std::shared_ptr<Player> &player) {
		Json status = Json::array();
		auto party = player->getParty();
		if (!party) return status;
		auto add = [&](const std::shared_ptr<Player> &member) {
			if (!member || status.size() >= 20) return;
			const auto at = member->getPosition();
			status.push_back({ { "id", member->getGUID() }, { "health", std::clamp(100 * member->getHealth() / std::max(1, member->getMaxHealth()), 0, 100) },
			                   { "position", { at.x, at.y, at.z } }, { "online", !member->isRemoved() && g_game().getPlayerByID(member->getID()) == member } });
		};
		add(party->getLeader());
		for (const auto &member : party->getMembers()) add(member);
		return status;
	}

	void rememberOutcome(botbrain::Session &session, const std::string &id, const Json &outcome) {
		if (session.outcomes.size() >= 128) {
			Json running;
			if (auto current = session.outcomes.find(session.actionId); current != session.outcomes.end()) {
				running = current->second;
			}
			session.outcomes.clear();
			if (!running.is_null()) {
				session.outcomes[session.actionId] = std::move(running);
			}
		}
		session.outcomes[id] = outcome;
	}
} // namespace

void botbrain::retainTarget(uint32_t guid, const std::shared_ptr<Creature> &target) {
	if (auto combat = brainCombat.find(guid); combat != brainCombat.end()
	    && target && target->getMonster() && target->getHealth() > 0) {
		combat->second.target = target;
	}
}

uint32_t BotEngine::brainPotions(const std::shared_ptr<Player> &player) const {
	uint32_t total = 0;
	const auto bit = botsupplies::vocBit(player->getVocation()->getBaseId());
	for (const auto &item : player->getAllInventoryItems()) {
		for (const auto &potion : botsupplies::kPotions) {
			if (item->getID() == potion.id && player->getLevel() >= potion.level && (!potion.vocMask || (potion.vocMask & bit))) {
				total += Item::countByType(item, -1);
				break;
			}
		}
	}
	return total;
}

bool BotEngine::brainOwns(uint32_t guid) const {
	if (!brain_ || brain_->mode != "active" || botMonoMs() - brain_->heartbeat > 5000
	    || !brain_->hasPilot(guid)) {
		return false;
	}
	auto session = brain_->sessions.find(guid);
	return session != brain_->sessions.end() && (session->second.leader != 0 || brain_->isAutonomous(guid));
}

bool BotEngine::brainCanStartSoloObjective(const BotState &bot) const {
	return (bot.state == BotAIState::IDLE || bot.state == BotAIState::DWELLING)
	    && bot.huntScriptId == 0 && bot.travelDestTownId == 0
	    && !bot.hasWalkTarget && !bot.followingCityRoute && bot.pendingNavDest.empty()
	    && !isRoamingActive(bot.guid) && !s_reclaimToInactive.contains(bot.guid);
}

bool BotEngine::brainRetreat(uint32_t guid) const {
	if (!brainOwns(guid)) {
		return false;
	}
	const auto &session = brain_->sessions.at(guid);
	return !session.actionId.empty() && session.action == "retreat";
}

std::shared_ptr<Creature> BotEngine::brainTarget(BotState &bot) {
	if (!brainOwns(bot.guid)) {
		return nullptr;
	}
	const auto &session = brain_->sessions.at(bot.guid);
	if (!session.target || botMonoMs() > session.targetUntil) {
		return nullptr;
	}
	auto target = g_game().getCreatureByID(session.target);
	if (!target || !target->getMonster() || target->getHealth() <= 0 || target->getPosition().z != bot.currentPos.z
	    || Position::getDiagonalDistance(target->getPosition(), bot.currentPos) > 6) {
		return nullptr;
	}
	return target;
}

std::string BotEngine::brainCommand(const std::string &botName, const std::string &command) {
	// Read-only admin diagnostic. No player or Brain worker is needed to
	// validate the loaded map and authored route from its town temple.
	if (botName == "_global" && command.starts_with("route ")) {
		uint32_t id = 0;
		const auto *end = command.data() + command.size();
		const auto parsed = std::from_chars(command.data() + 6, end, id);
		if (parsed.ec != std::errc() || parsed.ptr != end || !id) return "brain route <script-id>";
		const auto it = std::ranges::find(huntScripts_, id, &HuntScript::id);
		if (it == huntScripts_.end() || !it->enabled || it->isQuest || it->scriptCategory != "hunt") {
			return "Unknown hunt.";
		}
		const auto town = g_game().map.towns.getTown(it->townId);
		if (!town) return "No town.";
		const auto home = town->getTemplePosition();
		const auto start = std::chrono::steady_clock::now();
		const auto check = inspectHuntRoute(*it, home, home, zGraphReady_ ? &zGraph_ : nullptr);
		const auto cost = std::chrono::duration_cast<std::chrono::microseconds>(std::chrono::steady_clock::now() - start);
		return Json({ { "script", id }, { "eligible", check.eligible }, { "reason", check.reason },
		              { "return_steps", check.returnSteps }, { "checks", check.checks }, { "elapsed_us", cost.count() },
		              { "home", { home.x, home.y, home.z } } }).dump();
	}
	if (command == "refresh_helpers" && botName == "_global") {
		auto &scripts = g_scripts().getScriptInterface();
		auto *state = scripts.getLuaState();
		lua_getglobal(state, "BotSystem");
		bool reloading = false;
		if (lua_istable(state, -1)) {
			lua_getfield(state, -1, "_reloadInProgress");
			reloading = lua_toboolean(state, -1);
			lua_pop(state, 1);
		}
		lua_pop(state, 1);
		if (reloading) return "Wait for the bot reload to finish before refreshing its helper.";
		return scripts.loadFile("data/scripts/lib/bot_system.lua", "bot_system.lua") == 0
			? "Bot reload helper refreshed. No gameplay scripts or global reload settings changed."
			: "Bot reload helper could not be refreshed.";
	}
	if (command == "reload") {
		if (brain_) {
			for (const auto guid : brain_->allPilots()) {
				if (auto bot = getBotState(guid)) {
					finishBrain(*bot, "cancelled", "controller_reloaded");
				}
			}
		}
		brain_.reset();
		brainConfigured_ = false;
		return "Brain configuration will be reloaded next tick.";
	}
	if (!brain_ || !brain_->channel) {
		return "Brain disabled; native behavior is active.";
	}
	if (command == "status") {
		auto timings = std::vector<double>(brainTickMicroseconds.begin(), brainTickMicroseconds.end());
		std::sort(timings.begin(), timings.end());
		const double p95 = timings.empty() ? 0.0 : timings[std::min(timings.size() - 1, timings.size() * 95 / 100)];
		Json sessions = Json::array();
		for (const auto &[guid, session] : brain_->sessions) {
			auto leader = g_game().getPlayerByGUID(session.leader, false);
			auto shop = session.shop ? g_game().getCreatureByID(session.shop) : nullptr;
			auto bot = getBotState(guid);
			auto player = bot ? bot->getPlayer() : nullptr;
			sessions.push_back({ { "bot", guid }, { "leader", session.leader }, { "leader_creature_id", leader ? leader->getID() : 0 },
				{ "objective", session.action }, { "running", !session.actionId.empty() }, { "script", session.script }, { "waypoint", session.waypoint },
				{ "shop", shop ? shop->getName() : "" }, { "supply_phase", session.supplyStep }, { "home", session.home },
				{ "walk_queue", player ? player->listWalkDir.size() : 0 }, { "pending_walk_pause", bot ? bot->pendingWalkPauseEventId : 0 },
				{ "floor_change", bot ? static_cast<int>(bot->fcState) : 0 } });
		}
		return Json({
			{ "version", 1 },
			{ "mode", brain_->mode },
			{ "world", brain_->world },
			{ "worker_alive", botMonoMs() - brain_->heartbeat <= 5000 },
			{ "roster", brain_->roster },
			{ "dynamic_human_party", brain_->humanPartyDynamic },
			{ "max_human_party_bots", brain_->maxHumanPartyBots },
			{ "dynamic_party_roster", brain_->dynamicPartyRoster },
			{ "awake_autonomy", brain_->awakeAutonomy },
			{ "awake_autonomy_percent", brain_->awakeAutonomyPercent },
			{ "max_awake_bots", brain_->maxAwakeBots },
			{ "awake_roster", brain_->awakeRoster },
			{ "autonomous_native_fallback", brain_->autonomousNativeFallback },
			{ "sessions", sessions },
			{ "bridge_tick_p95_us", p95 },
			{ "bridge_tick_samples", timings.size() }
		}).dump();
	}
	if (command == "disable") {
		for (const auto guid : brain_->allPilots()) {
			auto bot = getBotState(guid);
			if (bot && (botName == "_global" || bot->name == botName)) {
				finishBrain(*bot, "cancelled", "operator_disabled");
				if (brain_->awakeAutonomy && botName != "_global") {
					brain_->awakeExcluded.insert(guid);
				}
			}
		}
		if (botName == "_global") {
			brain_.reset();
			return "Brain disabled; native behavior retained.";
		}
		auto removeByName = [&](std::vector<uint32_t> &target) {
			target.erase(std::remove_if(target.begin(), target.end(), [&](uint32_t guid) {
				auto bot = getBotState(guid);
				return bot && bot->name == botName;
			}), target.end());
		};
		removeByName(brain_->roster);
		removeByName(brain_->dynamicPartyRoster);
		return "Selected companion returned to native behavior.";
	}
	if (command.rfind("chat ", 0) == 0) {
		const auto separator = command.find(' ', 5);
		if (separator == std::string::npos || command.size() - separator > 1025) {
			return "Mensagem invalida.";
		}
		try {
			const auto sender = static_cast<uint32_t>(std::stoul(command.substr(5, separator - 5)));
			auto player = g_game().getPlayerByID(sender);
			if (!player || player->isBotPlayer()) {
				return "Entre em uma party com um companheiro inteligente.";
			}
			std::vector<botbrain::PartyChatMember> partyMembers;
			if (auto party = player->getParty()) {
				for (const auto guid : brain_->allPilots()) {
					auto bot = getBotState(guid);
					auto memberPlayer = bot ? bot->getPlayer() : nullptr;
					if (bot && memberPlayer && memberPlayer->getParty() == party) {
						partyMembers.push_back({ guid, bot->name, getBaseVocation(bot->vocationId) });
					}
				}
			}
			if (!partyMembers.empty()) {
				const auto routed = botbrain::routePartyBrainChat(command.substr(separator + 1), partyMembers);
				if (routed.recipients.empty()) {
					return "Nenhum companheiro dessa vocacao esta na sua party.";
				}
				size_t delivered = 0;
				for (const auto guid : routed.recipients) {
					if (brainMessage(guid, sender, routed.message, BrainMessageSource::SlashCommand)) {
						++delivered;
					}
				}
				if (delivered == 1) {
					return "Mensagem enviada ao companheiro.";
				}
				if (delivered > 1) {
					return "Mensagem enviada a " + std::to_string(delivered) + " companheiros.";
				}
				return "Nenhum companheiro inteligente disponivel.";
			}
			if (brain_->autonomous && brainMessage(brain_->autonomous, sender, command.substr(separator + 1), BrainMessageSource::SlashCommand)) {
				return "Mensagem enviada ao bot explorador.";
			}
			return "Nenhum companheiro inteligente disponivel.";
		} catch (const std::exception &) {
			return "Mensagem invalida.";
		}
	}
	return "Brain commands: status, reload, disable.";
}

std::shared_ptr<Npc> BotEngine::brainShop(BotState &bot) {
	auto &session = brain_->sessions[bot.guid];
	if (session.shop) {
		auto creature = g_game().getCreatureByID(session.shop);
		if (creature && creature->getNpc()) {
			return creature->getNpc();
		}
	}
	if (botMonoMs() - session.lastShopScan < 30000) {
		return nullptr;
	}
	session.lastShopScan = botMonoMs();
	int32_t best = 250;
	std::shared_ptr<Npc> chosen;
	for (const auto &npc : g_game().getNpcs()) {
		if (!npc || npc->getCurrency() != ITEM_GOLD_COIN || npc->getPosition().z != bot.currentPos.z) {
			continue;
		}
		const int32_t distance = Position::getDiagonalDistance(bot.currentPos, npc->getPosition());
		if (distance >= best) {
			continue;
		}
		if (brainSupplyItems(bot.getPlayer(), npc).empty()) {
			continue;
		}
		Position stand;
		bool fallback = false;
		if (!resolveNpcApproach(bot, npc->getName(), stand, fallback)) {
			continue;
		}
		best = distance;
		chosen = npc;
	}
	if (chosen) {
		session.shop = chosen->getID();
	}
	return chosen;
}

// Share live eligibility between local offers, arrival checks and the
// destination preview. Never reserve a hunt while the explorer is at sea.
bool BotEngine::brainHuntReachable(const HuntScript &script, const Position &position, uint32_t guid) {
	if (activeHunts_.count(script.id) || (!script.spawnGroup.empty() && activeSpawnGroups_.count(script.spawnGroup))
	    || isScriptPlayerClaimed(script.id, script.spawnGroup) || isScriptHuntRepelled(script)
	    || brain_->sessions.at(guid).failedRoutes.blocked(script.id, botMonoMs())) return false;
	const auto &entry = script.travelToWaypoints.empty() ? script.patrolWaypoints.front() : script.travelToWaypoints.front();
	const auto distance = Position::getDiagonalDistance(entry.pos, position);
	const auto floors = std::abs(static_cast<int>(entry.pos.z) - static_cast<int>(position.z));
	if (floors > 1 || distance > (floors == 0 ? 200 : 120)) return false;
	const auto town = g_game().map.towns.getTown(script.townId);
	return town && inspectHuntRoute(script, position, town->getTemplePosition(), zGraphReady_ ? &zGraph_ : nullptr).eligible;
}

uint32_t BotEngine::brainAvailableHunts(BotState &bot) {
	const auto player = bot.getPlayer();
	if (!player || player->getParty() || player->getHealth() * 100LL < player->getMaxHealth() * 80LL
	    || brainPotions(player) < 10 || !brainCanStartSoloObjective(bot)) return 0;
	const uint32_t level = player->getLevel();
	const auto mask = 1U << (getBaseVocation(bot.vocationId) - 1);
	return static_cast<uint32_t>(std::count_if(huntScripts_.begin(), huntScripts_.end(), [&](const HuntScript &script) {
		return script.townId == bot.townId && botbrain::compatibleHunt(script, level, level, mask)
		    && brainHuntReachable(script, player->getPosition(), bot.guid);
	}));
}

Json BotEngine::observeBrain(BotState &bot) {
	auto player = bot.getPlayer();
	if (!player) {
		return Json();
	}
	auto &session = brain_->sessions[bot.guid];
	auto party = player->getParty();
	auto leader = party ? party->getLeader() : nullptr;
	if (leader && leader->getHealth() <= 0) {
		finishBrain(bot, "failed", "party_death");
	}
	const auto onlineHuman = [](const std::shared_ptr<Player> &member) {
		return member && !member->isBotPlayer() && member->getHealth() > 0
		    && g_game().getPlayerByID(member->getID()) == member;
	};
	if (party && brain_->autonomous == bot.guid && brainOwns(bot.guid)) {
		bool hasHuman = onlineHuman(leader);
		for (const auto &member : party->getMembers()) hasHuman = hasHuman || onlineHuman(member);
		if (!hasHuman) {
			// A fallback/native recruitment may predate the worker lease. The
			// explorer must regain solo ownership when that lease returns.
			if (bot.partyHuntId) dissolvePartyHunt(bot.partyHuntId, "brain_autonomy");
			exitPartyMode(bot);
			party = player->getParty();
			leader = party ? party->getLeader() : nullptr;
		}
	}
	// Invitations join the Canary party before the native rendezvous finishes.
	// Leave that travel/assembly in charge until the companion can execute PARTY goals.
	if (leader && (leader->isBotPlayer() || leader->isRemoved() || leader->getHealth() <= 0
	               || g_game().getPlayerByID(leader->getID()) != leader || bot.state != BotAIState::PARTY)) {
		leader = nullptr;
	}
	const bool awakePilot = brain_->isAwakePilot(bot.guid);
	const bool autonomous = brain_->autonomous == bot.guid || (awakePilot && !party);
	const bool solo = autonomous && !party;
	const auto now = botMonoMs();
	const bool travelEnabled = solo && brain_->keepsExplorerPlaying(bot.guid) && brain_->travelV1
	                           && now - brain_->heartbeat <= 5000 && bot.townId != 0;
	const bool soloCanStart = solo && (!brain_->usesNativeFallback(bot.guid) || !session.actionId.empty() || brainCanStartSoloObjective(bot));
	const uint32_t leaderGuid = leader ? leader->getGUID() : 0;
	if (session.leader != leaderGuid) {
		finishBrain(bot, "cancelled", "authority_changed");
		session.leader = leaderGuid;
		++session.generation;
		session.offers.clear();
	}
	if (!leader && party && bot.state == BotAIState::PARTY && bot.partyHuntId == 0) {
		bool humanRemains = onlineHuman(party->getLeader());
		for (const auto &member : party->getMembers()) {
			humanRemains = humanRemains || onlineHuman(member);
		}
		if (!humanRemains) {
			// Party retains Player references after death/logout. Drain this here,
			// before the proximity gate can skip native PARTY ticks without humans.
			exitPartyMode(bot);
		}
	}
	session.lease = brain_->world + ":" + std::to_string(bot.guid) + ":" + std::to_string(session.generation);
	if (awakePilot) {
		session.lease += ":" + std::to_string(session.awakeEpoch);
	}
	const auto position = player->getPosition();
	const int health = std::clamp(100 * player->getHealth() / std::max(1, player->getMaxHealth()), 0, 100);
	const int mana = std::clamp<int>(100 * player->getMana() / std::max<uint32_t>(1, player->getMaxMana()), 0, 100);
	const uint32_t potions = brainPotions(player);
	bool partyHasKnight = leader && getBaseVocation(leader->getVocationId()) == 4;
	if (party) {
		for (const auto &member : party->getMembers()) {
			partyHasKnight = partyHasKnight || getBaseVocation(member->getVocationId()) == 4;
		}
	}
	Json actions = Json::array();
	auto add = [&](const std::string &id, const std::string &action, const std::string &description, int ttl = 5000) {
		if (actions.size() >= 32) {
			return;
		}
		actions.push_back({ { "id", id }, { "action", action }, { "description", description }, { "ttl_ms", ttl } });
	};
	add("continue", "continue", "Continue the current useful objective", 1500);
	Json partyState = nullptr;
	if (solo && !soloCanStart) {
		add("hold", "hold", "Hold position briefly while retaining combat and healing");
	}
	if (leader || soloCanStart) {
		uint32_t minimumLevel = leader ? std::min(player->getLevel(), leader->getLevel()) : player->getLevel();
		uint32_t maximumLevel = leader ? std::max(player->getLevel(), leader->getLevel()) : player->getLevel();
		uint32_t partyVocationMask = 1U << (getBaseVocation(bot.vocationId) - 1);
		Json members = Json::array();
		if (leader) {
			members.push_back(leaderGuid);
			partyVocationMask |= 1U << (getBaseVocation(leader->getVocationId()) - 1);
		}
		if (leader) for (const auto &member : party->getMembers()) {
			minimumLevel = std::min(minimumLevel, member->getLevel());
			maximumLevel = std::max(maximumLevel, member->getLevel());
			partyVocationMask |= 1U << (getBaseVocation(member->getVocationId()) - 1);
			if (members.size() < 20) {
				members.push_back(member->getGUID());
			}
		}
		const auto memberStatus = brainPartyStatus(player);
		if (leader) partyState = { { "leader_id", leaderGuid }, { "members", members }, { "status", memberStatus } };
		if (leader) add("follow", "follow", "Follow and support the human party leader");
		add("hold", "hold", "Hold position briefly while retaining combat and healing");
		const uint32_t currentTownId = findNearestTown(position);
		const auto homeTown = solo ? g_game().map.towns.getTown(currentTownId) : nullptr;
		const auto homePosition = homeTown ? homeTown->getTemplePosition() : position;
		const auto homeCheckTile = player->getTile();
		if (!solo || (homeTown && botbrain::offerSoloRetreat(
		                 { position.x, position.y, position.z }, { homePosition.x, homePosition.y, homePosition.z },
		                 homeCheckTile && homeCheckTile->hasFlag(TILESTATE_PROTECTIONZONE), health, awakePilot))) {
			add("retreat", "retreat", "Disengage and return to the leader or town temple for the next activity", 1500);
		}
		if (health >= 80) {
			if (potions < 40 && session.action != "resupply" && !player->isPzLocked() && brainShop(bot)) {
				add("resupply", "resupply", "Walk to the town shop to replenish supplies and return");
			}
			const uint32_t minHuntPotions = leader ? (player->getLevel() < 30 ? 1U : (player->getLevel() < 60 ? 5U : 10U)) : 10U;
			bool partyHasOtherGuide = false;
			if (leader) {
				for (const auto otherGuid : brain_->allPilots()) {
					if (otherGuid == bot.guid) {
						continue;
					}
					const auto other = brain_->sessions.find(otherGuid);
					if (other != brain_->sessions.end() && other->second.leader == leaderGuid
					    && !other->second.actionId.empty() && other->second.action == "hunt") {
						partyHasOtherGuide = true;
						break;
					}
				}
			}
			if (potions >= minHuntPotions && !partyHasOtherGuide && botbrain::partyReady(memberStatus, { position.x, position.y, position.z })) {
				const uint32_t effectiveVocMask = leader ? partyVocationMask : (1U << (getBaseVocation(bot.vocationId) - 1));
				for (const auto &script : huntScripts_) {
					if (actions.size() >= 24) {
						break;
					}
					const bool matchingTown = script.townId == bot.townId || (currentTownId != 0 && script.townId == currentTownId);
					if (!matchingTown || !botbrain::compatibleHunt(script, minimumLevel, maximumLevel, effectiveVocMask)
					    || !brainHuntReachable(script, position, bot.guid)) continue;
					const auto &entry = script.travelToWaypoints.empty() ? script.patrolWaypoints.front() : script.travelToWaypoints.front();
					const int32_t entryDist = Position::getDiagonalDistance(entry.pos, position);
					add(
						"hunt:" + std::to_string(script.id),
						"hunt",
						botbrain::formatHuntDescription(
							script.name,
							script.levelMin,
							script.levelMax,
							entryDist,
							entry.pos.z,
							position.z,
							script.targetNames
						)
					);
				}
			}
		}
	}
	Json nearby = Json::array();
	for (const auto &entity : Spectators().find<Monster>(position, false, 7, 7, 5, 5)) {
		if (nearby.size() >= 12) {
			break;
		}
		auto monster = entity->getMonster();
		if (!monster || monster->getHealth() <= 0) {
			continue;
		}
		const auto at = monster->getPosition();
		nearby.push_back({ { "id", monster->getID() }, { "name", monster->getName() }, { "position", { at.x, at.y, at.z } } });
		if (!awakePilot && (leader || solo) && (getBaseVocation(bot.vocationId) == 4 || !partyHasKnight) && health >= 40 && at.z == position.z && Position::getDiagonalDistance(position, at) <= 6) {
			add("target:" + std::to_string(monster->getID()), "target", "Prioritize visible monster " + monster->getName(), 1000);
		}
	}
	// Briefly defer native rerolls for a live worker. If it declines, let the
	// regular activity engine run between offer windows. Rebuild on acceptance
	// too, since destination reservations can change after publication.
	if (travelEnabled && soloCanStart && health >= 80 && potions >= 10 && nearby.empty()
	    && (now < session.travelOfferUntil || now >= session.nextTravelOffer)
	    && brainTravelReady(bot) && findNearestTown(position) == bot.townId) {
		const auto mask = 1U << (getBaseVocation(bot.vocationId) - 1);
		const auto destinations = botbrain::huntDestinations(
			huntScripts_, bot.townId, player->getLevel(), mask,
			[&](uint32_t town) { return canBrainTravel(bot, town); },
			[&](const HuntScript &script) {
				const auto town = g_game().map.towns.getTown(script.townId);
				return town && brainHuntReachable(script, town->getTemplePosition(), bot.guid);
			});
		if (now >= session.nextTravelOffer) {
			session.nextTravelOffer = now + 15000;
			session.travelOfferUntil = destinations.empty() ? 0 : now + 3000;
		}
		for (const auto &destination : destinations) {
			const auto town = g_game().map.towns.getTown(destination.townId);
			add("travel:" + std::to_string(destination.townId), "travel",
			    fmt::format("Sail to {} for {} compatible hunts", town->getName(), destination.huntOptions), 1500);
		}
	}
	session.danger = std::max(session.danger, 1.0 - health / 100.0);
	auto snapshot = botbrain::observation(brain_->world, ++session.sequence, botMonoMs(), session.lease, session.generation, brain_->mode,
		botbrain::observationBot(bot.guid, bot.name, player->getLevel(), bot.vocationId, botStateName(bot.state), { position.x, position.y, position.z },
			health, mana, potions, player->getExperience(), player->getHealth() > 0, session.action, !session.actionId.empty(),
			brainCombat.count(bot.guid) ? brainCombat.at(bot.guid).defeats : 0),
		partyState, autonomous, actions, nearby, session.messages);
	if (travelEnabled) snapshot["bot"]["town_id"] = bot.townId;
	return snapshot;
}

void BotEngine::finishBrain(BotState &bot, const std::string &status, const std::string &reason) {
	if (!brain_) {
		return;
	}
	auto &session = brain_->sessions[bot.guid];
	if (!session.actionId.empty()) {
		auto player = bot.getPlayer();
		if (auto previous = brainPreviousChase.find(bot.guid); previous != brainPreviousChase.end()) {
			if (player) {
				player->setChaseMode(previous->second);
			}
			brainPreviousChase.erase(previous);
		}
		if (player && (session.action == "hunt" || session.action == "resupply" || session.action == "hold" || session.action == "retreat" || session.action == "follow")) {
			player->listWalkDir.clear();
			player->stopEventWalk();
		}
		if (session.action == "resupply" || session.action == "retreat" || session.action == "hunt") {
			clearPlannerWalk(bot.guid);
			resetFloorChange(bot);
		}
		releaseNpcApproach(bot.guid);
		const auto finishedAt = botMonoMs();
		const auto elapsedMs = std::max<int64_t>(0, finishedAt - session.started);
		const double elapsed = elapsedMs / 1000.0;
		if (session.action == "hunt" || session.action == "retreat") {
			if (status == "failed" && (reason == "route_unavailable" || reason == "floor_route_unavailable"
			                           || reason == "return_route_unavailable")) {
				session.failedRoutes.record(session.lastHuntScript, finishedAt);
			}
			g_logger().info("[BRAIN_ROUTE] guid={} action={} script={} result={} reason={} elapsed_ms={} from=({},{},{}) home=({},{},{})",
			                bot.guid, session.action, session.lastHuntScript, status, reason, elapsedMs,
			                bot.currentPos.x, bot.currentPos.y, bot.currentPos.z, session.home[0], session.home[1], session.home[2]);
		}
		const double xp = player && player->getExperience() >= session.xp ? player->getExperience() - session.xp : 0;
		const auto potionDelta = player ? static_cast<int64_t>(brainPotions(player)) - session.potions : 0;
		auto leader = player && player->getParty() ? player->getParty()->getLeader() : nullptr;
		const double distance = player && leader ? Position::getDiagonalDistance(player->getPosition(), leader->getPosition()) : 0;
		auto outcome = botbrain::outcome(brain_->world, bot.guid, session.actionId, status, reason, { { "elapsed_seconds", elapsed }, { "level", player ? player->getLevel() : 1 }, { "party_size", player && player->getParty() ? player->getParty()->getMemberCount() + 1 : 1 }, { "xp_delta", xp }, { "defeats_delta", brainCombat.count(bot.guid) ? brainCombat.at(bot.guid).defeats : 0 }, { "supply_delta", potionDelta }, { "party_distance", distance }, { "progress", status == "completed" ? 1.0 : 0.0 }, { "danger", session.danger }, { "deaths", reason == "death" || reason == "party_death" ? 1.0 : 0.0 } });
		if (session.action == "retreat" && player && !player->getParty() && brain_->isAutonomous(bot.guid)) {
			const auto &at = player->getPosition();
			const auto tile = player->getTile();
			auto &metrics = outcome["metrics"];
			metrics["retreat_arrived"] = status == "completed" && reason == "temple_reached" ? 1 : 0;
			metrics["retreat_protected"] = tile && tile->hasFlag(TILESTATE_PROTECTIONZONE) ? 1 : 0;
			metrics["retreat_exit_crossed"] = session.retreatExit.crossed() ? 1 : 0;
			metrics["retreat_x"] = at.x;
			metrics["retreat_y"] = at.y;
			metrics["retreat_z"] = at.z;
			metrics["temple_x"] = session.home[0];
			metrics["temple_y"] = session.home[1];
			metrics["temple_z"] = session.home[2];
		}
		if (session.action == "travel") {
			auto &metrics = outcome["metrics"];
			metrics["travel_origin"] = session.travelOrigin;
			metrics["travel_destination"] = session.travelTown;
			const bool arrived = status == "completed" && reason == "travel_arrived" && session.travelTown == bot.townId;
			endBrainTravel(bot);
			const uint32_t options = arrived ? brainAvailableHunts(bot) : 0;
			metrics["hunt_options"] = options;
			if (status == "completed") {
				outcome["status"] = options ? "completed" : "failed";
				outcome["reason"] = options ? "hunt_available" : "hunt_unavailable";
				metrics["progress"] = options ? 1.0 : 0.0;
			}
			// Leave a decision slot to choose the hunt on arrival.
			session.travelOfferUntil = options ? finishedAt + 3000 : 0;
			session.nextTravelOffer = finishedAt + 15000;
		}
		rememberOutcome(session, session.actionId, outcome);
		brain_->channel->send(outcome);
	}
	if (session.script != 0) {
		if (auto reservation = activeHunts_.find(session.script); reservation != activeHunts_.end() && reservation->second == bot.guid) {
			activeHunts_.erase(reservation);
		}
		for (const auto &script : huntScripts_) {
			if (script.id == session.script && !script.spawnGroup.empty()) {
				auto group = activeSpawnGroups_.find(script.spawnGroup);
				if (group != activeSpawnGroups_.end() && group->second == bot.guid) {
					activeSpawnGroups_.erase(group);
				}
			}
		}
	}
	brainCombat.erase(bot.guid);
	session.actionId.clear();
	session.action = "follow";
	session.script = 0;
	session.waypoint = 0;
	session.retreatScript = 0;
	session.retreatWaypoint = 0;
	session.retreatLimit = 0;
	session.alternateHome.reset();
	session.failedArrival.reset();
	session.retreatExit = {};
	session.patrolRope.reset();
	session.farmine = {};
	session.summit = {};
	session.recovery = {};
	session.retreatProgress = {};
	session.triedHuntDetour = false;
	session.skipped = 0;
}

bool BotEngine::brainMessage(uint32_t guid, uint32_t sender, const std::string &text, BrainMessageSource source) {
	if (!brain_ || !brain_->channel || !brain_->hasPilot(guid) || brain_->isAwakePilot(guid)) {
		return false;
	}
	auto bot = getBotState(guid);
	auto player = g_game().getPlayerByID(sender);
	if (!bot || !player || player->isBotPlayer() || text.empty() || text.size() > 1024) {
		return false;
	}
	const std::string utf8Text = botbrain::latin1ToUtf8(text);
	if (utf8Text.empty() || utf8Text.size() > 1024) {
		return false;
	}
	if (brain_->mode == "active" && botMonoMs() - brain_->heartbeat > 5000) {
		return false;
	}
	if (bot->hibernated && !wakeBot(guid)) {
		return false;
	}
	auto &session = brain_->sessions[guid];
	auto party = player->getParty();
	const bool leaderOrder = party && party->getLeader() == player && bot->getPlayer() && bot->getPlayer()->getParty() == party;
	if (!leaderOrder && botMonoMs() - session.lastMessage < 2000) {
		return brain_->mode == "active";
	}
	session.lastMessage = botMonoMs();
	if (session.messages.size() >= 8) {
		session.messages.erase(session.messages.begin());
	}
	session.messages.push_back({ { "id", brain_->world + ":" + std::to_string(++brain_->messageSequence) },
	                             { "player_id", player->getGUID() },
	                             { "text", utf8Text },
	                             { "channel", source == BrainMessageSource::SlashCommand ? "brain" : "pm" } });
	return brain_->mode == "active";
}

void BotEngine::refreshAwakeBrainPilots(int64_t now) {
	const bool workerAlive = now - brain_->heartbeat <= 5000;
	while (!brain_->releasedAwakeSessions.empty() && now - brain_->releasedAwakeSessions.front().releasedAt > 60000) {
		brain_->releasedAwakeSessions.pop_front();
	}
	const auto awakeAndSolo = [](const BotState &bot) {
		const auto player = bot.getPlayer();
		return bot.active && !bot.hibernated && player && player->getHealth() > 0
		    && !player->getParty() && bot.partyHuntId == 0 && !s_rvMember.contains(bot.guid);
	};
	std::erase_if(brain_->awakeRoster, [&](uint32_t guid) {
		auto *bot = getBotState(guid);
		auto &session = brain_->sessions.at(guid);
		const bool running = !session.actionId.empty();
		if (workerAlive && bot && awakeAndSolo(*bot) && !brain_->awakeExcluded.contains(guid)
		    && (running || (now - session.awakeAdmittedAt < 20000 && brainCanStartSoloObjective(*bot)))) {
			return false;
		}
		if (bot && running) {
			finishBrain(*bot, "cancelled", workerAlive ? "awake_pilot_released" : "worker_unavailable");
		}
		session.delivery.publish(*brain_->channel, botbrain::telemetry(brain_->world, guid, ++session.telemetrySequence, now, session.deaths, "unavailable"));
		if (!session.outcomes.empty()) {
			brain_->releasedAwakeSessions.push_back({ guid, now, std::move(session.outcomes) });
		}
		brain_->sessions.erase(guid);
		brainCombat.erase(guid);
		return true;
	});
	if (!workerAlive || brain_->awakeRoster.size() >= brain_->maxAwakeBots || now - brain_->lastAwakeAdmission < 1000) {
		return;
	}
	brain_->lastAwakeAdmission = now;
	// Advance by GUID, wrapping after the last eligible bot. A failed attempt
	// or an empty offer window gives the next bot a turn.
	uint32_t first = 0, next = 0;
	for (const auto &bot : bots_) {
		if (!botbrain::inAwakeRollout(bot.guid, brain_->awakeAutonomyPercent)
		    || brain_->hasPilot(bot.guid) || brain_->awakeExcluded.contains(bot.guid)
		    || !brainCanStartSoloObjective(bot) || !awakeAndSolo(bot)) {
			continue;
		}
		if (first == 0 || bot.guid < first) first = bot.guid;
		if (bot.guid > brain_->awakeCursor && (next == 0 || bot.guid < next)) next = bot.guid;
	}
	const auto guid = next != 0 ? next : first;
	if (guid != 0) {
		brain_->awakeCursor = guid;
		brain_->awakeRoster.push_back(guid);
		auto &session = brain_->sessions[guid];
		session.awakeEpoch = ++brain_->awakeEpoch;
		session.awakeAdmittedAt = now;
	}
}

void BotEngine::tickBrain() {
	if (!brainConfigured_) {
		brainConfigured_ = true;
		try {
			brain_ = std::make_unique<botbrain::Runtime>();
			if (brain_->channel && (brain_->awakeAutonomy || brain_->autonomousNativeFallback)) {
				g_logger().info("[Brain] awake_autonomy={} awake_autonomy_percent={} max_awake_bots={} autonomous_bot={} autonomous_native_fallback={}",
					brain_->awakeAutonomy, brain_->awakeAutonomyPercent, brain_->maxAwakeBots, brain_->autonomous, brain_->autonomousNativeFallback);
			}
		} catch (const std::exception &) {
			g_logger().error("[Brain] Invalid configuration or unavailable private socket; native AI retained");
		}
	}
	if (!brain_ || !brain_->channel) {
		return;
	}
	const auto processingStarted = std::chrono::steady_clock::now();
	const auto now = botMonoMs();
	const auto packets = brain_->channel->receive();
	// Consume queued heartbeats before evaluating leases. A busy dispatcher may
	// resume after five seconds even though the independent worker stayed alive.
	for (const auto &packet : packets) {
		if (packet.is_object() && packet.value("version", Json()) == 1
		    && packet.value("world", Json()) == brain_->world && packet.value("type", Json()) == "heartbeat") {
			brain_->heartbeat = now;
			brain_->travelV1 = packet.contains("travel_v1") && packet.at("travel_v1") == true;
		}
	}
	if (brain_->awakeAutonomy && brain_->awakeAutonomyPercent > 0) {
		refreshAwakeBrainPilots(now);
	}
	if (brain_->humanPartyDynamic) {
		std::vector<botbrain::DynamicPartyCandidate> candidates;
		for (const auto &bot : bots_) {
			if (!bot.active || bot.hibernated || bot.state != BotAIState::PARTY) {
				continue;
			}
			auto memberPlayer = bot.getPlayer();
			if (!memberPlayer || memberPlayer->getHealth() <= 0) {
				continue;
			}
			auto party = memberPlayer->getParty();
			auto leader = party ? party->getLeader() : nullptr;
			if (!leader || leader->isBotPlayer() || leader->isRemoved() || leader->getHealth() <= 0
			    || g_game().getPlayerByID(leader->getID()) != leader) {
				continue;
			}
			const bool inStatic = std::find(brain_->roster.begin(), brain_->roster.end(), bot.guid) != brain_->roster.end();
			const bool prevDynamic = std::find(brain_->dynamicPartyRoster.begin(), brain_->dynamicPartyRoster.end(), bot.guid) != brain_->dynamicPartyRoster.end();
			candidates.push_back({ bot.guid, leader->getGUID(), inStatic, prevDynamic });
		}
		auto nextDynamic = botbrain::selectDynamicPartyPilots(candidates, brain_->maxHumanPartyBots, brain_->maxHumanPartyBots);
		for (const auto oldGuid : brain_->dynamicPartyRoster) {
			if (std::find(nextDynamic.begin(), nextDynamic.end(), oldGuid) == nextDynamic.end()) {
				if (auto bot = getBotState(oldGuid)) {
					finishBrain(*bot, "cancelled", "party_left");
				}
				brain_->sessions.erase(oldGuid);
				brainCombat.erase(oldGuid);
			}
		}
		brain_->dynamicPartyRoster = std::move(nextDynamic);
	}
	brain_->beginTelemetryTick();
	if (now - brain_->lastHello >= 1000) {
		brain_->lastHello = now;
		brain_->channel->send({ { "version", 1 }, { "type", "hello" }, { "world", brain_->world }, { "capabilities", { { "lifecycle_telemetry", 1 }, { "telemetry_delivery", 1 }, { "telemetry_admission", 1 }, { "telemetry_fence", 1 }, { "keep_awake", brain_->keepAwake } } } });
	}
	unsigned awakePublished = 0;
	for (const auto guid : brain_->allPilots()) {
		auto bot = getBotState(guid);
		if (!bot) {
			auto existing = brain_->sessions.find(guid);
			if (existing != brain_->sessions.end() && !existing->second.admission.is_null() && !existing->second.unavailableReported) {
				auto &session = existing->second;
				session.unavailableReported = true;
				session.delivery.publish(*brain_->channel, botbrain::telemetry(brain_->world, guid, ++session.telemetrySequence, now, session.deaths, "unavailable"));
			}
			continue;
		}
		auto &session = brain_->sessions[guid];
		const bool awakePilot = brain_->isAwakePilot(guid);
		auto player = bot->getPlayer();
		if (guid == brain_->autonomous && bot->active && bot->hibernated && now - session.lastPublish >= 5000
		    && (brain_->keepsExplorerPlaying(guid) || brainOwns(guid) || (brain_->keepAwake && now - brain_->heartbeat <= 5000))) {
			session.lastPublish = now;
			wakeBot(guid);
			player = bot->getPlayer();
		}
		if (!awakePilot && now - session.lastTelemetry >= 1000) {
			session.lastTelemetry = now;
			const std::string phase = bot->hibernated ? "hibernated" : !player || !bot->active ? "unavailable" : player->getHealth() <= 0 ? "dead" : "alive";
			session.delivery.publish(*brain_->channel, botbrain::telemetry(brain_->world, guid, ++session.telemetrySequence, now, session.deaths, phase, brainOwns(guid)));
		}
		if (!player || !bot->active || bot->hibernated || player->getHealth() <= 0) {
			finishBrain(*bot, player && player->getHealth() <= 0 ? "failed" : "cancelled", player && player->getHealth() <= 0 ? "death" : "unavailable");
			continue;
		}
		bot->cachedLevel = player->getLevel();
		if (!session.actionId.empty() && session.action == "hunt") {
			auto &combat = brainCombat[guid];
			if (combat.target && combat.target->getHealth() <= 0) {
				++combat.defeats;
				combat.target.reset();
			}
			auto target = player->getAttackedCreature();
			if (target && target->getMonster() && target->getHealth() > 0) combat.target = target;
			const auto duration = brain_->isAutonomous(guid) && !player->getParty() ? 300000 : 900000;
			if (now - session.started >= duration) {
				finishBrain(*bot, combat.defeats > 0 ? "completed" : "failed", combat.defeats > 0 ? "hunt_progress" : "no_confirmed_combat_progress");
			}
		}
		if (now - brain_->heartbeat > 5000 && !session.actionId.empty()) {
			finishBrain(*bot, "cancelled", "worker_unavailable");
		}
		if (!session.actionId.empty() && session.action == "hold" && now - session.started >= 30000) {
			finishBrain(*bot, "completed", "hold_finished");
		}
		if (now - session.lastPublish < (awakePilot ? 1000 : 250) || (awakePilot && awakePublished >= 2)) {
			continue;
		}
		if (awakePilot) {
			++awakePublished;
		}
		session.lastPublish = now;
		auto snapshot = observeBrain(*bot);
		if (session.offers.size() >= 12) {
			session.offers.pop_front();
		}
		session.offers.push_back(snapshot);
		brain_->channel->send(snapshot);
		if (!session.actionId.empty() && now - session.started > botbrain::objectiveTimeoutMs(session.action, session.retreatLimit)) {
			finishBrain(*bot, "failed", "objective_timeout");
		}
	}
	for (const auto &packet : packets) {
		try {
			if (packet.value("version", 0) != 1 || packet.value("world", "") != brain_->world) {
				continue;
			}
			const auto type = packet.value("type", "");
			if (type == "heartbeat") {
				brain_->heartbeat = now;
				continue;
			}
			const auto guid = packet.at("bot_id").get<uint32_t>();
			// A terminal acknowledgement remains queryable after a pilot becomes
			// unavailable or is disabled; queries never apply gameplay actions.
			if (type == "query") {
				const auto id = packet.at("action_id").get<std::string>();
				if (auto existing = brain_->sessions.find(guid); existing != brain_->sessions.end()) {
					if (auto outcome = existing->second.outcomes.find(id); outcome != existing->second.outcomes.end()) {
						brain_->channel->send(outcome->second);
						continue;
					}
				}
				const Json *released = nullptr;
				for (auto it = brain_->releasedAwakeSessions.rbegin(); it != brain_->releasedAwakeSessions.rend(); ++it) {
					if (it->guid == guid) {
						if (auto outcome = it->outcomes.find(id); outcome != it->outcomes.end()) {
							released = &outcome->second;
							break;
						}
					}
				}
				brain_->channel->send(released ? *released : botbrain::outcome(brain_->world, guid, id, "rejected", "unknown_action"));
				continue;
			}
			if (!brain_->hasPilot(guid)) {
				continue;
			}
			if (type == "telemetry_fence") {
				auto existing = brain_->sessions.find(guid);
				if (existing == brain_->sessions.end() || existing->second.admission.is_null()) {
					continue;
				}
				auto &session = existing->second;
				auto pilot = getBotState(guid);
				const bool available = pilot && pilot->active && !pilot->hibernated && pilot->getPlayer();
				brain_->channel->send(session.fence(packet, *brain_->channel, brain_->world, guid, botMonoMs(), available));
				continue;
			}
			if (type == "telemetry_admit") {
				auto &session = brain_->sessions[guid];
				// Dispatcher-serialized snapshot + counter + FIFO cut. Retry does not
				// inspect current life state, recapture O0 or allocate a second B.
				const auto reply = session.admit(packet, brain_->world, guid, GIT_HEAD_SHA1, GIT_IS_DIRTY != 0, [&]() {
					auto pilot = getBotState(guid);
					if (!pilot || !pilot->active || pilot->hibernated || !pilot->getPlayer() || pilot->getPlayer()->getHealth() <= 0) {
						throw std::runtime_error("admission unavailable");
					}
					return observeBrain(*pilot);
				});
				brain_->channel->send(reply);
				continue;
			}
			auto bot = getBotState(guid);
			if (!bot || !bot->active || !bot->getPlayer()) {
				continue;
			}
			auto &session = brain_->sessions[guid];
			if (type == "reply") {
				const auto id = packet.at("message_id").get<std::string>();
				const auto text = packet.at("text").get<std::string>();
				for (auto message = session.messages.begin(); message != session.messages.end(); ++message) {
					if (message->at("id") != id) {
						continue;
					}
					auto target = g_game().getPlayerByGUID(message->at("player_id").get<uint32_t>(), false);
					const std::string wireText = botbrain::utf8ToLatin1(text);
					if (brain_->mode == "active" && target && !wireText.empty() && wireText.size() <= 1200) {
						target->sendPrivateMessage(bot->getPlayer(), TALKTYPE_PRIVATE_FROM, wireText);
					}
					session.messages.erase(message);
					break;
				}
				continue;
			}
			if (type != "intent") {
				continue;
			}
			const auto id = packet.at("action_id").get<std::string>();
			if (auto old = session.outcomes.find(id); old != session.outcomes.end()) {
				brain_->channel->send(old->second);
				continue;
			}
			Json current = observeBrain(*bot);
			auto offer = std::find_if(session.offers.begin(), session.offers.end(), [&](const Json &item) {
				return item.at("sequence") == packet.at("observation_sequence");
			});
			std::string error = "invalid_observation";
			if (offer != session.offers.end()) {
				error = botbrain::validate(packet, *offer, current, now);
			}
			if (error.empty() && !brainOwns(guid)) {
				error = "controller_unavailable";
			}
			if (!error.empty()) {
				brain_->channel->send(botbrain::outcome(brain_->world, guid, id, "rejected", error));
				continue;
			}
			const auto candidate = packet.at("candidate_id").get<std::string>();
			const auto &actions = current.at("actions");
			auto selected = std::find_if(actions.begin(), actions.end(), [&](const Json &item) { return item.at("id") == candidate; });
			const auto action = selected->at("action").get<std::string>();
			if (action == "hunt" && session.leader != 0) {
				bool partyAlreadyGuiding = false;
				for (const auto otherGuid : brain_->allPilots()) {
					if (otherGuid == guid) {
						continue;
					}
					const auto other = brain_->sessions.find(otherGuid);
					if (other != brain_->sessions.end() && other->second.leader == session.leader
					    && !other->second.actionId.empty() && other->second.action == "hunt") {
						partyAlreadyGuiding = true;
						break;
					}
				}
				if (partyAlreadyGuiding) {
					brain_->channel->send(botbrain::outcome(brain_->world, guid, id, "rejected", "candidate_no_longer_eligible"));
					continue;
				}
			}
			if (action == "continue") {
				auto outcome = botbrain::outcome(brain_->world, guid, id, "completed", "continuing");
				rememberOutcome(session, id, outcome);
				brain_->channel->send(outcome);
				continue;
			}
			if (action == "target") {
				session.target = static_cast<uint32_t>(std::stoul(candidate.substr(7)));
				session.targetUntil = packet.at("expires_ms").get<int64_t>();
				auto target = g_game().getCreatureByID(static_cast<uint32_t>(std::stoul(candidate.substr(7))));
				if (target && target->getMonster() && target->getHealth() > 0) {
					botbrain::retainTarget(guid, target);
					bot->getPlayer()->setAttackedCreature(target);
					bot->huntTargetId = target->getID();
				}
				auto outcome = botbrain::outcome(brain_->world, guid, id, "completed", "preference_applied");
				rememberOutcome(session, id, outcome);
				brain_->channel->send(outcome);
				continue;
			}
			const auto at = bot->getPlayer()->getPosition();
			auto town = g_game().map.towns.getTown(findNearestTown(at));
			std::optional<botbrain::PatrolRope> rope;
			if (action == "retreat" && session.lastHuntScript && !bot->getPlayer()->getParty() && brain_->isAutonomous(guid)) {
				const auto hunt = std::ranges::find(huntScripts_, session.lastHuntScript, &HuntScript::id);
				if (hunt != huntScripts_.end() && hunt->enabled && !hunt->isQuest && hunt->scriptCategory == "hunt") {
					if (const auto origin = g_game().map.towns.getTown(hunt->townId)) {
						const auto temple = origin->getTemplePosition();
						const botbrain::RetreatWaypoint here { at.x, at.y, at.z }, goal { temple.x, temple.y, temple.z };
						const bool linked = botbrain::linkedHuntReturn(here, goal, hunt->travelFromWaypoints, routePoint);
						if (!linked) rope = patrolRopeExit(*hunt, here, goal, zGraphReady_ ? &zGraph_ : nullptr);
						if (linked || rope) town = origin;
					}
				}
			}
			const auto home = town ? town->getTemplePosition() : bot->getPlayer()->getPosition();
			if (action == "retreat" && !bot->getPlayer()->getParty() && (!town || !home.x || !home.y)) {
				brain_->channel->send(botbrain::outcome(brain_->world, guid, id, "rejected", "candidate_no_longer_eligible"));
				continue;
			}
			finishBrain(*bot, "cancelled", "new_objective");
			session.actionId = id;
			session.action = action;
			session.started = now;
			session.xp = bot->getPlayer()->getExperience();
			session.potions = brainPotions(bot->getPlayer());
			session.home = { home.x, home.y, home.z };
			session.danger = 0;
			if (action == "hold" || action == "retreat") {
				brainPreviousChase[guid] = bot->getPlayer()->chaseMode;
				bot->getPlayer()->setChaseMode(false);
				bot->getPlayer()->setFollowCreature(nullptr);
				bot->getPlayer()->stopWalk();
			}
			++session.generation;
			if (!bot->getPlayer()->getParty() && brain_->isAutonomous(guid)) {
				bot->getPlayer()->stopWalk();
				bot->getPlayer()->listWalkDir.clear();
				bot->getPlayer()->stopEventWalk();
				bot->hasWalkTarget = false;
				// The explorer has its first task. Its next idle tick may be minutes
				// later, far from home, and must not trigger the cold-start rescue.
				if (guid == brain_->autonomous && (action == "travel" || action == "hunt")) {
					bot->activatedAt = 0;
				}
				if (action == "hunt") bot->huntIgnoredMonsters.clear();
			}
			if (action == "hunt") {
				brainCombat[guid] = {};
				session.script = static_cast<uint32_t>(std::stoul(candidate.substr(5)));
				session.lastHuntScript = session.script;
				activeHunts_[session.script] = guid;
				for (const auto &script : huntScripts_) {
					if (script.id == session.script && !script.spawnGroup.empty()) {
						activeSpawnGroups_[script.spawnGroup] = guid;
					}
				}
			}
			if (action == "retreat" && !bot->getPlayer()->getParty() && brain_->isAutonomous(guid)) {
				session.retreatScript = 0;
				session.retreatWaypoint = 0;
				session.retreatLimit = 0;
				const auto &pos = at;
				session.farmine.stage = botbrain::FarmineReturn::entry(
				    { pos.x, pos.y, pos.z }, { home.x, home.y, home.z }, bot->getPlayer()->getStorageValue(botbrain::FarmineReturn::quest));
				session.summit.active = botbrain::SummitReturn::admits({ pos.x, pos.y, pos.z }, { home.x, home.y, home.z });
				if (!session.summit.active && rope && session.farmine.stage == botbrain::FarmineReturn::Stage::None) {
					session.patrolRope = rope;
					session.retreatScript = session.lastHuntScript;
					session.retreatLimit = rope->limit;
				} else if (!session.summit.active && session.farmine.stage == botbrain::FarmineReturn::Stage::None
				           && (pos.z != home.z || Position::getDiagonalDistance(pos, home) > 8)) {
					std::vector<botbrain::RetreatRouteCandidate> candidates;
					candidates.reserve(huntScripts_.size());
					for (const auto &script : huntScripts_) {
						if (!script.enabled || script.isQuest || script.scriptCategory != "hunt") continue;
						const auto count = botbrain::returnPrefix(script.travelFromWaypoints, { home.x, home.y, home.z }, routePoint);
						if (!count) continue;
						botbrain::RetreatRouteCandidate route;
						route.scriptId = script.id;
						route.isQuest = script.isQuest;
						route.category = script.scriptCategory;
						route.travelFrom.reserve(count);
						for (size_t i = 0; i < count; ++i) {
							route.travelFrom.push_back(routePoint(script.travelFromWaypoints[i]));
						}
						candidates.push_back(std::move(route));
					}
					const auto chosen = botbrain::selectRetreatRoute(
						{ pos.x, pos.y, pos.z },
						{ home.x, home.y, home.z },
						session.lastHuntScript,
						candidates
					);
					if (chosen) {
						session.retreatScript = chosen->scriptId;
						session.retreatWaypoint = chosen->waypointIndex;
						session.retreatLimit = chosen->waypointLimit;
						castLog(*bot, fmt::format("BRAIN: retreat using travel_from script {} wp {}", session.retreatScript, session.retreatWaypoint));
					}
				}
			}
			if (action == "resupply") {
				session.potions = brainPotions(bot->getPlayer());
				session.supplyStep = ApproachingShop;
				session.lastMove = 0;
			}
			if (action == "travel") {
				beginBrainTravel(*bot, static_cast<uint32_t>(std::stoul(candidate.substr(7))));
			}
			if (action == "hunt" || action == "resupply" || action == "retreat" || action == "follow" || action == "travel") {
				// Only a newly accepted navigation intent gets a fresh per-bot attempt.
				// Global portal quarantine and the wide-search CPU cooldown remain intact.
				plannerReplan(*bot, bot->getPlayer());
				s_fcConsecutiveFailures.erase(guid);
			}
			auto outcome = botbrain::outcome(brain_->world, guid, id, "accepted", "objective_started");
			rememberOutcome(session, id, outcome);
			brain_->channel->send(outcome);
		} catch (const std::exception &) {
			// Malformed local messages never escape into the dispatcher.
		}
	}
	brain_->flushTelemetry();
	brain_->sendDeliveryStatus();
	if (brainTickMicroseconds.size() >= 256) {
		brainTickMicroseconds.pop_front();
	}
	brainTickMicroseconds.push_back(std::chrono::duration<double, std::micro>(std::chrono::steady_clock::now() - processingStarted).count());
}

bool BotEngine::brainSafetyPause(BotState &bot) {
	if (!brainOwns(bot.guid)) return false;
	auto &session = brain_->sessions[bot.guid];
	auto player = bot.getPlayer();
	if (!player || session.actionId.empty() || session.action != "hunt") return false;
	const auto at = player->getPosition();
	const bool ready = botbrain::partyReady(brainPartyStatus(player), { at.x, at.y, at.z });
	if (!ready) {
		if (!brainPreviousChase.count(bot.guid)) brainPreviousChase[bot.guid] = player->chaseMode;
		player->setChaseMode(false);
		player->setFollowCreature(nullptr);
		player->listWalkDir.clear();
		player->stopEventWalk();
		return true;
	}
	if (auto previous = brainPreviousChase.find(bot.guid); previous != brainPreviousChase.end()) {
		player->setChaseMode(previous->second);
		brainPreviousChase.erase(previous);
	}
	return false;
}

bool BotEngine::resumeRetreat(BotState &bot, const Position &home, int64_t now) {
	auto &session = brain_->sessions[bot.guid];
	auto scriptId = session.retreatScript ? session.retreatScript : session.lastHuntScript;
	if ((!scriptId && session.retreatLimit) || bot.pendingWalkPauseEventId != 0) return false;
	const auto player = bot.getPlayer();
	if (!player || player->isRemoved() || player->getHealth() <= 0) return false;
	const auto at = player->getPosition();
	if (at != bot.currentPos) return false;

	using Step = botbrain::RetreatProgress::Step;
	const bool unassigned = !session.retreatScript && !session.retreatLimit;
	const bool landed = unassigned && session.retreatProgress.changedFloor(at.z);
	const auto decision = session.retreatProgress.observe({ at.x, at.y, at.z }, now);
	if (decision == Step::Wait && !landed) return false;
	if (decision == Step::Exhausted) {
		plannerReplan(bot, player);
		finishBrain(bot, "failed", "return_route_unavailable");
		return true;
	}

	const auto classify = [](const Waypoint &wp) {
		using Kind = botbrain::ReturnTile;
		if ((wp.type != WaypointType::NODE && wp.type != WaypointType::STAND) || wp.itemId || !wp.extraData.empty()) return Kind::Blocked;
		const auto tile = g_game().map.getTile(wp.pos);
		if (!tile || tile->hasFlag(TILESTATE_TELEPORT)) return Kind::Blocked;
		if (tile->hasFlag(TILESTATE_FLOORCHANGE)) {
			return tile->hasFlag(TILESTATE_FLOORCHANGE_DOWN) ? Kind::Downstairs : Kind::Upstairs;
		}
		if (wp.isWalkOnFc) return Kind::Blocked;
		return wp.type == WaypointType::NODE ? Kind::Node : Kind::Stand;
	};
	// Some caves have no authored return on the starting floor. On landing or
	// after a measured stall, consider the nearest plain node of a route to this temple.
	// Do not restart a spent prefix, or look past an interaction to find a node.
	std::optional<size_t> landing;
	if (unassigned && (landed || !scriptId || at.z != home.z)) {
		int32_t best = std::numeric_limits<int32_t>::max();
		for (const auto &candidate : huntScripts_) {
			if (!candidate.enabled || !candidate.id || candidate.isQuest || candidate.scriptCategory != "hunt") continue;
			const auto &route = candidate.travelFromWaypoints;
			const auto node = botbrain::nearbyReturnNode(route, { at.x, at.y, at.z },
			                                          { home.x, home.y, home.z }, routePoint, classify);
			if (!node) continue;
			const auto distance = Position::getDiagonalDistance(route[*node].pos, at);
			if (distance > best || (distance == best && candidate.id >= scriptId)) continue;
			best = distance;
			scriptId = candidate.id;
			landing = node;
		}
		if (!landing && (landed || !scriptId)) return false;
	}

	const auto script = std::ranges::find(huntScripts_, scriptId, &HuntScript::id);
	if (script == huntScripts_.end() || !script->enabled || script->isQuest || script->scriptCategory != "hunt") return false;
	const auto &steps = script->travelFromWaypoints;
	const auto limit = botbrain::returnPrefix(steps, { home.x, home.y, home.z }, routePoint);
	if (!limit) return false;

	// A hunt may end on a floor with no return points. Reattach on the
	// observed floor, including a stair the follower may already have skipped.
	const auto cursor = session.retreatScript ? session.retreatWaypoint : limit;
	const auto index = landing ? landing : botbrain::retreatAnchor(
		steps, limit, cursor, { at.x, at.y, at.z }, { home.x, home.y, home.z }, routePoint, classify);
	if (!index) return false;

	if (landing) {
		// The cross-floor planner may have just used its wide-search allowance.
		// A nearby node needs only a bounded local path, before the next hop starts.
		std::vector<Direction> path;
		if (!player->getPathTo(steps[*index].pos, path, 0, 0, true, false, 12) || path.empty()) return false;
		plannerReplan(bot, player);
		issueAutoWalk(bot, player, path);
	} else {
		// Leave the stair pending until the follower observes the landing.
		plannerReplan(bot, player);
		bool searched = false;
		auto path = botbrain::RetreatPath::Unavailable;
		const bool started = goToWide(bot, steps[*index].pos, 0, "BRAIN_RET", &searched, &path);
		if (searched) {
			session.retreatProgress.recordSearch();
			// A corridor can close around the player after a partial walk.
			// Reuse the waypoint follower's adjacent blocker handling only
			// after an actual search failed, never on a deferral or a detour.
			if (!started && path == botbrain::RetreatPath::Blocked) {
				tryAttackBlockingMonster(bot, &steps[*index].pos);
			}
		}
		// Approaching a blocked passage does not establish a route to the anchor.
		if (!started || path != botbrain::RetreatPath::Complete) return true;
	}
	session.retreatScript = scriptId;
	session.retreatWaypoint = *index;
	session.retreatLimit = limit;
	session.skipped = 0;
	bot.pathFailCount = 0;
	session.alternateHome.reset();
	session.failedArrival.reset();
	castLog(bot, fmt::format("BRAIN: resumed return script {} wp {}", scriptId, *index));
	return true;
}

bool BotEngine::followFarmineReturn(BotState &bot, int64_t now) {
	using Route = botbrain::FarmineReturn;
	using Stage = Route::Stage;
	auto &route = brain_->sessions.at(bot.guid).farmine;
	const auto player = bot.getPlayer();
	if (!player || player->isRemoved() || player->getHealth() <= 0) return false;
	const auto at = player->getPosition();
	if (at != bot.currentPos) return true;
	const auto stage = route.observe({ at.x, at.y, at.z }, now);
	const auto walk = [&](const Position &target) {
		// goTo permits just the targeted ramp, and only during this path search.
		if (!goTo(bot, target, 0)) {
			castLog(bot, fmt::format("BRAIN: Farmine path blocked to ({},{},{})", target.x, target.y, target.z));
		}
	};
	switch (stage) {
		case Stage::EastRamp:
			walk({ 33013, 31555, 5 });
			break;
		case Stage::Ridge: {
			const Position edge(33008, 31554, 4);
			if (at == edge) {
				// A failed spell must not start the unrestricted floor-change scanner.
				g_game().internalCreatureTurn(player, DIRECTION_SOUTH);
				std::string words = "exani hur down";
				g_spells().playerSaySpell(player, words);
			} else {
				walk(edge);
			}
			break;
		}
		case Stage::WestRamp:
			walk({ 33004, 31558, 5 });
			break;
		case Stage::Lift: {
			const Position platform(Route::platform.x, Route::platform.y, Route::platform.z);
			if (at != platform) {
				walk(platform);
				break;
			}
			const Position lever(32994, 31547, 4);
			const auto tile = g_game().map.getTile(lever);
			const auto items = tile ? tile->getItemList() : nullptr;
			if (!items || player->getStorageValue(Route::quest) < 19) return false;
			for (const auto &item : *items) {
				const auto id = item->getID();
				if ((id != 2772 && id != 2773) || item->getAttribute<uint16_t>(ItemAttribute_t::ACTIONID) != Route::action) continue;
				// 2773 only resets the lever. The next tick must re-read it.
				const auto handle = item;
				if (g_actions().useItem(player, lever, 0, handle, false) && id == 2772) route.stage = Stage::Boarded;
				return true;
			}
			return false;
		}
		case Stage::Door: {
			const Position door(33061, 31529, 10);
			if (at.y < 31528) {
				walk({ 33061, 31528, 10 });
				break;
			}
			if (Position::getDiagonalDistance(at, door) > 1) return false;
			const auto tile = g_game().map.getTile(door);
			const auto items = tile ? tile->getItemList() : nullptr;
			if (!items) return false;
			for (const auto &item : *items) {
				if (item->getID() == 7723) {
					const auto handle = item;
					g_actions().useItem(player, door, 0, handle, false);
					return true;
				}
				if (item->getID() == 7724) {
					walk({ 33061, 31531, 10 });
					return true;
				}
			}
			return false;
		}
		case Stage::None:
			plannerReplan(bot, player);
			break;
		case Stage::Failed:
			return false;
	}
	return true;
}

bool BotEngine::tryRetreatExit(BotState &bot) {
	using Exit = botbrain::RetreatExit;
	auto &session = brain_->sessions.at(bot.guid);
	const auto player = bot.getPlayer();
	if (session.action != "retreat" || !player || player->getParty() || !brain_->isAutonomous(bot.guid)
	    || player->isRemoved() || player->getHealth() <= 0 || session.retreatExit.crossed()) return false;

	const Position entry(Exit::entrance.x, Exit::entrance.y, Exit::entrance.z);
	const Position here = player->getPosition();
	if (!session.retreatExit.active() && (here.z != entry.z || Position::getDiagonalDistance(here, entry) > Exit::radius)) return false;
	const auto town = g_game().map.towns.getTown("Thais");
	if (!town || !town->getTemplePosition().x || !town->getTemplePosition().y) return false;
	const auto tile = g_game().map.getTile(entry);
	const auto items = tile ? tile->getItemList() : nullptr;
	const bool permitted = items && player->getStorageValue(Exit::accessEarth) >= 1
	    && g_moveEvents().hasActionId(Exit::action)
	    && std::ranges::any_of(*items, [](const auto &item) {
		    return item->getID() == Exit::item
		        && item->template getAttribute<uint16_t>(ItemAttribute_t::ACTIONID) == Exit::action
		        && g_moveEvents().getEvent(item, MOVE_EVENT_STEP_IN);
	    });
	const auto next = session.retreatExit.advance({ here.x, here.y, here.z }, permitted, botMonoMs());
	switch (next) {
		case Exit::Step::Approach: {
			std::vector<Direction> path;
			if (!player->getPathTo(entry, path, 1, 1, true, false, Exit::radius) || path.empty()) return false;
			plannerReplan(bot, player);
			issueAutoWalk(bot, player, path);
			return true;
		}
		case Exit::Step::Enter: {
			const auto direction = getDirectionTo(here, entry);
			if (getNextPosition(direction, here) != entry) return false;
			plannerReplan(bot, player);
			// The normal player step invokes Lua, which owns the access check and transfer.
			issueAutoWalk(bot, player, { direction });
			return true;
		}
		case Exit::Step::Wait:
			return true;
		case Exit::Step::Landed: {
			const auto &temple = town->getTemplePosition();
			session.home = { temple.x, temple.y, temple.z };
			session.alternateHome.reset();
			session.failedArrival.reset();
			plannerReplan(bot, player);
			return true;
		}
		default:
			return false;
	}
}

// Both the early floor-change tick and the movement planner must preserve
// any interaction at the first node when the Coryms route is customized.
bool BotEngine::hasPlainSummitEntry(uint32_t scriptId) const {
	if (scriptId != 403) return false;
	for (const auto &script : huntScripts_) {
		if (script.id != scriptId || script.travelToWaypoints.empty()) continue;
		const auto &first = script.travelToWaypoints.front();
		return first.pos == Position(33009, 32100, 7) && first.type == WaypointType::NODE
		    && !first.itemId && !first.isWalkOnFc && first.extraData.empty();
	}
	return false;
}

bool BotEngine::brainPartyMove(BotState &bot, const Position &leaderPosition) {
	if (!brainOwns(bot.guid)) {
		return false;
	}
	if (brainSafetyPause(bot)) return true;
	auto &session = brain_->sessions[bot.guid];
	if (session.actionId.empty()) {
		return false;
	}
	auto player = bot.getPlayer();
	const auto now = botMonoMs();
	if (session.action == "hold") {
		player->setChaseMode(false);
		player->setFollowCreature(nullptr);
		player->listWalkDir.clear();
		player->stopEventWalk();
		return true;
	}
	// Autonomous goals bypass doIdle, including its walk-stall watchdog. Observe
	// the queue before the wait gates below so a blocked step can be replanned.
	if (!player->listWalkDir.empty() && plannerWalkBlocked(bot, player)) {
		castLog(bot, "BRAIN: blocked walk; replanning route");
		plannerReplan(bot, player);
	}
	if (session.action == "travel") {
		stepBrainTravel(bot);
		return true;
	}
	const auto followSummit = [&](bool hunting) {
		const auto &at = player->getPosition();
		using Point = botbrain::RetreatWaypoint;
		struct Crossing {
			Point entrance;
			Point landing;
			bool ladder = false;
		};
		// First leave the summit through its upper ramp. The second leg
		// follows the ridge to the city approach, then uses normal routing.
		static constexpr Crossing crossings[] = {
			{ { 33074, 32169, 4 }, { 33075, 32169, 3 } },
			{ { 33075, 32166, 3 }, { 33075, 32166, 4 } },
			{ { 33076, 32166, 4 }, { 33076, 32166, 5 } },
			{ { 33075, 32166, 5 }, { 33075, 32166, 6 } },
			{ { 33074, 32167, 6 }, { 33074, 32167, 7 } },
			{ { 33061, 32166, 7 }, { 33061, 32167, 6 }, true },
			{ { 33076, 32155, 6 }, { 33076, 32155, 7 } },
			{ { 33098, 32138, 7 }, { 33098, 32137, 6 } },
			{ { 33099, 32135, 6 }, { 33099, 32134, 7 } },
			{ { 33101, 32119, 7 }, { 33101, 32120, 6 }, true },
			{ { 33098, 32108, 6 }, { 33098, 32108, 7 } },
			{ { 33101, 32104, 7 }, { 33100, 32104, 6 } },
			{ { 33099, 32085, 6 }, { 33099, 32084, 7 } },
			{ { 33032, 32096, 7 }, { 33032, 32097, 6 }, true },
		};
		auto &route = session.summit;
		if (bot.currentPos != at) return true;
		// Hunt 403 starts below the city ladder. Descend to the
		// original node so the follower still performs its ladder action.
		static constexpr Crossing city { { 33009, 32100, 6 }, { 33009, 32100, 7 } };
		const bool descending = hunting && route.step == std::size(crossings);
		const auto &crossing = descending ? city : crossings[route.step];
		if (route.observe({ at.x, at.y, at.z }, crossing.landing, now)) {
			castLog(bot, fmt::format("BRAIN: summit landing {} stage {}", route.step, route.step >= botbrain::SummitReturn::exitSteps ? 2 : 1));
			if (descending || (!hunting && route.step == std::size(crossings))) {
				route.active = false;
				if (descending) {
					plannerReplan(bot, player);
					castLog(bot, fmt::format("BRAIN: hunt rejoined action={} at=({},{},{})", session.actionId, at.x, at.y, at.z));
				}
			}
			return true;
		}
		if (at.z != crossing.entrance.z || route.expired(now)) {
			castLog(bot, fmt::format("BRAIN: summit stalled before crossing {}", route.step));
			finishBrain(bot, "failed", hunting ? "floor_route_unavailable" : "return_route_unavailable");
			return true;
		}
		if (bot.pendingWalkPauseEventId || now - session.lastMove < 500) return true;
		const bool probe = route.needsProbe(now);
		if (!player->listWalkDir.empty() && !probe) return true;
		if (probe) {
			// A shrinking queue can still leave the player on the same tile.
			plannerReplan(bot, player);
			route.recordProbe(now);
		}
		session.lastMove = now;
		// Record the approach floor so resumeRetreat can validate a nearby
		// return node as soon as the player lands above the city ladder.
		if (!hunting) session.retreatProgress.observe({ at.x, at.y, at.z }, now);
		Position next(crossing.entrance.x, crossing.entrance.y, crossing.entrance.z);
		// Split the long westbound leg at the bends in the causeway.
		if (route.step + 1 == std::size(crossings)) {
			if (at.x > 33080) next = Position(33078, 32089, 7);
			else if (at.x > 33056) next = Position(33054, 32095, 7);
		}
		const bool atLadder = crossing.ladder && next.x == crossing.entrance.x && next.y == crossing.entrance.y;
		const auto distance = Position::getDiagonalDistance(at, next);
		if (atLadder && distance <= 1) {
			tryUseLadder(bot, next, false);
		} else {
			const int radius = crossing.ladder ? 1 : 0;
			if (!probe && goTo(bot, next, radius)) return true;
			bool searched = false;
			auto path = botbrain::RetreatPath::Unavailable;
			const bool walking = goToWide(bot, next, radius, "summit", &searched, &path);
			if (probe || searched) {
				castLog(bot, fmt::format("BRAIN: summit probe step={} idle_ms={} path={}", route.step,
				                         now - route.lastProgress, !searched ? "deferred" : walking
				                             ? (path == botbrain::RetreatPath::Complete ? "complete" : "approach")
				                             : (path == botbrain::RetreatPath::Blocked ? "blocked" : "unavailable")));
			}
			// An approach never commits a crossing. Only the next observed
			// landing can do that. A deferred search is no proof of a blocker.
			if (!walking && searched && path == botbrain::RetreatPath::Blocked) {
				tryAttackBlockingMonster(bot, &next);
			} else if (!walking && probe) {
				goTo(bot, next, radius);
			}
		}
		return true;
	};
	// Only the first, plain approach of the solo Coryms hunt has this
	// recovery. Never change the script cursor or skip an interaction.
	if (session.action == "hunt" && session.script == 403 && session.waypoint == 0
	    && !player->getParty() && brain_->isAutonomous(bot.guid)) {
		auto &route = session.summit;
		if (route.active) return followSummit(true);
		const auto &at = player->getPosition();
		if (!route.step && botbrain::SummitReturn::admits({ at.x, at.y, at.z },
		                                                { leaderPosition.x, leaderPosition.y, leaderPosition.z })) {
			if (bot.currentPos != at) return true;
			if (hasPlainSummitEntry(session.script)) {
				resetFloorChange(bot);
				plannerReplan(bot, player);
				session.skipped = 0;
				route.active = true;
				castLog(bot, fmt::format("BRAIN: hunt summit recovery action={} at=({},{},{})", session.actionId, at.x, at.y, at.z));
				return followSummit(true);
			}
		}
	}
	if (session.action == "follow" || session.action == "retreat") {
		const bool solo = !player->getParty() && brain_->isAutonomous(bot.guid);
		const bool soloRetreat = solo && session.action == "retreat";
		const auto &at = player->getPosition();
		const auto arrivalTile = player->getTile();
		const bool arrived = soloRetreat
		    ? botbrain::atTemple({ at.x, at.y, at.z }, { leaderPosition.x, leaderPosition.y, leaderPosition.z },
		                         !player->isRemoved() && player->getHealth() > 0,
		                         arrivalTile && arrivalTile->hasFlag(TILESTATE_PROTECTIONZONE))
		    : bot.currentPos.z == leaderPosition.z && Position::getDiagonalDistance(bot.currentPos, leaderPosition) <= 3;
		if (arrived && !session.patrolRope) {
			if (now - session.started >= 5000) {
				finishBrain(bot, "completed", soloRetreat ? "temple_reached" : "party_rejoined");
				return true;
			}
			// Don't re-route a solo explorer that arrived within the acknowledgement window.
			if (solo) return true;
		}
		// The player can move between admission and execution. A scripted
		// route from another floor must never steer an explorer off this summit.
		if (soloRetreat && !session.summit.active && session.summit.step == 0
		    && session.farmine.stage == botbrain::FarmineReturn::Stage::None
		    && botbrain::SummitReturn::admits({ at.x, at.y, at.z }, { leaderPosition.x, leaderPosition.y, leaderPosition.z })) {
			if (bot.currentPos != at) return true;
			plannerReplan(bot, player);
			session.patrolRope.reset();
			session.retreatExit = {};
			session.retreatProgress = {};
			session.retreatScript = 0;
			session.retreatWaypoint = session.retreatLimit = 0;
			session.summit.active = true;
			castLog(bot, "BRAIN: summit reselected from live position");
		}
		if (soloRetreat && session.summit.active) return followSummit(false);
		if (soloRetreat && session.farmine.stage != botbrain::FarmineReturn::Stage::None) {
			if (!player->listWalkDir.empty() || bot.pendingWalkPauseEventId != 0 || now - session.lastMove < 500) return true;
			session.lastMove = now;
			if (!followFarmineReturn(bot, now)) finishBrain(bot, "failed", "return_route_unavailable");
			return true;
		}
		if (session.patrolRope) {
			auto &rope = *session.patrolRope;
			const auto fail = [&] { finishBrain(bot, "failed", "return_route_unavailable"); };
			if (!soloRetreat) {
				finishBrain(bot, "cancelled", "authority_changed");
				return true;
			}
			// The action dispatch does not prove the player actually climbed.
			if (at.z != rope.spot.z) {
				if (!rope.usedAt || at.z != rope.landing.z
				    || botbrain::routeDistance({ at.x, at.y, at.z }, rope.landing) > 3) {
					fail();
				} else {
					session.patrolRope.reset();
					clearPlannerWalk(bot.guid);
				}
				return true;
			}
			if (rope.usedAt) {
				if (now - rope.usedAt >= 3000) fail();
				return true;
			}
			// A planner can accept work without moving the player. Observe real
			// displacement even while a queued walk is still pending.
			const auto progress = session.retreatProgress.observe({ at.x, at.y, at.z }, now);
			if (progress == botbrain::RetreatProgress::Step::Exhausted) {
				fail();
				return true;
			}
			if (progress == botbrain::RetreatProgress::Step::Search) {
				plannerReplan(bot, player);
				session.retreatProgress.recordSearch();
			}
			if (at != bot.currentPos || !player->listWalkDir.empty() || bot.pendingWalkPauseEventId || now - session.lastMove < 500) return true;
			session.lastMove = now;
			const Position spot(rope.spot.x, rope.spot.y, rope.spot.z);
			if (Position::getDiagonalDistance(at, spot) > 1) {
				if (!planScopedWalk(bot, spot, 1)) fail();
			} else {
				clearPlannerWalk(bot.guid);
				Waypoint wp;
				wp.pos = spot;
				wp.type = WaypointType::ROPE;
				rope.usedAt = now;
				handleActionWaypoint(bot, wp);
			}
			return true;
		}
		if (soloRetreat && !session.retreatExit.active() && !session.retreatExit.crossed()
		    && resumeRetreat(bot, leaderPosition, now)) return true;
		if (!player->listWalkDir.empty() || bot.pendingWalkPauseEventId != 0) {
			return true;
		}
		if (solo) {
			if (now - session.lastMove < 500) return true;
			session.lastMove = now;
			if (session.retreatExit.active()) {
				if (!tryRetreatExit(bot)) finishBrain(bot, "failed", "return_route_unavailable");
				return true;
			}
			if (session.action == "retreat" && session.retreatScript != 0) {
				const auto script = std::ranges::find(huntScripts_, session.retreatScript, &HuntScript::id);
				if (script != huntScripts_.end() && session.retreatWaypoint < session.retreatLimit
				    && session.retreatLimit <= script->travelFromWaypoints.size()) {
					const auto &steps = script->travelFromWaypoints;
					const auto &next = steps[session.retreatWaypoint];
					if (bot.currentPos.z != next.pos.z && !next.isWalkOnFc) {
						if (planScopedWalk(bot, next.pos, 1)) return true;
					} else {
						// The return crossing can need the same floor detour as the outbound
						// walk. Keep the cursor on the original node until actual arrival.
						// Leave the wide-search cooldown to resumeRetreat's stall watchdog.
						if (session.retreatScript == session.lastHuntScript && session.skipped > 0
						    && next.type == WaypointType::NODE && !next.itemId && next.extraData.empty() && !next.isWalkOnFc
						    && Position::getDiagonalDistance(bot.currentPos, next.pos) > 1
						    && planScopedWalk(bot, next.pos, 1)) {
							return true;
						}
						clearPlannerWalk(bot.guid);
						WaypointFollowConfig config;
						config.logPrefix = "BRAIN_RET";
						config.trackMovementProgress = session.retreatScript == session.lastHuntScript;
						// The follower can consume multiple points per call. Never expose
						// a subsequent intercity transport, even on the final tick.
						std::vector<Waypoint> prefix;
						if (session.retreatLimit < steps.size()) {
							prefix.assign(steps.begin(), steps.begin() + session.retreatLimit);
						}
						const auto result = followWaypoints(bot, prefix.empty() ? steps : prefix,
						                                    session.retreatWaypoint, session.skipped, config);
						if (result.inProgress && session.retreatWaypoint < session.retreatLimit) return true;
					}
				}
				session.retreatScript = 0;
				session.retreatWaypoint = 0;
				// Retain the admitted prefix length until finishBrain. Clearing the
				// cursor must not shorten an active retreat's deadline on its home leg.
				session.skipped = 0;
				clearPlannerWalk(bot.guid);
				return true; // issue the independent home leg on the next movement tick
			}
			if (session.alternateHome) {
				const auto &target = *session.alternateHome;
				if (planScopedWalk(bot, Position(target.x, target.y, target.z), 0)) return true;
				// A tile can be free while the path to it is blocked. Bound the
				// attempt to the temple and two distinct alternatives, one per tick.
				if (session.failedArrival) {
					if (!tryRetreatExit(bot)) finishBrain(bot, "failed", "return_route_unavailable");
					return true;
				}
				session.failedArrival = target;
			} else if (planScopedWalk(bot, leaderPosition, soloRetreat ? 0 : 2)) {
				return true;
			}
			session.alternateHome = botbrain::alternativeArrival(
				{ bot.currentPos.x, bot.currentPos.y, bot.currentPos.z },
				{ leaderPosition.x, leaderPosition.y, leaderPosition.z },
				[&](const botbrain::RetreatWaypoint &tile) {
					const Position at(tile.x, tile.y, tile.z);
					const auto candidate = g_game().map.getTile(at);
					return (!soloRetreat || (candidate && candidate->hasFlag(TILESTATE_PROTECTIONZONE)))
					    && !isWalkOnFcTile(at) && !isUnsafeWakeTile(bot, at) && g_game().map.canWalkTo(player, at);
				}, session.failedArrival);
			if (session.alternateHome) {
				plannerReplan(bot, player);
			} else if (!tryRetreatExit(bot)) {
				finishBrain(bot, "failed", "return_route_unavailable");
			}
		} else if (bot.currentPos.z != leaderPosition.z) {
			auto leader = player->getParty() ? player->getParty()->getLeader() : nullptr;
			if (!leader || !tryFollowLeaderTrail(bot, leader)) {
				finishBrain(bot, "failed", "return_route_unavailable");
			}
		} else if (now - session.lastMove >= 500) {
			session.lastMove = now;
			goToWithDoors(bot, leaderPosition, 2);
		}
		return true;
	}
	if (session.action == "resupply") {
		if (session.supplyStep == ReturningToParty) {
			if (bot.currentPos.z == leaderPosition.z && Position::getDiagonalDistance(bot.currentPos, leaderPosition) <= 3) {
				finishBrain(bot, "completed", "supplies_bought_and_party_rejoined");
				return false;
			}
			if (!player->listWalkDir.empty() || bot.pendingWalkPauseEventId != 0) {
				return true;
			}
			if (bot.currentPos.z != leaderPosition.z) {
				finishBrain(bot, "failed", "return_route_unavailable");
			} else if (now - session.lastMove >= 500) {
				session.lastMove = now;
				if (!planScopedWalk(bot, leaderPosition, 2)) {
					finishBrain(bot, "failed", "return_route_unavailable");
				}
			}
			return true;
		}
		auto npc = brainShop(bot);
		if (!npc) {
			finishBrain(bot, "failed", "potion_shop_unavailable");
			return false;
		}
		if (!npc->canInteract(bot.currentPos, 3)) {
			// Normal walks may deliberately pause before their first step. Replacing
			// the queued walk every publication interval can postpone it forever.
			if (!player->listWalkDir.empty() || bot.pendingWalkPauseEventId != 0) {
				return true;
			}
			if (now - session.lastMove >= 500) {
				session.lastMove = now;
				// A walkable authored stand may be behind the shop counter. Search
				// for any reachable tile in the NPC's actual interaction range instead.
				const auto shopPosition = npc->getPosition();
				bool routed = goToWithDoors(bot, shopPosition, 3);
				if (!routed) {
					// The wide planner needs a walkable endpoint; the NPC's own
					// tile (or an authored stand behind its counter) may be blocked.
					// Try a bounded ring inside the actual interaction range.
					const std::array<std::pair<int, int>, 8> offsets {{ { 0, -3 }, { 3, 0 }, { 0, 3 }, { -3, 0 }, { 3, -3 }, { 3, 3 }, { -3, 3 }, { -3, -3 } }};
					for (const auto &[dx, dy] : offsets) {
						const Position stand(shopPosition.x + dx, shopPosition.y + dy, shopPosition.z);
						if (g_game().map.canWalkTo(player, stand) && planScopedWalk(bot, stand, 0)) {
							routed = true;
							break;
						}
					}
				}
				if (routed) session.skipped = 0;
				else if (++session.skipped >= 12) finishBrain(bot, "failed", "shop_route_unavailable");
			}
			return true;
		}
		if (session.supplyStep == ApproachingShop) {
			g_game().internalCreatureSay(player, TALKTYPE_SAY, "hi", false);
			session.supplyStep = WaitingForGreeting;
			session.lastMove = now;
			return true;
		}
		if (now - session.lastMove < 1500) {
			return true;
		}
		if (session.supplyStep == WaitingForGreeting) {
			uint64_t remaining = std::min<uint64_t>(30000, player->getMoney() + player->getBankBalance());
			for (const auto &item : brainSupplyItems(player, npc)) {
				const uint32_t current = player->getItemTypeCount(item.itemId);
				const uint32_t desired = current < 20 ? 20 - current : 0;
				const uint16_t amount = static_cast<uint16_t>(std::min<uint64_t>(desired, remaining / item.itemBuyPrice));
				if (amount) {
					npc->onPlayerBuyItem(player, item.itemId, 1, amount, false, false);
					remaining -= amount * item.itemBuyPrice;
				}
			}
			session.supplyStep = VerifyingPurchase;
			session.lastMove = now;
			return true;
		}
		const auto purchased = brainSupplyItems(player, npc);
		const bool stocked = !purchased.empty() && std::all_of(purchased.begin(), purchased.end(), [&](const auto &item) { return player->getItemTypeCount(item.itemId) >= 20; });
		if (stocked && brainPotions(player) > session.potions) {
				if (!player->getParty() && brain_->isAutonomous(bot.guid)) {
				finishBrain(bot, "completed", "supplies_bought");
				return true;
			}
			session.supplyStep = ReturningToParty;
		} else {
			finishBrain(bot, "failed", "purchase_incomplete_or_insufficient_funds");
		}
		return true;
	}
	if (session.action != "hunt") {
		return false;
	}
	// Keep the guide inside the human's viewport so ordinary client following
	// does not lose its target before the cohesion guard pauses the route.
	if (player->getParty() && (Position::getDiagonalDistance(bot.currentPos, leaderPosition) > 6 || bot.currentPos.z != leaderPosition.z)) {
		player->listWalkDir.clear();
		player->stopEventWalk();
		return true;
	}
	if (!player->listWalkDir.empty() || bot.pendingWalkPauseEventId != 0) {
		return true;
	}
	if (now - session.lastMove < 500) {
		return true;
	}
	session.lastMove = now;
	for (const auto &script : huntScripts_) {
		if (script.id != session.script) {
			continue;
		}
		const bool outbound = session.waypoint < script.travelToWaypoints.size();
		const auto &waypoints = outbound ? script.travelToWaypoints : script.patrolWaypoints;
		size_t index = outbound ? session.waypoint : session.waypoint - script.travelToWaypoints.size();
		if (index >= waypoints.size()) {
			index = 0;
		}
		// Authored travel can end on a closed shovel hole. Reaching that tile
		// does not mean the transition happened: the patrol may still be below us.
		// The generic follower skips mismatched floors, so let the portal planner
		// execute the tool/stair transition without consuming this waypoint.
		// Walk-on portals must reach the follower first: a different z can be
		// the successful arrival it is waiting to acknowledge, not a detour.
		if (bot.currentPos.z != waypoints[index].pos.z && !waypoints[index].isWalkOnFc) {
			if (!planScopedWalk(bot, waypoints[index].pos, 1)) {
				auto plain = [](const Waypoint &wp) {
					return wp.type == WaypointType::NODE && wp.extraData.empty() && !wp.isWalkOnFc;
				};
				if (index + 1 < waypoints.size() && botbrain::canRetargetStep(
				        routePoint(waypoints[index]), routePoint(waypoints[index + 1]),
				        plain(waypoints[index]) && plain(waypoints[index + 1]), session.triedHuntDetour)) {
					session.triedHuntDetour = true;
					session.waypoint = (outbound ? 0 : script.travelToWaypoints.size()) + index + 1;
					session.skipped = 0;
					plannerReplan(bot, player);
				} else {
					finishBrain(bot, "failed", "floor_route_unavailable");
				}
			}
			return true;
		}
		const bool autonomous = !player->getParty() && brain_->isAutonomous(bot.guid);
		// Even a same-floor leg can require stairs. Try the planner at a plain
		// entry (Yalahar), or after a real path miss farther on (Port Hope).
		// Leave interactions and arrival acknowledgement to the follower.
		const auto &step = waypoints[index];
		const bool node = step.type == WaypointType::NODE;
		if (autonomous && outbound && (node || step.type == WaypointType::STAND)
		    && !step.isWalkOnFc && !step.itemId && step.extraData.empty()
		    && botbrain::needsHuntApproach({ bot.currentPos.x, bot.currentPos.y, bot.currentPos.z },
		                                   routePoint(step), index, session.skipped, node)
		    && planScopedWalk(bot, step.pos, node ? 1 : 0)) {
			return true;
		}
		clearPlannerWalk(bot.guid);
		WaypointFollowConfig config;
		config.trackMovementProgress = autonomous;
		config.wideSearchOnFail = autonomous;
		config.logPrefix = "BRAIN";
		auto result = followWaypoints(bot, waypoints, index, session.skipped, config);
		if (outbound && session.waypoint == 0 && index > 0 && session.summit.step && !result.aborted) {
			castLog(bot, fmt::format("BRAIN: hunt resumed action={} next={}", session.actionId, index));
		}
		session.waypoint = outbound ? index : script.travelToWaypoints.size() + index;
		if (result.aborted) {
			finishBrain(bot, "failed", "route_unavailable");

		}
		return true;
	}
	finishBrain(bot, "failed", "hunt_removed");
	return false;
}
