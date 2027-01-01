/**
 * Canary - A free and open-source MMORPG server emulator
 * License: https://github.com/opentibiabr/canary/blob/main/LICENSE
 */
#pragma once

#include <nlohmann/json.hpp>
#include <algorithm>
#include <array>
#include <cctype>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <limits>
#include <functional>
#include <queue>
#include <utility>
#include <optional>
#include <string>
#include <unordered_map>
#include <vector>

namespace botbrain {
	// Permute the 100 GUID residues so a rollout is stable and spreads across
	// sequential character IDs. Raising the percentage keeps the existing cohort.
	inline bool inAwakeRollout(uint32_t guid, uint32_t percent) {
		return ((guid % 100) * 37 + 17) % 100 < percent;
	}

	struct RetreatWaypoint {
		uint16_t x = 0;
		uint16_t y = 0;
		uint8_t z = 0;
		bool teleport = false;
	};

	inline int32_t routeDistance(const RetreatWaypoint &a, const RetreatWaypoint &b) {
		return std::max(std::abs(a.x - b.x), std::abs(a.y - b.y));
	}

	inline bool atTemple(const RetreatWaypoint &at, const RetreatWaypoint &temple, bool alive, bool protectedTile) {
		return alive && protectedTile && temple.x && temple.y && at.x && at.y && at.z == temple.z && routeDistance(at, temple) <= 3;
	}

	// The Event Room is a respawn town without exits in the navigation catalog.
	inline constexpr uint32_t eventRoomTown = 23;

	template <typename Accept>
	uint32_t recoveryTown(uint32_t huntTown, uint32_t navigationTown, uint32_t home, Accept accept) {
		for (const auto id : { huntTown, navigationTown, home }) {
			if (id && id != eventRoomTown && accept(id)) {
				return id;
			}
		}
		return 0;
	}

	// A wounded solo bot still needs a way out of danger, but once it
	// reaches protected ground near home another retreat is a no-op.
	inline bool offerSoloRetreat(const RetreatWaypoint &at, const RetreatWaypoint &home,
	                             bool protectedTile, int32_t health, bool awakePilot) {
		return home.x && home.y && (health < 80 || !awakePilot)
		    && !atTemple(at, home, true, protectedTile);
	}

	// Static admission is intentionally linear in the authored legs. No graph searches
	// in the observation loop; the live planner handles temporary obstacles on demand.
	inline constexpr size_t maxRouteSteps = 1024;

	inline bool walkableLeg(const RetreatWaypoint &from, const RetreatWaypoint &to) {
		return !to.teleport && std::abs(from.z - to.z) <= 1 && routeDistance(from, to) <= 120;
	}

	// Some routes (Farmine 1223) visit their temple and then take an intercity
	// transport. End the walk before handing control to that transfer.
	template <typename Steps, typename Project>
	size_t returnPrefix(const Steps &steps, const RetreatWaypoint &home, Project point) {
		if (steps.empty() || steps.size() > maxRouteSteps) return 0;
		auto previous = point(steps.front());
		for (size_t i = 0; i < steps.size(); ++i) {
			const auto next = point(steps[i]);
			if (!walkableLeg(previous, next)) return 0;
			if (next.z == home.z && routeDistance(next, home) <= 8) return i + 1;
			previous = next;
		}
		return previous.z == home.z && routeDistance(previous, home) <= 120 ? steps.size() : 0;
	}

	inline bool needsHuntApproach(const RetreatWaypoint &at, const RetreatWaypoint &step, size_t index, uint32_t misses, bool node) {
		if (step.teleport || step.z != at.z || (misses == 0 && (index != 0 || !node))) return false;
		return routeDistance(at, step) > (node ? 1 : 0);
	}

	// A cave can be closer to another town across the water. Trust the
	// authored temple only while the player can rejoin this hunt's return.
	inline constexpr int32_t returnAttachDistance = 60;

	template <typename Steps, typename Project>
	bool linkedHuntReturn(const RetreatWaypoint &at, const RetreatWaypoint &home, const Steps &steps, Project point) {
		if (!home.x || !home.y || !at.x || !at.y) return false;
		const auto limit = returnPrefix(steps, home, point);
		for (size_t i = 0; i < limit; ++i) {
			const auto step = point(steps[i]);
			if (step.z == at.z && routeDistance(step, at) <= returnAttachDistance) return true;
		}
		return false;
	}

	struct PatrolRope {
		RetreatWaypoint spot, landing;
		size_t limit;
		int64_t usedAt = 0;
	};

	struct HuntRouteCheck {
		bool eligible = false;
		const char *reason = "missing_route";
		size_t returnSteps = 0;
		size_t checks = 0;
	};

	template <typename Steps, typename Project, typename CanEnter>
	HuntRouteCheck checkHuntRoute(const RetreatWaypoint &from, const RetreatWaypoint &home,
	                             const Steps &outbound, const Steps &patrol, const Steps &inbound,
	                             Project point, CanEnter canEnter) {
		HuntRouteCheck result;
		if (patrol.empty() || outbound.size() > maxRouteSteps || patrol.size() > maxRouteSteps) return result;
		auto previous = from;
		auto reaches = [&](const auto &leg, size_t count) {
			for (size_t i = 0; i < count; ++i) {
				const auto next = point(leg[i]);
				++result.checks;
				// Existing entry envelope allows 200 on the same floor; authored steps
				// past the entry must stay inside the local travel envelope.
				if (result.checks == 1 && next.z == from.z) {
					if (next.teleport || routeDistance(from, next) > 200) return false;
				} else if (!walkableLeg(previous, next)) {
					return false;
				}
				// A mandatory STAND can be missing between two valid same-floor nodes.
				// Check every tile; only transitions consult the portal index.
				if (!canEnter(previous, next)) return false;
				previous = next;
			}
			return true;
		};
		if (!reaches(outbound, outbound.size()) || !reaches(patrol, patrol.size())) {
			result.reason = "outward_unavailable";
			return result;
		}
		result.returnSteps = returnPrefix(inbound, home, point);
		if (result.returnSteps == 0 || !reaches(inbound, result.returnSteps) || !canEnter(previous, home)) {
			result.reason = "return_unavailable";
			return result;
		}
		result.eligible = true;
		result.reason = "round_trip";
		return result;
	}

	// Keep independent cooldowns: failing route B must not immediately reopen A.
	struct RouteCooldown {
		std::unordered_map<uint32_t, int64_t> until;

