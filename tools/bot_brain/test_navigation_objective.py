"""Exercise real intent admission and cross-floor navigation budget boundaries.

Uses the production protocol validator, intent admission, plannerReplan,
startFloorChange and the early cross-floor goTo branch. A C++ compiler and
nlohmann headers are required; no game, database, Docker, or provider is used.
Run: python3 tools/bot_brain/test_navigation_objective.py --include /path/to/include
"""

import argparse
import csv
import os
import subprocess
import tempfile
from pathlib import Path

root = Path(__file__).resolve().parents[2]
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument(
    "--include", type=Path, default=os.environ.get("CANARY_TEST_INCLUDE")
)
args = parser.parse_args()
candidates = (
    [args.include]
    if args.include
    else [
        Path("/tmp/canary-test-deps/include"),
        root / "vcpkg_installed/x64-linux/include",
        Path("/usr/include"),
    ]
)
include = next(
    (path for path in candidates if path and (path / "nlohmann/json.hpp").is_file()),
    None,
)
if include is None:
    raise SystemExit(
        "Set --include or CANARY_TEST_INCLUDE to headers containing nlohmann/json.hpp"
    )

brain_source = (root / "src/creatures/players/bot/bot_brain.cpp").read_text()
tick_source = (root / "src/creatures/players/bot/bot_tick.cpp").read_text()
nav_source = (root / "src/creatures/players/bot/bot_nav.cpp").read_text()


def function_source(text: str, signature: str, indentation: str = "") -> str:
    start = text.index(signature)
    return text[
        start : text.index(f"\n{indentation}}}\n", start) + len(indentation) + 3
    ]


intent_start = brain_source.index('\t\t\tif (type != "intent")')
intent_start = brain_source.index(
    '\t\t\tconst auto id = packet.at("action_id")', intent_start
)
intent_end = brain_source.index("\n\t\t} catch (const std::exception &)", intent_start)
admission = brain_source[intent_start:intent_end]
activation_start = tick_source.index("if (bot.activatedAt > 0 && OTSYS_TIME()", tick_source.index("void BotEngine::doIdle("))
activation_fallback = tick_source[activation_start:tick_source.index("bool pzLocked =", activation_start)]
remember = function_source(brain_source, "\tvoid rememberOutcome(", "\t")
start_floor_change = function_source(tick_source, "void BotEngine::startFloorChange(")
wide_helper = function_source(nav_source, "bool BotEngine::goToWide(")
replan = function_source(nav_source, "void BotEngine::plannerReplan(").replace(
    "void BotEngine::plannerReplan(", "void BotEngine::plannerReplanActual(", 1
)
go_start = nav_source.index("bool BotEngine::goTo(")
go_end = nav_source.index(
    "\t// Allow A* to path onto the destination FC tile", go_start
)
go_to = nav_source[go_start:go_end] + "\treturn false;\n}\n"