		bool blocked(uint32_t script, int64_t now) const {
			const auto it = until.find(script);
			return it != until.end() && now < it->second;
		}

		void record(uint32_t script, int64_t now) {
			if (!script) return;
			std::erase_if(until, [now](const auto &entry) { return entry.second <= now; });
			until[script] = now + 300000;
		}
	};

	// Never bypass a tool, a stair or a trigger. Only a neighbouring plain
	// navigation node on the intended floor can replace a failed landing.
	inline bool canRetargetStep(const RetreatWaypoint &failed, const RetreatWaypoint &next,
	                           bool plainNodes, bool tried) {
		return !tried && plainNodes && !failed.teleport && !next.teleport && failed.z == next.z
		    && routeDistance(failed, next) > 0 && routeDistance(failed, next) <= 8;
	}

	// A blocked temple centre needn't block the whole legal arrival radius.
	// Price at most eight alternatives and leave movement to the native planner.
	template <typename CanStand>
	std::optional<RetreatWaypoint> alternativeArrival(const RetreatWaypoint &from,
	                                                const RetreatWaypoint &home, CanStand canStand,
	                                                const std::optional<RetreatWaypoint> &failed = std::nullopt) {
		std::optional<RetreatWaypoint> best;
		for (const int dx : { -3, 0, 3 }) {
			for (const int dy : { -3, 0, 3 }) {
				const int x = home.x + dx, y = home.y + dy;
				if ((!dx && !dy) || x <= 0 || y <= 0 || x > 65535 || y > 65535) continue;
				const RetreatWaypoint point { static_cast<uint16_t>(x), static_cast<uint16_t>(y), home.z };
				if (failed && failed->z == point.z && routeDistance(*failed, point) == 0) continue;
				if ((!best || routeDistance(from, point) < routeDistance(from, *best)) && canStand(point)) {
					best = point;
				}
			}
		}
		return best;
	}

	// Forgotten Knowledge's Earth return is a Lua step-in event, not an
	// OTBM teleport. Only this verified direction is supported. Never execute
	// an authored TELEPORT waypoint or infer an exit from proximity alone.
	struct RetreatExit {
		static constexpr RetreatWaypoint entrance { 32637, 32255, 7 };
		static constexpr RetreatWaypoint landing { 32331, 32089, 7 };
		static constexpr uint16_t item = 25050;
		static constexpr uint16_t action = 24873;
		static constexpr uint32_t accessEarth = 45474;
		static constexpr int32_t radius = 12;
		enum class Step { Idle, Approach, Enter, Wait, Landed, Failed };

		bool active() const {
			return phase == Step::Approach || phase == Step::Enter || phase == Step::Wait;
		}

		bool crossed() const {
			return phase == Step::Landed;
		}

		Step advance(const RetreatWaypoint &at, bool permitted, int64_t now) {
			if (phase == Step::Failed || crossed()) return Step::Failed;
			if (phase == Step::Enter || phase == Step::Wait) {
				// Combat can delay the next movement tick. Bound the time spent
				// waiting at the entrance without discarding an observed landing.
				if (at.z == landing.z && routeDistance(at, landing) == 0) return phase = Step::Landed;
				if (now >= deadline) return phase = Step::Failed;
				if (at.z != entrance.z || routeDistance(at, entrance) > 1) return phase = Step::Failed;
				return phase = Step::Wait;
			}
			const int32_t distance = routeDistance(at, entrance);
			if (!permitted || at.z != entrance.z || distance == 0 || distance > radius) return phase = Step::Failed;
			if (distance == 1) {
				deadline = now + 3000;
				return phase = Step::Enter;
			}
			return phase = phase == Step::Idle ? Step::Approach : Step::Failed;
		}

	private:
		Step phase = Step::Idle;
		int64_t deadline = 0;
	};

	inline int64_t objectiveTimeoutMs(const std::string &action, size_t admittedReturnSteps) {
		if (action == "hunt") return 1800000;
		return action == "retreat" && admittedReturnSteps != 0 ? 600000 : 300000;
	}

	enum class RetreatPath { Unavailable, Blocked, Approach, Complete };

	// Shared return corridor of hunts 2068, 2078, 2079 and 2085. The lift
	// is not a walkable leg. Only stage three of The New Frontier lands
	// on the floor connected to the Farmine temple.
	struct FarmineReturn {
		enum class Stage { None, EastRamp, Ridge, WestRamp, Lift, Boarded, Door, Failed };
		static constexpr uint32_t quest = 42701;
		static constexpr uint16_t action = 30002;
		static constexpr RetreatWaypoint temple { 33023, 31521, 11 };
		static constexpr RetreatWaypoint platform { 32993, 31547, 4 };
		static constexpr RetreatWaypoint landing { 33061, 31527, 10 };
		Stage stage = Stage::None;
		int64_t deadline = 0;

		static bool near(const RetreatWaypoint &at, const RetreatWaypoint &point, int radius = 0) {
			return at.z == point.z && routeDistance(at, point) <= radius;
		}

		static Stage entry(const RetreatWaypoint &at, const RetreatWaypoint &home, int32_t progress) {
			if (!near(home, temple)) return Stage::None;
			if (near(at, landing, 1)) return Stage::Door;
			if (progress < 19) return Stage::None;
			// Allow a fresh retreat between the authored nodes too. Keep the
			// bends narrow so unrelated paths stay on the normal planner.
			if (near(at, { 33026, 31548, 5 }, 2) || near(at, { 33023, 31549, 5 }, 1)
			    || near(at, { 33020, 31551, 5 }, 2) || near(at, { 33018, 31554, 5 }, 1)
			    || near(at, { 33014, 31556, 5 }, 2)) return Stage::EastRamp;
			if (near(at, { 33013, 31554, 4 }, 2) || near(at, { 33008, 31554, 4 }, 2)) return Stage::Ridge;
			if (near(at, { 33006, 31557, 5 }, 2)) return Stage::WestRamp;
			if (near(at, { 33003, 31558, 4 }, 2) || near(at, { 33001, 31555, 4 }, 1)
			    || near(at, { 32998, 31555, 4 }, 2) || near(at, { 32997, 31552, 4 }, 1)
			    || near(at, { 32995, 31549, 4 }, 2) || near(at, platform, 1)) return Stage::Lift;
			return Stage::None;
		}

		// Never infer a floor change from a successful action or an empty walk queue.
		Stage observe(const RetreatWaypoint &at, int64_t now) {
			const auto prior = stage;
			if (deadline && now >= deadline) return stage = Stage::Failed;
			switch (stage) {
				case Stage::EastRamp:
					if (at.z != 5) stage = near(at, { 33013, 31554, 4 }, 1) ? Stage::Ridge : Stage::Failed;
					break;
				case Stage::Ridge:
					if (at.z != 4) stage = near(at, { 33008, 31555, 5 }, 1) ? Stage::WestRamp : Stage::Failed;
					break;
				case Stage::WestRamp:
					if (at.z != 5) stage = near(at, { 33003, 31558, 4 }, 1) ? Stage::Lift : Stage::Failed;
					break;
				case Stage::Lift:
					if (at.z != 4) stage = Stage::Failed;
					break;
				case Stage::Boarded:
					stage = near(at, landing) ? Stage::Door : Stage::Failed;
					break;
				case Stage::Door:
					if (at.z != 10 || at.x < 33060 || at.x > 33062 || at.y < 31526 || at.y > 31531) stage = Stage::Failed;
					else if (at.y >= 31530) stage = Stage::None;
					break;
				default:
					break;
			}
			if (!deadline || prior != stage) deadline = now + 30000;
			return stage;
		}
	};

	// A successful potion can buy one heal slot (200 ms). Keep a spell
	// available for a second hit instead of spending both cooldowns at once.
	inline bool holdHealAfterPotion(int32_t before, int32_t hp, int32_t maximum, bool paralyzed) {
		return !paralyzed && hp > before && maximum > 0 && int64_t(hp) * 100 >= int64_t(maximum) * 55;
	}

	// Only a real HP gain can reserve the spell. Keep sampling during the
	// potion lock. A fresh hit, paralysis or a gap releases the spell now.
	struct RecoveryWindow {
		int64_t sampled = 0, holdUntil = 0;
		int32_t lastHp = 0, lastMax = 0;

		struct Plan {
			int32_t predicted = 100;
			bool hold = false;
		};

		Plan observe(int64_t now, int32_t before, int32_t hp, int32_t maximum,
		             int64_t potionWait, bool drank, bool paralyzed) {
			if (hp <= 0 || maximum <= 0) {
				*this = {};
				return {};
			}
			const auto elapsed = now - sampled;
			const bool valid = lastMax == maximum && elapsed >= 100 && elapsed <= 1000;
			const int64_t loss = valid ? std::max<int64_t>(0, int64_t(lastHp) - before) : 0;
			const auto wait = std::clamp<int64_t>(potionWait, 0, 1000);
			if (!valid || loss || paralyzed || !wait || int64_t(hp) * 100 < int64_t(maximum) * 55) {
				holdUntil = 0;
			}
			// Never spend the last safe slot waiting for another sample.
			const auto nextHit = loss ? (loss * 200 + elapsed - 1) / elapsed : 0;
			if (drank && (hp - nextHit) * 100 >= int64_t(maximum) * 10
			    && holdHealAfterPotion(before, hp, maximum, paralyzed)) {
				holdUntil = now + wait;
			}
			sampled = now;
			lastHp = hp;
			lastMax = maximum;
			// Project through the next spell interval. Include one sampling
			// slot while the independent potion action is still locked.
			const auto horizon = 1000 + std::min<int64_t>(wait, 200);
			const auto projectedLoss = loss ? (loss * horizon + elapsed - 1) / elapsed : 0;
			const auto remaining = std::max<int64_t>(0, hp - projectedLoss);
			const auto predicted = int32_t(std::min<int64_t>(100, remaining * 100 / maximum));
			return { predicted, now < holdUntil };
		}
	};

	// A sideways first step is useful only if removing this one blocker
	// opens a new local exit. Never treat a queue drain as movement.
	template <typename CanEnter>
	bool opensRetreatExit(const RetreatWaypoint &at, const RetreatWaypoint &step,
	                      const RetreatWaypoint &goal, CanEnter canEnter) {
		if (at.z != goal.z || at.z != step.z || routeDistance(at, step) != 1) return false;
		constexpr int radius = 4, width = 2 * radius + 1;
		std::array<bool, width * width> seen {};
		std::array<RetreatWaypoint, width * width> queue {};
		const auto index = [&](int x, int y) {
			return (y - at.y + radius) * width + x - at.x + radius;
		};
		const int distance = routeDistance(at, goal);
		if (!distance) return false;
		const int exitDistance = std::max(0, distance - 2);
		seen[index(at.x, at.y)] = seen[index(step.x, step.y)] = true;
		// First mark reachable free tiles, then search only the newly
		// connected component beyond the hostile. At most 81 cells total.
		for (const auto &seed : { at, step }) {
			size_t count = 1;
			queue[0] = seed;
			for (size_t i = 0; i < count; ++i) {
				const auto &p = queue[i];
				if (routeDistance(p, goal) <= exitDistance) return seed.x == step.x && seed.y == step.y;
				for (int x = p.x - 1; x <= p.x + 1; ++x) {
					for (int y = p.y - 1; y <= p.y + 1; ++y) {
						if (x <= 0 || y <= 0 || x > 65535 || y > 65535
						    || std::abs(x - at.x) > radius || std::abs(y - at.y) > radius) continue;
						auto &visited = seen[index(x, y)];
						if (visited) continue;
						visited = true;
						const RetreatWaypoint next { uint16_t(x), uint16_t(y), at.z };
						if (canEnter(next)) queue[count++] = next;
					}
				}
			}
		}
		return false;
	}

	// Diagnose a confirmed obstruction on the ridge. A passage may bend
	// away from the crossing or have more than one occupant in a row.
	enum class RidgeTile { Closed, Free, Hostile };
	struct RidgePlan {
		RetreatWaypoint approach, blocker;
	};