source = r"""
#include <algorithm>
#include <array>
#include <chrono>
#include <cassert>
#include <cstdint>
#include <deque>
#include <iostream>
#include <memory>
#include <string>
#include <unordered_map>
#include <unordered_set>
#include <vector>
#include "creatures/players/bot/bot_brain_protocol.hpp"
using Json=nlohmann::json;
static int64_t nowMs=1000;
int64_t OTSYS_TIME() { return nowMs; }
struct Position { uint16_t x=0,y=0;uint8_t z=7;
 static int getDiagonalDistance(Position a, Position b) {return std::max(std::abs(a.x-b.x),std::abs(a.y-b.y));}
 bool operator==(const Position&) const = default; };
bool isAtPosition(Position a,Position b,int32_t range) {
 return a.z==b.z && std::max(std::abs(int32_t(a.x)-b.x),std::abs(int32_t(a.y)-b.y))<=range;
}
struct Creature { bool getMonster() { return false; }int getHealth() { return 1; }uint32_t getID() { return 9; } };
struct Party {};
struct Player {
 bool chaseMode=true;std::vector<int> listWalkDir{1,1};Position position{32372,32103,7};
 Position getPosition() { return position; }uint64_t getExperience() { return 100; }
 int32_t getStorageValue(uint32_t) { return -1; }
 std::shared_ptr<Party> getParty() { return nullptr; }
 void setChaseMode(bool value) { chaseMode=value; }void setFollowCreature(std::nullptr_t) {}
 void stopWalk() { listWalkDir.clear(); }void stopEventWalk() {}
 void setAttackedCreature(std::shared_ptr<Creature>) {}
 void setBotAllowFcPos(Position) {}void clearBotAllowFcPos() {}
};
enum class FloorChangeState { NONE,SCANNING };
enum class BotAIState { IDLE,TRAVELING,HUNTING };
struct ZTransition {};
struct BotState {
 int64_t activatedAt=0;
 uint32_t guid=1,huntScriptId=0,huntTargetId=0;bool hasWalkTarget=false,followingCityRoute=false;
 BotAIState state=BotAIState::IDLE;Position currentPos{32372,32103,7},fcTargetPos;
 FloorChangeState fcState=FloorChangeState::NONE;bool fcGoDown=false;
 std::vector<ZTransition> fcTransitions;size_t fcTransIdx=0;uint8_t fcPreZ=0,fcAttempts=0;
 int64_t fcStartTime=0;std::unordered_set<uint32_t> huntIgnoredMonsters;
 std::shared_ptr<Player> player=std::make_shared<Player>();auto getPlayer() { return player; }
};
struct ZPlannedHop { struct Portal { Position pos;bool goesDown=false; } portal; };
struct CountingCounterMap:std::unordered_map<uint32_t,uint8_t> {
 int erasures=0;
 size_t erase(uint32_t guid) { ++erasures;return std::unordered_map<uint32_t,uint8_t>::erase(guid); }
} s_fcConsecutiveFailures;
std::unordered_map<uint32_t,int> s_plannerLeg,s_zLegPlan,s_plannedHop;
std::unordered_map<uint32_t,ZPlannedHop> s_plannedFc;
std::unordered_map<uint64_t,int64_t> s_zPortalBlacklist;
std::unordered_set<uint32_t> s_plannerForceFresh;
bool zGraphReady_=false;
struct Town { uint32_t id; Position getTemplePosition() { return id==9 ? Position{32957,32076,7} : id==15 ? Position{32594,32745,7} : Position{32369,32241,7}; } };
struct Towns { std::shared_ptr<Town> getTown(uint32_t id) { return std::make_shared<Town>(id); } };
struct FakeGame {
 struct Map { Towns towns; } map;
 std::shared_ptr<Creature> getCreatureByID(uint32_t) { return nullptr; }
};
FakeGame& g_game() { static FakeGame game;return game; }
namespace botbrain {
 struct Session {
  FarmineReturn farmine;
  SummitReturn summit;
  std::optional<PatrolRope> patrolRope;
  std::unordered_map<std::string,Json> outcomes;std::deque<Json> offers;
  std::string actionId,action="follow";int64_t started=0,targetUntil=0,lastMove=0;
  uint64_t xp=0;uint32_t potions=0,generation=0,script=0,target=0;
  uint32_t leader=0,lastHuntScript=0,retreatScript=0;size_t retreatWaypoint=0,retreatLimit=0;
  std::array<uint16_t,3> home{};double danger=0;int supplyStep=0;
 };
 void retainTarget(uint32_t,const std::shared_ptr<Creature>&) {}
}
struct Channel { std::vector<Json> sent;void send(const Json& packet) { sent.push_back(packet); } };
struct Runtime { std::string world="qa",mode="active";uint32_t autonomous=1;
 bool isAutonomous(uint32_t guid) const {return guid==autonomous;}
 std::vector<uint32_t> allPilots() const {return {autonomous};}
 std::unordered_map<uint32_t,botbrain::Session> sessions;
 std::shared_ptr<Channel> channel=std::make_shared<Channel>(); };
std::unordered_map<uint32_t,bool> brainPreviousChase;
std::unordered_map<uint32_t,int> brainCombat,activeHunts_;
std::unordered_map<std::string,uint32_t> activeSpawnGroups_;
enum class WaypointType { NODE, ROPE, STAND, TELEPORT, OTHER };
struct Waypoint { Position pos; WaypointType type; uint16_t itemId=0;std::string extraData;bool isWalkOnFc=false; };
namespace botnav {
 enum class ZPortalKind { ROPE_SPOT, LADDER };
 struct ZPortal { Position pos,landing; ZPortalKind kind; };
 struct ZPortalGraph {
  ZPortal portal{{32888,32872,10},{32888,32873,9},ZPortalKind::ROPE_SPOT};
  template<class F> void forEachOnFloorNear(uint8_t z,Position pos,int radius,F visit) const {
   if(z==portal.pos.z && Position::getDiagonalDistance(pos,portal.pos)<=radius) visit(0,portal);
  }
 };
}
botnav::ZPortalGraph zGraph_;
struct HuntScript {
 uint32_t id;std::string spawnGroup;uint32_t townId=8;
 bool enabled=true,isQuest=false;std::string scriptCategory="hunt";
 std::vector<Waypoint> travelFromWaypoints,patrolWaypoints;
};
botbrain::RetreatWaypoint routePoint(const Waypoint &wp) { return {wp.pos.x,wp.pos.y,wp.pos.z,wp.type==WaypointType::TELEPORT}; }
HuntScript cave(uint32_t id) {
 HuntScript h{id,"spiders",15};
 /* CAVE_DATA */
 return h;
}
struct BotAudPathScope {
 BotAudPathScope(BotState*,const char*,Position,Position,int32_t) {}
 void result(const char*) {} void ok(const char*,size_t) {}
};
int64_t s_wideTickStamp=0,s_tickBodyStartMs=0,s_wide60sUsMax=0;
uint32_t s_wide60sCooldownSkips=0,s_wideThisTick=0,s_wide60sDeferred=0,s_wide60sMaxPerTick=0;
uint32_t s_wide60sRuns=0,s_wide60sFcLeg=0,s_legWideFail=0,s_legWideOk=0,s_wide60sOk=0;
std::vector<uint32_t> s_wide60sUs;
bool lastWideDeferred_=false;
std::vector<HuntScript> huntScripts_{{77,"wasps"}};
constexpr int ApproachingShop=0;
using Direction=int;
struct FindPathParams { bool fullPathSearch=false,clearSight=true,allowDiagonal=false,keepDistance=true;
 int32_t maxSearchDist=0,minTargetDist=0,maxTargetDist=0; };
struct FrozenPathingConditionCall { explicit FrozenPathingConditionCall(Position) {} };
struct BotAStarNodes { static constexpr int32_t BOT_MAX_NODES=4096; };
constexpr int32_t PATH_WIDE_DIST=200;
int astarCalls=0;
bool isWalkOnFcTile(Position) { return false; }
bool botGetPathMatchingCond(const std::shared_ptr<Player>&,Position,std::vector<Direction>&,
 FrozenPathingConditionCall,const FindPathParams& fpp,int32_t maxNodes,std::nullptr_t,std::nullptr_t,botbrain::RetreatPath*) {
 ++astarCalls;assert(maxNodes==4096 && fpp.maxSearchDist==200);return false;
}
namespace fmt { template<class... T> std::string format(const char*,T&&...) { return {}; } }
"""
source += function_source(brain_source, "\tstd::optional<botbrain::PatrolRope> patrolRopeExit(", "\t")
source += remember
source += r"""
struct BotEngine {
 Runtime runtime;Runtime* brain_=&runtime;BotState bot;Json current;
 bool owned=true;int replans=0;
 int trips=0;
 int rescues=0;
 void teleportToTemple(BotState&) { ++rescues; }
 void firstIdleTick(BotState& bot) {
"""
source += activation_fallback
source += r"""
 }
 void beginBrainTravel(BotState& b,uint32_t town) { assert(&b==&bot && town==12); ++trips; }
 bool brainOwns(uint32_t) { return owned; }
 Json observeBrain(BotState&) { return current; }
 uint32_t brainPotions(const std::shared_ptr<Player>&) { return 40; }
 uint32_t findNearestTown(Position p) { return p.z==4 && p.x>=33072 && p.x<=33073 ? 9 : 8; }
 void finishBrain(BotState&,const char*,const char*) {}
 bool zPlanNextHop(BotState&,const Position&,ZPlannedHop&) { return false; }
 void startFloorChange(BotState&,bool,const Position&);
 bool goTo(BotState&,const Position&,int32_t);
 bool goToWide(BotState&,const Position&,int32_t,const char* site="PLAN",bool* searched=nullptr,botbrain::RetreatPath* retreat=nullptr);
 void castLog(BotState&,const std::string&) {}
 void botStartAutoWalk(BotState&,const std::shared_ptr<Player>& player,const std::vector<Direction>& dirs) {
  player->listWalkDir=dirs;
 }
 void plannerReplanActual(BotState&,const std::shared_ptr<Player>&);
 void plannerReplan(BotState& b,const std::shared_ptr<Player>& player) { ++replans;plannerReplanActual(b,player); }
 void accept(const std::vector<Json>& packets) {
  const auto guid=bot.guid;auto* bot=&this->bot;auto& session=brain_->sessions[guid];const auto now=nowMs;
  for(const auto& packet:packets) {
"""
source += admission
source += r"""
  }
 }
};
"""
source += start_floor_change + replan + go_to + wide_helper
source += r"""
Json offer(BotEngine& engine) {
 auto& session=engine.brain_->sessions[1];
 Json actions=Json::array();
 for(const auto& pair:std::vector<std::pair<std::string,std::string>>{
  {"hunt:77","hunt"},{"retreat","retreat"},{"resupply","resupply"},{"follow","follow"},
  {"travel:12","travel"},{"hold","hold"},{"continue","continue"},{"target:9","target"}})
  actions.push_back({{"id",pair.first},{"action",pair.second},{"ttl_ms",5000}});
 engine.current={{"world","qa"},{"lease","qa:1:"+std::to_string(session.generation)},
  {"objective_generation",session.generation},{"sequence",session.offers.size()+1},
  {"captured_ms",nowMs},{"party",nullptr},{"autonomous",true},
  {"bot",{{"id",1},{"alive",true},{"position",{32372,32103,7}},{"town_id",8},{"objective_running",false}}},{"actions",actions}};
 session.offers.push_back(engine.current);return engine.current;
}
Json intent(const Json& observation,const std::string& candidate,const std::string& id="new") {
 return {{"version",1},{"type","intent"},{"world","qa"},{"bot_id",1},{"action_id",id},
  {"lease",observation.at("lease")},{"objective_generation",observation.at("objective_generation")},
  {"observation_sequence",observation.at("sequence")},{"candidate_id",candidate},{"expires_ms",nowMs+4000}};
}
void reset() {
 nowMs=1000;s_fcConsecutiveFailures.clear();s_fcConsecutiveFailures.erasures=0;
 s_fcConsecutiveFailures[1]=5;s_fcConsecutiveFailures[2]=4;
 s_plannerLeg={{1,1},{2,2}};s_zLegPlan={{1,1},{2,2}};s_plannedHop={{1,1},{2,2}};
 s_zPortalBlacklist={{42,999999}};astarCalls=0;
 s_plannedFc.clear();s_plannerForceFresh.clear();brainPreviousChase.clear();brainCombat.clear();
 activeHunts_.clear();activeSpawnGroups_.clear();
}
int main(int argc,char** argv) {
 assert(argc==2);std::string scenario=argv[1];reset();BotEngine engine;
 auto observation=offer(engine);auto& session=engine.brain_->sessions[1];
 if(scenario=="venore_summit") {
  for(const Position at:std::array<Position,7>{{{33072,32170,4},{33072,32171,4},{33072,32172,4},
                                               {33073,32170,4},{33073,32171,4},{33073,32172,4},{33073,32173,4}}}) {
   BotEngine probe;auto& state=probe.runtime.sessions[1];
   probe.bot.player->position=at;state.lastHuntScript=403;
   probe.accept({intent(offer(probe),"retreat")});
   assert(probe.runtime.channel->sent.back().at("status")=="accepted");
   assert(state.summit.active && state.summit.step==0 && !state.patrolRope);
  }
 } else if(scenario=="cave378" || scenario=="cave20") {
  const auto script=cave(scenario=="cave378" ? 378 : 20);
  huntScripts_={script};zGraphReady_=true;
  size_t lower=0,upper=0;
  for(const auto& step:script.patrolWaypoints) {
   BotEngine probe;auto& state=probe.runtime.sessions[1];
   state.lastHuntScript=script.id;probe.bot.player->position=step.pos;
   auto o=offer(probe);
   probe.accept({intent(o,"retreat")});
   assert(state.home[0]==32594 && state.home[1]==32745 && state.home[2]==7);
   assert(state.retreatScript==script.id && state.retreatWaypoint<state.retreatLimit);
   assert(!state.summit.active);
   assert(state.patrolRope.has_value()==(step.pos.z==10));
   if(step.pos.z==10) ++lower;else ++upper;
  }
  assert(lower==(script.id==378 ? 43 : 20) && upper==(script.id==378 ? 27 : 8));
 } else if(scenario=="cave_guards") {
  auto script=cave(378);
  const botbrain::RetreatWaypoint at{32950,32919,10},home{32594,32745,7};
  auto allowed=[&] {return patrolRopeExit(script,at,home,&zGraph_).has_value();};
  assert(allowed());
  assert(!patrolRopeExit(script,at,home,nullptr));
  assert(!patrolRopeExit(script,{32990,32919,10},home,&zGraph_));
  zGraph_.portal.kind=botnav::ZPortalKind::LADDER;assert(!allowed());
  zGraph_.portal.kind=botnav::ZPortalKind::ROPE_SPOT;
  zGraph_.portal.landing.z=11;assert(!allowed());zGraph_.portal.landing.z=9;
  script.patrolWaypoints.back().type=WaypointType::NODE;assert(!allowed());
  script=cave(378);script.patrolWaypoints.end()[-3].type=WaypointType::TELEPORT;assert(!allowed());
  script=cave(378);script.travelFromWaypoints.front().type=WaypointType::TELEPORT;assert(!allowed());
  script=cave(378);script.travelFromWaypoints.clear();assert(!allowed());
 } else if(scenario=="new_hunt" || scenario=="new_retreat" || scenario=="new_resupply" || scenario=="new_follow" || scenario=="new_travel") {
  const auto action=scenario.substr(4);const auto candidate=action=="hunt"?"hunt:77":action=="travel"?"travel:12":action;
  auto packet=intent(observation,candidate);
  engine.accept({packet});
  assert(engine.brain_->channel->sent.back().at("status")=="accepted");
  assert(s_fcConsecutiveFailures.erasures==1 && !s_fcConsecutiveFailures.count(1));
  assert(engine.replans==1 && s_plannerForceFresh.count(1));
  assert(!s_plannerLeg.count(1) && !s_zLegPlan.count(1) && !s_plannedHop.count(1));
  assert(s_plannerLeg.at(2)==2 && s_zLegPlan.at(2)==2 && s_plannedHop.at(2)==2);
  assert(!s_plannerForceFresh.count(2) && s_fcConsecutiveFailures.at(2)==4);
  assert(s_zPortalBlacklist.size()==1 && s_zPortalBlacklist.at(42)==999999);
  assert(engine.bot.player->listWalkDir.empty());
  // Exhaustion within this objective is retained on ticks and duplicate acknowledgement.
  s_fcConsecutiveFailures[1]=5;engine.accept({});engine.accept({packet});
  assert(engine.trips==(action=="travel"?1:0));
  assert(s_fcConsecutiveFailures[1]==5 && s_fcConsecutiveFailures.erasures==1 && engine.replans==1);
  assert(!engine.goTo(engine.bot,{32369,32241,8},2));
  assert(s_fcConsecutiveFailures[1]==5 && s_fcConsecutiveFailures.erasures==1);
  // A different accepted ID grants one new per-bot budget.
  auto next=offer(engine);engine.accept({intent(next,candidate,"next")});
  assert(s_fcConsecutiveFailures.erasures==2 && engine.replans==2);
 } else if(scenario.starts_with("cold_")) {
  engine.bot.activatedAt=nowMs;
  if(scenario=="cold_travel" || scenario=="cold_travel_hunt") {
   engine.accept({intent(observation,"travel:12")});
   assert(engine.brain_->channel->sent.back().at("status")=="accepted");
   nowMs+=63000;
  }
  if(scenario=="cold_hunt" || scenario=="cold_travel_hunt") {
   engine.accept({intent(offer(engine),"hunt:77","hunt")});
   assert(engine.brain_->channel->sent.back().at("status")=="accepted");
   nowMs+=300000;
  }
  if(scenario=="cold_idle" || scenario=="cold_rejected") {
   if(scenario=="cold_rejected") {
    engine.current["actions"]=Json::array();
    engine.accept({intent(observation,"travel:12")});
    assert(engine.brain_->channel->sent.back().at("status")=="rejected");
   }
   nowMs+=60000;
   engine.firstIdleTick(engine.bot);
   assert(engine.rescues==0);
   ++nowMs;
  }
  engine.firstIdleTick(engine.bot);
  assert(engine.rescues==(scenario=="cold_idle" || scenario=="cold_rejected" ? 1 : 0));
  assert(engine.bot.activatedAt==0);
 } else if(scenario=="withdrawn_travel" || scenario=="moved_before_travel") {
  auto packet=intent(observation,"travel:12");
  if(scenario=="withdrawn_travel") engine.current["actions"]=Json::array();
  else engine.current["bot"]["town_id"]=17;
  engine.accept({packet});
  assert(engine.brain_->channel->sent.back().at("status")=="rejected");
  assert(engine.brain_->channel->sent.back().at("reason")==
         (scenario=="withdrawn_travel"?"candidate_no_longer_eligible":"departure_changed"));
  assert(engine.trips==0 && s_fcConsecutiveFailures[1]==5 && s_fcConsecutiveFailures.erasures==0 && engine.replans==0);
 } else if(scenario=="duplicate") {
  auto packet=intent(observation,"retreat","old");packet["observation_sequence"]=999;
  session.outcomes["old"]={{"status","accepted"}};engine.accept({packet});
  assert(engine.brain_->channel->sent.back().at("status")=="accepted");
  assert(s_fcConsecutiveFailures[1]==5 && s_fcConsecutiveFailures.erasures==0 && engine.replans==0);
 } else if(scenario=="continue" || scenario=="hold" || scenario=="target") {
  engine.accept({intent(observation,scenario=="target"?"target:9":scenario)});
  assert(engine.brain_->channel->sent.back().at("status")!=("rejected"));
  assert(s_fcConsecutiveFailures[1]==5 && s_fcConsecutiveFailures.erasures==0 && engine.replans==0);
 } else if(scenario=="invalid" || scenario=="stale" || scenario=="invalid_observation" || scenario=="unowned") {
  auto packet=intent(observation,"retreat");
  if(scenario=="invalid") packet["unexpected"]=true;
  if(scenario=="stale") packet["expires_ms"]=nowMs-1;
  if(scenario=="invalid_observation") packet["observation_sequence"]=999;
  if(scenario=="unowned") engine.owned=false;
  engine.accept({packet});
  assert(engine.brain_->channel->sent.back().at("status")=="rejected");
  assert(s_fcConsecutiveFailures[1]==5 && s_fcConsecutiveFailures.erasures==0 && engine.replans==0);
 } else if(scenario=="generic_refused") {
  assert(!engine.goTo(engine.bot,{32369,32241,8},2));
  assert(engine.bot.fcState==FloorChangeState::NONE && s_fcConsecutiveFailures[1]==5);
 } else if(scenario=="generic_started") {
  s_fcConsecutiveFailures[1]=0;
  assert(engine.goTo(engine.bot,{32369,32241,8},2));
  assert(engine.bot.fcState==FloorChangeState::SCANNING && s_fcConsecutiveFailures.erasures==0);
 } else if(scenario=="new_objective_preserves_wide_cooldown") {
  const Position target{32369,32241,7};
  assert(!engine.goToWide(engine.bot,target,2) && astarCalls==1);
  engine.accept({intent(observation,"retreat")});
  assert(engine.replans==1 && s_fcConsecutiveFailures.erasures==1);
  assert(!engine.goToWide(engine.bot,target,2) && astarCalls==1);
  nowMs+=15001;assert(!engine.goToWide(engine.bot,target,2) && astarCalls==2);
 } else { assert(false); }
 std::cout<<"PASS: "<<scenario<<"\n";
}
"""