	template <typename Inspect>
	std::optional<RidgePlan> ridgePlan(const RetreatWaypoint &at, const RetreatWaypoint &exit, Inspect inspect) {
		constexpr int radius = 16, width = 2 * radius + 1, cells = width * width;
		if (at.z != exit.z || routeDistance(at, exit) > radius || routeDistance(at, exit) < 2) return std::nullopt;
		const auto point = [&](int i) {
			return RetreatWaypoint { uint16_t(at.x + i % width - radius), uint16_t(at.y + i / width - radius), at.z };
		};
		// One hostile costs more than any simple walk. Compare alternative
		// passages before selecting the first blocker on the cheapest one.
		using Entry = std::pair<int, int>;
		std::priority_queue<Entry, std::vector<Entry>, std::greater<Entry>> open;
		std::array<int, cells> cost;
		cost.fill(std::numeric_limits<int>::max());
		std::array<int, cells> parent {};
		std::array<RidgeTile, cells> kind {};
		constexpr int start = cells / 2;
		cost[start] = 0;
		open.emplace(0, start);
		while (!open.empty()) {
			const auto [length, current] = open.top();
			open.pop();
			if (length != cost[current]) continue;
			const auto p = point(current);
			// Stop beside the transition. Native movement owns the final step.
			if (routeDistance(p, exit) == 1) {
				RidgePlan result { p, {} };
				for (int i = current; i != start; i = parent[i]) {
					if (kind[i] == RidgeTile::Hostile) {
						result = { point(parent[i]), point(i) };
					}
				}
				return result;
			}
			for (int dy = -1; dy <= 1; ++dy) {
				for (int dx = -1; dx <= 1; ++dx) {
					const int x = current % width + dx, y = current / width + dy;
					if (x < 0 || y < 0 || x >= width || y >= width) continue;
					const int i = y * width + x;
					if (cost[i] == std::numeric_limits<int>::max()) {
						kind[i] = inspect(point(i));
						if (kind[i] == RidgeTile::Closed) cost[i] = -1;
					}
					const int next = length + 1 + (kind[i] == RidgeTile::Hostile ? cells : 0);
					if (next >= cost[i]) continue;
					parent[i] = current;
					cost[i] = next;
					open.emplace(next, i);
				}
			}
		}
		return std::nullopt;
	}

	// A solo return from the western summit must climb before it can descend.
	// Track confirmed landings, never elapsed waypoints or drained walk queues.
	struct SummitReturn {
		static constexpr size_t exitSteps = 5;
		size_t step = 0;
		bool active = false;
		int64_t lastProgress = 0;
		RetreatWaypoint last {};
		int64_t nextProbe = 0;

		// Beyond the summit, leave room for two retries of the shared wide
		// search (15 s cooldown). Never renew the deadline by starting a walk.
		bool expired(int64_t now) const {
			return now - lastProgress > (step < exitSteps ? 20000 : 40000);
		}

		bool needsProbe(int64_t now) const {
			return now - lastProgress >= 3000 && now >= nextProbe;
		}

		void recordProbe(int64_t now) {
			nextProbe = now + 3000;
		}

		static bool admits(const RetreatWaypoint &at, const RetreatWaypoint &home) {
			if (home.x != 32957 || home.y != 32076 || home.z != 7 || at.z != 4) return false;
			switch (at.x) {
				case 33071: return at.y >= 32170 && at.y <= 32171;
				case 33072: return at.y >= 32170 && at.y <= 32172;
				case 33073: return at.y >= 32169 && at.y <= 32173;
				case 33074: return at.y >= 32170 && at.y <= 32174;
				default: return false;
			}
		}

		bool observe(const RetreatWaypoint &at, const RetreatWaypoint &landing, int64_t now) {
			if (last.z != at.z || routeDistance(last, at) != 0) {
				lastProgress = now;
				nextProbe = 0;
				last = at;
			}
			if (at.z != landing.z || routeDistance(at, landing) > 1) return false;
			++step;
			return true;
		}
	};

	// Queue consumption is not proof of motion. Allow small combat jitter and
	// leave enough time between retries for the shared wide-search cooldown.
	struct RetreatProgress {
		enum class Step { Wait, Search, Exhausted };

		Step observe(const RetreatWaypoint &at, int64_t now) {
			if (anchor.z != at.z || routeDistance(anchor, at) > 1 || next == 0) {
				anchor = at;
				next = now + 12000;
				attempts = 0;
			}
			if (now < next) return Step::Wait;
			if (attempts >= 2) return Step::Exhausted;
			next = now + 16000;
			return Step::Search;
		}

		bool changedFloor(uint8_t floor) const { return next != 0 && anchor.z != floor; }

		void recordSearch() { ++attempts; }

	private:
		RetreatWaypoint anchor;
		int64_t next = 0;
		uint8_t attempts = 0;
	};

	// Search a local stretch of the admitted prefix. The caller must still
	// prove reachability with the live pathfinder before changing the cursor.
	enum class ReturnTile { Blocked, Node, Stand, Upstairs, Downstairs };

	// No route on the original floor. A nearby plain node is only a candidate:
	// the caller still has to find a complete path to it on the live map.
	template <typename Steps, typename Project, typename Classify>
	std::optional<size_t> nearbyReturnNode(const Steps &steps, const RetreatWaypoint &at,
	                                      const RetreatWaypoint &home, Project point, Classify classify) {
		const auto limit = returnPrefix(steps, home, point);
		constexpr int32_t radius = 8;
		if (!limit || routeDistance(point(steps[limit - 1]), home) > radius) return std::nullopt;
		int32_t nearest = radius + 1;
		size_t node = limit;
		for (size_t i = 0; i < limit; ++i) {
			const auto p = point(steps[i]);
			if (p.z != at.z) continue;
			const auto distance = routeDistance(p, at);
			if (distance < nearest) {
				node = i;
				nearest = distance;
			}
		}
		// Never skip an interaction just to find a plain node beyond it.
		if (node == limit || !nearest || classify(steps[node]) != ReturnTile::Node) return std::nullopt;
		return node;
	}

	template <typename Steps, typename Project, typename Classify>
	std::optional<size_t> retreatAnchor(const Steps &steps, size_t limit, size_t cursor,
	                                    const RetreatWaypoint &at, const RetreatWaypoint &home,
	                                    Project point, Classify classify) {
		if (limit == 0 || limit > steps.size() || limit > maxRouteSteps) return std::nullopt;
		constexpr int32_t radius = 80;
		size_t first = limit;
		int32_t nearest = radius + 1;
		for (size_t i = 0; i < limit; ++i) {
			const auto p = point(steps[i]);
			if (p.z != at.z) continue;
			const auto distance = routeDistance(at, p);
			if (distance < nearest) {
				first = i;
				nearest = distance;
			}
		}
		if (first == limit) return std::nullopt;
		first = std::min(first, cursor);

		for (size_t i = first; i < limit && i - first < 8; ++i) {
			const auto p = point(steps[i]);
			if (p.teleport) break;
			const auto kind = classify(steps[i]);
			if (kind == ReturnTile::Blocked) break;
			if (kind == ReturnTile::Upstairs || kind == ReturnTile::Downstairs) {
				const int landing = at.z + (kind == ReturnTile::Upstairs ? -1 : 1);
				if (p.z != at.z || i + 1 == limit || point(steps[i + 1]).z != landing
				    || std::abs(landing - home.z) >= std::abs(at.z - home.z)) break;
			} else if (at.z != home.z || p.z != at.z || kind != ReturnTile::Node
			           || routeDistance(p, home) + 8 > routeDistance(at, home)) {
				continue;
			}
			if (routeDistance(at, p) > radius || !routeDistance(at, p)) break;
			return i;
		}
		return std::nullopt;
	}

	struct RetreatRouteCandidate {
		uint32_t scriptId = 0;
		bool isQuest = false;
		std::string category;
		std::vector<RetreatWaypoint> travelFrom;
	};

	struct RetreatRouteSelection {
		uint32_t scriptId = 0;
		size_t waypointIndex = 0;
		size_t waypointLimit = 0;
	};

	/** Pick the nearest authored hunt travel_from route that ends close to home. */
	inline std::optional<RetreatRouteSelection> selectRetreatRoute(
		const RetreatWaypoint &pos,
		const RetreatWaypoint &home,
		uint32_t preferredScriptId,
		const std::vector<RetreatRouteCandidate> &candidates,
		int32_t maxAttachDist = returnAttachDistance,
		int32_t maxTownEndDist = 120
	) {
		const int32_t currentHomeDist = routeDistance(pos, home);
		bool hasBest = false;
		bool bestPreferred = false;
		int32_t bestAttachDist = std::numeric_limits<int32_t>::max();
		int32_t bestEndHomeDist = std::numeric_limits<int32_t>::max();
		RetreatRouteSelection best {};

		for (const auto &candidate : candidates) {
			if (candidate.scriptId == 0 || candidate.isQuest || candidate.category != "hunt" || candidate.travelFrom.empty()) {
				continue;
			}
			const auto &end = candidate.travelFrom.back();
			const int32_t endHomeDist = routeDistance(end, home);
			if (endHomeDist > maxTownEndDist || !(endHomeDist < currentHomeDist || (pos.z != home.z && end.z == home.z))) {
				continue;
			}
			int32_t nearestDist = std::numeric_limits<int32_t>::max();
			size_t nearestIdx = 0;
			for (size_t i = 0; i < candidate.travelFrom.size(); ++i) {
				if (candidate.travelFrom[i].z != pos.z) {
					continue;
				}
				const int32_t d = routeDistance(candidate.travelFrom[i], pos);
				if (d < nearestDist) {
					nearestDist = d;
					nearestIdx = i;
				}
			}
			if (nearestDist > maxAttachDist) {
				continue;
			}
			const bool isPreferred = preferredScriptId != 0 && candidate.scriptId == preferredScriptId;
			const bool better = !hasBest
				|| (isPreferred != bestPreferred
					? isPreferred
					: (nearestDist != bestAttachDist
						? nearestDist < bestAttachDist
						: (endHomeDist != bestEndHomeDist ? endHomeDist < bestEndHomeDist : candidate.scriptId < best.scriptId)));
			if (better) {
				hasBest = true;
				bestPreferred = isPreferred;
				bestAttachDist = nearestDist;
				bestEndHomeDist = endHomeDist;
				best = { candidate.scriptId, nearestIdx, candidate.travelFrom.size() };
			}
		}
		if (!hasBest) {
			return std::nullopt;
		}
		return best;
	}

	/** Format a compact, deterministic hunt description with level band, distance, floor, and targets. */
	inline std::string formatHuntDescription(
		const std::string &name,
		uint32_t levelMin,
		uint32_t levelMax,
		int32_t distanceTiles,
		uint8_t entryFloor,
		uint8_t botFloor,
		const std::vector<std::string> &targetNames
	) {
		std::string desc = "Guide a prudent party hunt: " + name + " (";
		if (levelMin > 0 && levelMax > 0) {
			desc += "lvl " + std::to_string(levelMin) + "-" + std::to_string(levelMax);
		} else if (levelMin > 0) {
			desc += "lvl " + std::to_string(levelMin) + "+";
		} else if (levelMax > 0) {
			desc += "lvl <=" + std::to_string(levelMax);
		} else {
			desc += "any lvl";
		}
		desc += ", dist " + std::to_string(std::max<int32_t>(0, distanceTiles));
		desc += entryFloor == botFloor ? ", same floor" : (", floor " + std::to_string(entryFloor));
		std::vector<std::string> targets;
		for (const auto &target : targetNames) {
			if (target.empty()) {
				continue;
			}
			if (std::find(targets.begin(), targets.end(), target) == targets.end()) {
				targets.push_back(target);
				if (targets.size() >= 3) {
					break;
				}
			}
		}
		if (!targets.empty()) {
			desc += ", targets: ";
			for (size_t i = 0; i < targets.size(); ++i) {
				if (i > 0) {
					desc += ", ";
				}
				desc += targets[i];
			}
		}
		desc += ")";
		if (desc.size() > 180) {
			desc.resize(177);
			desc += "...";
		}
		return desc;
	}

	struct PartyChatMember {
		uint32_t guid = 0;
		std::string name;
		uint8_t baseVocation = 0;
	};

	struct PartyChatRoute {
		std::vector<uint32_t> recipients;
		std::string message;
		bool targeted = false;
	};