def cave_data(sid):
    data = root / "data/bot/authored/hunt_waypoints" / f"{sid}.csv"
    lines = [f"if(id=={sid}) {{"]
    with data.open(encoding="utf8") as stream:
        for row in csv.DictReader(line for line in stream if line.strip() and not line.startswith("#")):
            phase = row["phase"]
            if phase not in ("hunt_patrol", "travel_from"):
                continue
            leg = "patrolWaypoints" if phase == "hunt_patrol" else "travelFromWaypoints"
            kind = row["waypoint_type"].upper()
            if kind not in ("NODE", "STAND", "ROPE", "TELEPORT"):
                kind = "OTHER"
            pos = ",".join(str(int(row[f"pos_{axis}"])) for axis in "xyz")
            lines.append(f"h.{leg}.push_back({{{{{pos}}},WaypointType::{kind}}});")
    return "\n".join(lines + ["}"])


source = source.replace("/* CAVE_DATA */", cave_data(378) + cave_data(20))

scenarios = (
    "venore_summit",
    "cave378",
    "cave20",
    "cave_guards",
    "new_hunt",
    "new_retreat",
    "new_resupply",
    "new_follow",
    "new_travel",
    "cold_travel",
    "cold_hunt",
    "cold_travel_hunt",
    "cold_idle",
    "cold_rejected",
    "withdrawn_travel",
    "moved_before_travel",
    "duplicate",
    "continue",
    "hold",
    "target",
    "invalid",
    "stale",
    "invalid_observation",
    "unowned",
    "generic_refused",
    "generic_started",
    "new_objective_preserves_wide_cooldown",
)
with tempfile.TemporaryDirectory() as directory:
    path = Path(directory)
    (path / "navigation_objective.cpp").write_text(source)
    subprocess.run(
        [
            "g++",
            "-std=c++20",
            "-O0",
            "-I",
            str(include),
            "-I",
            str(root / "src"),
            str(path / "navigation_objective.cpp"),
            "-o",
            str(path / "navigation_objective"),
        ],
        check=True,
    )
    failed = []
    for scenario in scenarios:
        result = subprocess.run(
            [str(path / "navigation_objective"), scenario],
            check=False,
            cwd=path,
            capture_output=True,
            text=True,
        )
        if result.returncode:
            failed.append(scenario)
            print(f"FAIL: {scenario}: {result.stderr.strip()}")
        else:
            print(result.stdout.strip())
    if failed:
        raise SystemExit(f"Failed navigation-objective cases: {', '.join(failed)}")