	/** Route a human leader `/brain` message to the whole party or targeted bots by name/vocation. */
	inline PartyChatRoute routePartyBrainChat(const std::string &rawText, const std::vector<PartyChatMember> &members) {
		auto isSpace = [](unsigned char ch) { return std::isspace(ch) != 0; };
		auto trimAscii = [&](const std::string &input) -> std::string {
			size_t start = 0;
			while (start < input.size() && isSpace(static_cast<unsigned char>(input[start]))) {
				++start;
			}
			size_t end = input.size();
			while (end > start && isSpace(static_cast<unsigned char>(input[end - 1]))) {
				--end;
			}
			return input.substr(start, end - start);
		};
		auto toLowerAscii = [](const std::string &input) -> std::string {
			std::string out = input;
			for (char &ch : out) {
				ch = static_cast<char>(std::tolower(static_cast<unsigned char>(ch)));
			}
			return out;
		};
		auto stripTargetPunct = [](std::string token) -> std::string {
			if (!token.empty() && token.front() == '@') {
				token.erase(token.begin());
			}
			while (!token.empty() && (token.back() == ':' || token.back() == ',')) {
				token.pop_back();
			}
			return token;
		};

		const std::string trimmed = trimAscii(rawText);
		if (trimmed.empty() || members.empty()) {
			return {};
		}

		std::vector<uint32_t> allRecipients;
		allRecipients.reserve(members.size());
		for (const auto &member : members) {
			allRecipients.push_back(member.guid);
		}

		// Priority 1: match full bot name prefix (longest names first) + whitespace + message.
		const std::string body = (!trimmed.empty() && trimmed.front() == '@') ? trimAscii(trimmed.substr(1)) : trimmed;
		const std::string lowerBody = toLowerAscii(body);
		std::vector<const PartyChatMember*> byNameLength;
		byNameLength.reserve(members.size());
		for (const auto &member : members) {
			if (!member.name.empty()) {
				byNameLength.push_back(&member);
			}
		}
		std::sort(byNameLength.begin(), byNameLength.end(), [](const PartyChatMember* a, const PartyChatMember* b) {
			return a->name.size() > b->name.size();
		});
		for (const auto* member : byNameLength) {
			const std::string lowerName = toLowerAscii(trimAscii(member->name));
			if (lowerName.empty() || lowerBody.size() <= lowerName.size() || lowerBody.rfind(lowerName, 0) != 0) {
				continue;
			}
			size_t after = lowerName.size();
			if (after < body.size() && (body[after] == ':' || body[after] == ',')) {
				++after;
			}
			if (after >= body.size() || !isSpace(static_cast<unsigned char>(body[after]))) {
				continue;
			}
			const std::string rest = trimAscii(body.substr(after));
			if (rest.empty()) {
				continue;
			}
			std::vector<uint32_t> matched;
			for (const auto &candidate : members) {
				if (toLowerAscii(trimAscii(candidate.name)) == lowerName) {
					matched.push_back(candidate.guid);
				}
			}
			return { std::move(matched), rest, true };
		}

		// Priority 2: inspect first token when followed by a non-empty message.
		size_t ws = 0;
		while (ws < trimmed.size() && !isSpace(static_cast<unsigned char>(trimmed[ws]))) {
			++ws;
		}
		const std::string rest = ws < trimmed.size() ? trimAscii(trimmed.substr(ws)) : "";
		if (!rest.empty()) {
			const std::string token = stripTargetPunct(toLowerAscii(trimmed.substr(0, ws)));
			static constexpr std::array<const char*, 4> kGroupAliases { "all", "todos", "grupo", "party" };
			if (std::find(kGroupAliases.begin(), kGroupAliases.end(), token) != kGroupAliases.end()) {
				return { std::move(allRecipients), rest, false };
			}

			// 2b. First name of a bot in the party.
			std::vector<uint32_t> firstNameMatched;
			for (const auto &member : members) {
				const std::string lowerMemberName = toLowerAscii(trimAscii(member.name));
				size_t nameEnd = 0;
				while (nameEnd < lowerMemberName.size() && !isSpace(static_cast<unsigned char>(lowerMemberName[nameEnd]))) {
					++nameEnd;
				}
				if (nameEnd > 0 && lowerMemberName.substr(0, nameEnd) == token) {
					firstNameMatched.push_back(member.guid);
				}
			}
			if (!firstNameMatched.empty()) {
				return { std::move(firstNameMatched), rest, true };
			}

			// 2c. Base vocation aliases.
			uint8_t targetVocation = 0;
			static constexpr std::array<const char*, 6> kSorcAliases { "sorcerer", "sorcerers", "sorc", "sorcs", "ms", "mss" };
			static constexpr std::array<const char*, 8> kDruidAliases { "druid", "druids", "druida", "druidas", "ed", "eds", "healer", "healers" };
			static constexpr std::array<const char*, 8> kPaladinAliases { "paladin", "paladins", "paladino", "paladinos", "pally", "pala", "rp", "rps" };
			static constexpr std::array<const char*, 8> kKnightAliases { "knight", "knights", "kina", "kinas", "ek", "eks", "tank", "tanks" };
			if (std::find(kSorcAliases.begin(), kSorcAliases.end(), token) != kSorcAliases.end()) {
				targetVocation = 1;
			} else if (std::find(kDruidAliases.begin(), kDruidAliases.end(), token) != kDruidAliases.end()) {
				targetVocation = 2;
			} else if (std::find(kPaladinAliases.begin(), kPaladinAliases.end(), token) != kPaladinAliases.end()) {
				targetVocation = 3;
			} else if (std::find(kKnightAliases.begin(), kKnightAliases.end(), token) != kKnightAliases.end()) {
				targetVocation = 4;
			}
			if (targetVocation != 0) {
				std::vector<uint32_t> vocMatched;
				for (const auto &member : members) {
					if (member.baseVocation == targetVocation) {
						vocMatched.push_back(member.guid);
					}
				}
				return { std::move(vocMatched), rest, true };
			}
		}

		return { std::move(allRecipients), trimmed, false };
	}

	struct DynamicPartyCandidate {
		uint32_t guid = 0;
		uint32_t leaderGuid = 0;
		bool inStaticRoster = false;
		bool previouslyDynamic = false;
	};

	/** Deterministically select non-static human-party bots up to per-party and global caps. */
	inline std::vector<uint32_t> selectDynamicPartyPilots(
		const std::vector<DynamicPartyCandidate> &candidates,
		size_t maxBotsPerParty,
		size_t maxDynamicTotal
	) {
		std::unordered_map<uint32_t, size_t> partyCount;
		std::vector<DynamicPartyCandidate> dynamicPool;
		dynamicPool.reserve(candidates.size());

		for (const auto &candidate : candidates) {
			if (candidate.guid == 0 || candidate.leaderGuid == 0) {
				continue;
			}
			if (candidate.inStaticRoster) {
				++partyCount[candidate.leaderGuid];
			} else {
				dynamicPool.push_back(candidate);
			}
		}

		std::sort(dynamicPool.begin(), dynamicPool.end(), [](const DynamicPartyCandidate &a, const DynamicPartyCandidate &b) {
			if (a.previouslyDynamic != b.previouslyDynamic) {
				return a.previouslyDynamic > b.previouslyDynamic;
			}
			return a.guid < b.guid;
		});

		std::vector<uint32_t> selected;
		for (const auto &candidate : dynamicPool) {
			if (selected.size() >= maxDynamicTotal) {
				break;
			}
			auto &count = partyCount[candidate.leaderGuid];
			if (count >= maxBotsPerParty) {
				continue;
			}
			++count;
			selected.push_back(candidate.guid);
		}
		return selected;
	}

	/** Decode UTF-8 into ISO-8859-1 (Latin-1) with ASCII typography fallbacks for Tibia client text. */
	inline std::string utf8ToLatin1(const std::string &utf8) {
		std::string out;
		out.reserve(utf8.size());
		size_t i = 0;
		const size_t n = utf8.size();
		while (i < n) {
			const auto b0 = static_cast<unsigned char>(utf8[i]);
			if (b0 < 0x80) {
				out.push_back(static_cast<char>(b0));
				++i;
				continue;
			}
			uint32_t cp = 0;
			size_t len = 0;
			if (b0 >= 0xC2 && b0 <= 0xDF && i + 1 < n) {
				const auto b1 = static_cast<unsigned char>(utf8[i + 1]);
				if ((b1 & 0xC0) == 0x80) {
					cp = (static_cast<uint32_t>(b0 & 0x1F) << 6) | static_cast<uint32_t>(b1 & 0x3F);
					len = 2;
				}
			} else if (b0 >= 0xE0 && b0 <= 0xEF && i + 2 < n) {
				const auto b1 = static_cast<unsigned char>(utf8[i + 1]);
				const auto b2 = static_cast<unsigned char>(utf8[i + 2]);
				if ((b1 & 0xC0) == 0x80 && (b2 & 0xC0) == 0x80
				    && !(b0 == 0xE0 && b1 < 0xA0) && !(b0 == 0xED && b1 >= 0xA0)) {
					cp = (static_cast<uint32_t>(b0 & 0x0F) << 12)
						| (static_cast<uint32_t>(b1 & 0x3F) << 6)
						| static_cast<uint32_t>(b2 & 0x3F);
					len = 3;
				}
			} else if (b0 >= 0xF0 && b0 <= 0xF4 && i + 3 < n) {
				const auto b1 = static_cast<unsigned char>(utf8[i + 1]);
				const auto b2 = static_cast<unsigned char>(utf8[i + 2]);
				const auto b3 = static_cast<unsigned char>(utf8[i + 3]);
				if ((b1 & 0xC0) == 0x80 && (b2 & 0xC0) == 0x80 && (b3 & 0xC0) == 0x80
				    && !(b0 == 0xF0 && b1 < 0x90) && !(b0 == 0xF4 && b1 > 0x8F)) {
					cp = (static_cast<uint32_t>(b0 & 0x07) << 18)
						| (static_cast<uint32_t>(b1 & 0x3F) << 12)
						| (static_cast<uint32_t>(b2 & 0x3F) << 6)
						| static_cast<uint32_t>(b3 & 0x3F);
					len = 4;
				}
			}
			if (len == 0) {
				out.push_back(static_cast<char>(b0));
				++i;
				continue;
			}
			if (cp <= 0xFF) {
				out.push_back(static_cast<char>(cp));
			} else if (cp == 0x2013 || cp == 0x2014) {
				out.push_back('-');
			} else if (cp == 0x2018 || cp == 0x2019) {
				out.push_back('\'');
			} else if (cp == 0x201C || cp == 0x201D) {
				out.push_back('"');
			} else if (cp == 0x2026) {
				out.append("...");
			}
			i += len;
		}
		return out;
	}

	/** Ensure player text is valid UTF-8 before JSON serialization (transcoding ISO-8859-1 if invalid UTF-8). */
	inline std::string latin1ToUtf8(const std::string &input) {
		size_t i = 0;
		const size_t n = input.size();
		bool validUtf8 = true;
		while (i < n) {
			const auto b0 = static_cast<unsigned char>(input[i]);
			if (b0 < 0x80) {
				++i;
			} else if (b0 >= 0xC2 && b0 <= 0xDF && i + 1 < n
			           && (static_cast<unsigned char>(input[i + 1]) & 0xC0) == 0x80) {
				i += 2;
			} else if (b0 >= 0xE0 && b0 <= 0xEF && i + 2 < n
			           && (static_cast<unsigned char>(input[i + 1]) & 0xC0) == 0x80
			           && (static_cast<unsigned char>(input[i + 2]) & 0xC0) == 0x80
			           && !(b0 == 0xE0 && static_cast<unsigned char>(input[i + 1]) < 0xA0)
			           && !(b0 == 0xED && static_cast<unsigned char>(input[i + 1]) >= 0xA0)) {
				i += 3;
			} else if (b0 >= 0xF0 && b0 <= 0xF4 && i + 3 < n
			           && (static_cast<unsigned char>(input[i + 1]) & 0xC0) == 0x80
			           && (static_cast<unsigned char>(input[i + 2]) & 0xC0) == 0x80
			           && (static_cast<unsigned char>(input[i + 3]) & 0xC0) == 0x80
			           && !(b0 == 0xF0 && static_cast<unsigned char>(input[i + 1]) < 0x90)
			           && !(b0 == 0xF4 && static_cast<unsigned char>(input[i + 1]) > 0x8F)) {
				i += 4;
			} else {
				validUtf8 = false;
				break;
			}
		}
		if (validUtf8) {
			return input;
		}
		std::string out;
		out.reserve(n * 2);
		for (const char ch : input) {
			const auto b = static_cast<unsigned char>(ch);
			if (b < 0x80) {
				out.push_back(static_cast<char>(b));
			} else {
				out.push_back(static_cast<char>(0xC0 | (b >> 6)));
				out.push_back(static_cast<char>(0x80 | (b & 0x3F)));
			}
		}
		return out;
	}

	inline nlohmann::json telemetry(const std::string &world, uint32_t guid, uint64_t sequence, int64_t captured, uint64_t deaths, const std::string &phase, bool owned = false) {
		return { { "version", 1 }, { "type", "telemetry" }, { "world", world }, { "bot_id", guid },
		         { "sequence", sequence }, { "captured_ms", captured }, { "deaths", deaths }, { "phase", phase }, { "model_owned", owned } };
	}

	inline nlohmann::json telemetryStatus(const std::string &world, uint32_t guid, int64_t captured, uint64_t issued, uint64_t accepted, uint64_t pendingFrames, uint64_t pendingBytes, uint64_t overflowFrames, uint64_t discardedFrames) {
		return { { "version", 1 }, { "type", "telemetry_status" }, { "world", world }, { "bot_id", guid },
		         { "captured_ms", captured }, { "issued_sequence", issued }, { "accepted_sequence", accepted },
		         { "pending_frames", pendingFrames }, { "pending_bytes", pendingBytes },
		         { "overflow_frames", overflowFrames }, { "discarded_frames", discardedFrames } };
	}

	// Each packet type the wire fixture covers (observation, telemetry,
	// telemetry_status and outcome) starts from a builder here, so the fixture
	// (tests/contracts/brain-wire.jsonl) can rebuild each sample with the same
	// builder the live engine calls. The fixture compares the keys these builders
	// write. It does not cover keys the engine adds afterwards (run_nonce,
	// fence_nonce and fault, in bot_brain_channel.hpp), the keys of nested objects
	// the engine assembles itself and passes in, nor the two game-to-worker packets
	// written entirely inline, hello and the telemetry_admitted reply.
	inline nlohmann::json observationBot(uint32_t guid, const std::string &name, uint32_t level, uint8_t vocation, const std::string &state, const nlohmann::json &position, int health, int mana, uint32_t potions, uint64_t xp, bool alive, const std::string &objective, bool objectiveRunning, uint32_t objectiveDefeats) {
		return { { "id", guid }, { "name", name }, { "level", level }, { "vocation", vocation }, { "state", state }, { "position", position }, { "health", health }, { "mana", mana }, { "potions", potions }, { "xp", xp }, { "alive", alive }, { "objective", objective }, { "objective_running", objectiveRunning }, { "objective_defeats", objectiveDefeats } };
	}

	inline nlohmann::json observation(const std::string &world, uint64_t sequence, int64_t captured, const std::string &lease, uint32_t objectiveGeneration, const std::string &mode, const nlohmann::json &bot, const nlohmann::json &party, bool autonomous, const nlohmann::json &actions, const nlohmann::json &nearby, const nlohmann::json &messages) {
		return { { "version", 1 }, { "type", "observation" }, { "world", world }, { "sequence", sequence }, { "captured_ms", captured }, { "lease", lease }, { "objective_generation", objectiveGeneration }, { "mode", mode }, { "bot", bot }, { "party", party }, { "autonomous", autonomous }, { "actions", actions }, { "nearby", nearby }, { "messages", messages } };
	}

	inline nlohmann::json outcome(const std::string &world, uint32_t guid, const std::string &actionId, const std::string &status, const std::string &reason, const nlohmann::json &metrics = nlohmann::json::object()) {
		return { { "version", 1 }, { "type", "outcome" }, { "world", world }, { "bot_id", guid }, { "action_id", actionId }, { "status", status }, { "reason", reason }, { "metrics", metrics } };
	}

	// Used by both the live candidate projector and the movement guard.
	inline bool partyReady(const nlohmann::json &members, const nlohmann::json &origin) {
		for (const auto &member : members) {
			const auto &position = member.at("position");
			if (!member.at("online").get<bool>() || member.at("health").get<int>() < 60
			    || position.at(2) != origin.at(2)
			    || std::abs(position.at(0).get<int>() - origin.at(0).get<int>()) > 6
			    || std::abs(position.at(1).get<int>() - origin.at(1).get<int>()) > 6) {
				return false;
			}
		}
		return true;
	}

	inline std::string validate(const nlohmann::json &intent, const nlohmann::json &offered, const nlohmann::json &current, int64_t now) {
		try {
			if (!intent.is_object() || intent.size() != 10 || intent.at("version") != 1 || intent.at("type") != "intent") {
				return "invalid_contract";
			}
			if (!intent.at("action_id").is_string() || intent.at("action_id").get<std::string>().empty()
			    || intent.at("action_id").get<std::string>().size() > 80) {
				return "invalid_action_id";
			}
			for (const auto* field : { "world", "lease", "objective_generation" }) {
				if (intent.at(field) != offered.at(field) || offered.at(field) != current.at(field)) {
					return "obsolete_generation";
				}
			}
			if (intent.at("bot_id") != offered.at("bot").at("id") || offered.at("bot").at("id") != current.at("bot").at("id")
			    || intent.at("observation_sequence") != offered.at("sequence")) {
				return "invalid_observation";
			}
			if (offered.at("party").is_null() || current.at("party").is_null()) {
				if (!offered.at("party").is_null() || !current.at("party").is_null()
				    || !offered.value("autonomous", false) || !current.value("autonomous", false)) {
					return "invalid_contract";
				}
			} else if (offered.at("party").at("leader_id") != current.at("party").at("leader_id")) {
				return "authority_changed";
			}
			if (!current.at("bot").at("alive").get<bool>()) {
				return "bot_unavailable";
			}
			if (offered.at("bot").at("position").at(2) != current.at("bot").at("position").at(2)) {
				return "floor_changed";
			}
			const auto &id = intent.at("candidate_id");
			const auto &actions = offered.at("actions");
			auto action = std::find_if(actions.begin(), actions.end(), [&](const auto &item) { return item.at("id") == id; });
			if (action == actions.end()) {
				return "unknown_candidate";
			}
			if (action->value("action", "") == "travel") {
				const auto &origin = offered.at("bot").at("town_id");
				if (!offered.at("party").is_null() || !current.at("party").is_null()
				    || offered.at("bot").at("objective_running") != false || current.at("bot").at("objective_running") != false
				    || !origin.is_number_integer() || origin <= 0 || origin != current.at("bot").at("town_id")) {
					return "departure_changed";
				}
			}
			const auto &fresh = current.at("actions");
			if (std::none_of(fresh.begin(), fresh.end(), [&](const auto &item) { return item.at("id") == id; })) {
				return "candidate_no_longer_eligible";
			}
			const int64_t expiry = intent.at("expires_ms").get<int64_t>();
			if (expiry > offered.at("captured_ms").get<int64_t>() + action->at("ttl_ms").template get<int64_t>()) {
				return "extended_deadline";
			}
			if (now > expiry) {
				return "expired";
			}
			return "";
		} catch (const nlohmann::json::exception &) {
			return "invalid_contract";
		}
	}

} // namespace botbrain
