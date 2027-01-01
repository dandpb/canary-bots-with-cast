"""Replay the real brain movement entry point with a blocked creature walk queue.

This compiles the production travel dispatch, follow/retreat branch and stall detector,
with a fake clock and engine boundaries. No game, map, database or provider needed.
Run: python3 tools/bot_brain/test_movement.py
"""
from pathlib import Path
import re
import subprocess
import tempfile

root = Path(__file__).resolve().parents[2]
brain = (root / "src/creatures/players/bot/bot_brain.cpp").read_text()
nav = (root / "src/creatures/players/bot/bot_nav.cpp").read_text()
header = (root / "src/creatures/players/bot/bot_engine_impl.hpp").read_text()
movement = brain[brain.index("bool BotEngine::hasPlainSummitEntry("):]
movement = movement[:movement.index('\n\tif (session.action == "resupply")')] + "\nreturn false;\n}\n"
tick = (root / "src/creatures/players/bot/bot_tick.cpp").read_text()
start = tick.index("// A pending descent owns")
pending = tick[start:tick.index("// Handle floor change state machine", start)]
detector = nav[nav.index("bool BotEngine::plannerWalkBlocked("):]
detector = detector[:detector.index('// Throw away every cached routing decision')]
threshold = re.search(r"PLANNER_STUCK_MS\s*=\s*(\d+)", header)[1]
protocol = (root / "src/creatures/players/bot/bot_brain_protocol.hpp").read_text()
routes = protocol[protocol.index("struct RetreatWaypoint {"):protocol.index("struct RetreatRouteCandidate {")]
source = r'''
#include <algorithm>
#include <array>
#include <queue>
#include <limits>
#include <functional>
#include <optional>
#include <vector>
#include <cassert>
#include <cstdint>
#include <deque>
#include <iostream>
#include <memory>
#include <string>
#include <unordered_map>
''' + "namespace botbrain {\n" + routes + "}\n" + r'''
namespace fmt {
 template<class... Args> std::string format(const char* message, Args&&...) {return message;}
}
static int64_t nowMs=1000;
int64_t botMonoMs(){ return nowMs; }
int64_t OTSYS_TIME(){ return nowMs; }
struct Position {
 uint16_t x=0,y=0;uint8_t z=7;
 bool operator==(const Position&) const = default;
 static int getDiagonalDistance(Position a,Position b){return std::max(std::abs(a.x-b.x),std::abs(a.y-b.y));}
};
struct Player;
constexpr int TILESTATE_PROTECTIONZONE=1;
struct Tile {
 bool protectedZone=true;
 bool hasFlag(int flag) const {return flag==TILESTATE_PROTECTIONZONE && protectedZone;}
};
struct Party {std::shared_ptr<Player> getLeader(){return nullptr;}};
struct Player {
 Position position;
 Tile tile;
 Position getPosition() const {return position;}
 Tile* getTile() {return &tile;}
 bool isRemoved() const {return false;}
 int getHealth() const {return 100;}
 std::deque<int> listWalkDir;
 void setChaseMode(bool){} void setFollowCreature(std::nullptr_t){} void stopEventWalk(){}
 std::shared_ptr<Party> getParty(){return nullptr;}
};
enum class FloorChangeState { NONE, PENDING };
struct BotState {FloorChangeState fcState=FloorChangeState::NONE; uint32_t guid=1,pendingWalkPauseEventId=0;Position currentPos;
 std::shared_ptr<Player> player=std::make_shared<Player>();
 auto getPlayer(){return player;}
};
struct Session {
 std::array<uint16_t,3> home{32957,32076,7};
 std::string action="retreat",actionId="goal";int64_t started=0,lastMove=0;
 uint32_t retreatScript=0,skipped=0;size_t retreatWaypoint=0,retreatLimit=0;
 std::optional<botbrain::RetreatWaypoint> alternateHome,failedArrival;
 uint32_t lastHuntScript=0,script=0;size_t waypoint=0;
 botbrain::FarmineReturn farmine;
 botbrain::SummitReturn summit;
 botbrain::RetreatExit retreatExit;
 botbrain::RetreatProgress retreatProgress;
 std::optional<botbrain::PatrolRope> patrolRope;
};
enum class WaypointType { NODE, ROPE };
struct Waypoint { Position pos; bool isWalkOnFc=false; WaypointType type=WaypointType::NODE;
 uint32_t itemId=0; std::string extraData; };
struct HuntScript { uint32_t id; std::vector<Waypoint> travelFromWaypoints,travelToWaypoints; };
struct WaypointFollowConfig { std::string logPrefix; bool trackMovementProgress=false; };
struct FollowResult { bool inProgress; };
bool isWalkOnFcTile(Position) { return false; }
struct Game {
 struct Map {
  Tile tile;
  Tile* getTile(Position) {return &tile;}
  bool canWalkTo(const std::shared_ptr<Player>&, Position) {return true;}
 } map;
};
Game& g_game(){static Game game;return game;}
struct Runtime {uint32_t autonomous=1;bool isAutonomous(uint32_t id){return id==autonomous;}std::unordered_map<uint32_t,Session> sessions{{1,Session{}}};};
struct PlannerStuck {Position lastPos;size_t lastQueue=0;int64_t sinceMs=0;};
static std::unordered_map<uint32_t,PlannerStuck> s_plannerStuck;
class BotEngine {
public:
 Runtime runtime;Runtime* brain_=&runtime;int plans=0,replans=0,completed=0;
 std::vector<HuntScript> huntScripts_;
 size_t exposedSteps=0;int blockedPlans=0;Position destination;std::string reason;
 void resetFloorChange(BotState&){++resets;} int resets=0;
 void clearPlannerWalk(uint32_t){}
 int travelSteps=0,resumes=0,actions=0,radius=-1;
 Waypoint action;std::string status;
 // Native ROPE returns false even if useItemEx was called. The bool reports a marker.
 bool marker=false;
 bool handleActionWaypoint(BotState&,const Waypoint& wp){action=wp;++actions;return marker;}
 void stepBrainTravel(BotState&) {++travelSteps;}
 bool followFarmineReturn(BotState&,int64_t) {assert(false);return false;}
 bool resumeRetreat(BotState&,const Position&,int64_t) {++resumes;return false;}
 bool tryRetreatExit(BotState&) {return false;}
 bool isUnsafeWakeTile(BotState&,Position) {return false;}
 FollowResult followWaypoints(BotState&, const std::vector<Waypoint>& steps, size_t& index,
                              uint32_t&, const WaypointFollowConfig&){
  exposedSteps=steps.size();index=steps.size();return {false};
 }
 bool brainOwns(uint32_t){return true;} bool brainSafetyPause(BotState&){return false;}
 void finishBrain(BotState&,const char* result,const char* why){status=result;reason=why;completed++;runtime.sessions[1].actionId.clear();}
 bool planScopedWalk(BotState&,const Position& at,int range){radius=range;destination=at;plans++;return plans>blockedPlans;}
 int probes=0,attacks=0;
 bool searched=false;
 bool goTo(BotState&,const Position& pos,int range){destination=pos;radius=range;return true;}
 bool goToWide(BotState&,const Position&,int,const char*,bool* ran,botbrain::RetreatPath* status){
  ++probes;*ran=searched;*status=botbrain::RetreatPath::Blocked;return false;
 }
 bool tryAttackBlockingMonster(BotState&,const Position*){++attacks;return true;}
 bool tryUseLadder(BotState&,const Position& p,bool){destination=p;return true;}
 bool goToWithDoors(BotState&,const Position&,int){plans++;return true;}
 bool tryFollowLeaderTrail(BotState&,std::shared_ptr<Player>){return false;}
 void castLog(BotState&,const std::string&){}
 bool plannerWalkBlocked(BotState&,const std::shared_ptr<Player>&);
 void plannerReplan(BotState&,const std::shared_ptr<Player>& p){replans++;p->listWalkDir.clear();}
 void pendingDescent(BotState& bot) {
  auto player=bot.getPlayer();
''' + pending + r'''
 }
 bool hasPlainSummitEntry(uint32_t) const;
 bool brainPartyMove(BotState&,const Position&);
};
'''
source += f"constexpr int64_t PLANNER_STUCK_MS={threshold};\n" + detector + movement
source += r'''
// Port Hope hunt 378 ends one floor below its return. Only the native
// player position can confirm the rope action; the follower consumes its
// entire input in one call, so handing off the prefix early fails here.
struct RopeRetreat {
 static constexpr Position home{32594,32745,7}, spot{32888,32872,10}, near{32889,32872,10};
 static constexpr Position landing{32888,32873,9}, first{32886,32876,9};
 BotEngine e;
 BotState b;
 Session& s=e.runtime.sessions.at(1);
 RopeRetreat(){
  nowMs=6000;s_plannerStuck.clear();
  s.lastHuntScript=s.retreatScript=378;s.retreatLimit=2;
  s.patrolRope=botbrain::PatrolRope{{spot.x,spot.y,spot.z},{landing.x,landing.y,landing.z},s.retreatLimit};
  e.huntScripts_={{378,{{first},{{32881,32876,9}}}}};
  b.currentPos=b.player->position=near;b.player->tile.protectedZone=false;
 }
 void tick(int delay=500){nowMs+=delay;assert(e.brainPartyMove(b,home));}
 void pending(int uses) const {
  assert(s.patrolRope && s.retreatScript==378 && s.retreatWaypoint==0 && s.retreatLimit==2);
  assert(e.exposedSteps==0 && e.resumes==0 && e.completed==0 && e.actions==uses);
  if(uses) assert(e.action.type==WaypointType::ROPE && e.action.pos==spot);
 }
 void failed(int uses=1) const {
  assert(e.completed==1 && e.status=="failed" && e.reason=="return_route_unavailable");
  assert(e.exposedSteps==0 && e.resumes==0 && e.actions==uses);
 }
};
void testPatrolRope(){
 using R=RopeRetreat;
 for(Position landed : {R::landing,R::first}){ // exact landing and radius 3
  R r;
  r.b.player->position={32904,32887,10}; // cached position is already next to the rope
  r.tick();r.pending(0);assert(r.e.plans==0);
  r.b.currentPos=r.b.player->position;
  r.tick();assert(r.e.plans==1 && r.e.destination==R::spot && r.e.radius==1);r.pending(0);
  r.b.currentPos=r.b.player->position=R::near;r.b.player->listWalkDir={1};
  r.tick();r.pending(0);
  r.b.player->listWalkDir.clear();r.b.pendingWalkPauseEventId=99;
  r.tick();r.pending(0);assert(r.e.plans==1);
  r.b.pendingWalkPauseEventId=0;r.tick();r.pending(1);
  r.b.currentPos=R::landing; // stale cache, live player is still downstairs
  r.tick();r.pending(1);assert(r.e.plans==1);
  r.b.currentPos=r.b.player->position=landed;r.tick();
  assert(!r.s.patrolRope && r.e.completed==0 && r.e.actions==1);
  if(!r.e.exposedSteps) r.tick();
  assert(r.e.exposedSteps==2 && r.e.actions==1 && r.e.completed==0);}
 // A successful plan with no displacement must not consume the entire objective.
 {R r;r.b.currentPos=r.b.player->position={32904,32887,10};
  for(int i=0;i<90 && !r.e.completed;++i) r.tick();
  r.failed(0);assert(r.e.replans==2);}
 // A long approach with real progress remains admissible.
 {R r;r.b.currentPos=r.b.player->position={32904,32887,10};
  for(int i=0;i<6;++i){r.tick(10000);r.pending(0);r.b.currentPos.x-=2;r.b.player->position=r.b.currentPos;}
  r.b.currentPos=r.b.player->position=R::near;r.tick();r.pending(1);}
 // A rescue to a protected temple cannot validate a pending climb.
 {R r;r.b.currentPos=r.b.player->position=R::home;r.b.player->tile.protectedZone=true;
  r.tick();r.failed(0);}
 // A failed approach cannot discard the rope and start following the return.
 {R r;r.b.currentPos=r.b.player->position={32904,32887,10};r.e.blockedPlans=1;
  r.tick();r.failed(0);assert(r.e.plans==1);}
 {R r;r.e.runtime.autonomous=0;r.tick();
  assert(r.e.completed==1 && r.e.status=="cancelled" && r.e.reason=="authority_changed");
  assert(r.e.actions==0 && r.e.exposedSteps==0 && r.e.plans==0);}
 // Reaching the landing before using the rope cannot attest this crossing.
 {R r;r.b.currentPos=r.b.player->position=R::landing;r.tick();r.failed(0);}
 // The action handler's return value is not evidence of a floor change.
 for(bool marker : {false,true}){
  R r;r.e.marker=marker;r.tick();r.pending(1);
  r.tick(2500);r.pending(1);r.tick();r.failed();}
 for(Position wrong : {Position{32892,32873,9},Position{32888,32873,8}}){
  R r;r.tick();r.pending(1);
  r.b.currentPos=R::landing;r.b.player->position=wrong;r.tick();r.failed();
 }
}
int main(){
 // A displaced solo hunt must recover its first node, not become a retreat.
 {
  BotEngine e;BotState b;auto& s=e.runtime.sessions.at(1);
  constexpr Position home{32957,32076,7},entry{33009,32100,7};
  s.action="hunt";s.script=403;nowMs=6000;s_plannerStuck.clear();
  e.huntScripts_={{403,{},{{entry}}}};
  b.currentPos=b.player->position={33072,32171,4};
  auto tick=[&]{nowMs+=600;return e.brainPartyMove(b,home);};
  s.waypoint=1;tick();assert(!s.summit.active);s.waypoint=0;
  e.runtime.autonomous=0;tick();assert(!s.summit.active);e.runtime.autonomous=1;
  auto &first=e.huntScripts_[0].travelToWaypoints[0];
  b.fcState=FloorChangeState::PENDING;
  first.itemId=123;e.pendingDescent(b);assert(!e.resets && !e.replans);
  tick();assert(!s.summit.active);first.itemId=0;
  first.type=WaypointType::ROPE;e.pendingDescent(b);assert(!e.resets);first.type=WaypointType::NODE;
  first.isWalkOnFc=true;e.pendingDescent(b);assert(!e.resets);first.isWalkOnFc=false;
  first.extraData="use";e.pendingDescent(b);assert(!e.resets);first.extraData.clear();
  e.pendingDescent(b);assert(e.resets==1 && e.replans==1);
  b.fcState=FloorChangeState::NONE;e.resets=e.replans=0;
  first.pos.x++;tick();assert(!s.summit.active);first.pos=entry;
  b.player->listWalkDir={1,1};tick();
  assert(s.summit.active && !s.summit.step && e.resets==1 && b.player->listWalkDir.empty());
  assert(e.destination==Position(33074,32169,4));
  b.currentPos={33075,32169,3};tick();assert(!s.summit.step);
  for(Position at : std::vector<Position>{{33075,32169,3},{33075,32166,4},{33076,32166,5},
      {33075,32166,6},{33074,32167,7},{33061,32167,6},{33076,32155,7},{33098,32137,6},
      {33099,32134,7},{33101,32120,6},{33098,32108,7},{33100,32104,6},{33099,32084,7},
      {33032,32097,6}}){
   b.currentPos=b.player->position=at;assert(tick() && s.summit.active && !s.waypoint);
  }
  tick();assert(e.destination==Position(33009,32100,6));
  b.currentPos=b.player->position=entry;tick();
  assert(!s.summit.active && s.summit.step==15 && !s.waypoint && s.actionId=="goal" && !e.completed);
 }

 // The eighth Venore crossing can stall with a nonempty walk queue.
 // A script picked downstairs must be discarded if the player appears
 // at origin seven before the next movement tick.
 {
  BotEngine e;BotState b;auto& s=e.runtime.sessions.at(1);
  constexpr Position home{32957,32076,7};
  nowMs=6000;s.started=nowMs;s.retreatScript=402;s.retreatLimit=1;s_plannerStuck.clear();
  b.currentPos={33067,32167,7};b.player->position={33073,32173,4};
  assert(e.brainPartyMove(b,home));assert(!s.summit.active && s.retreatScript==402);
  b.currentPos=b.player->position;
  assert(e.brainPartyMove(b,home));
  assert(s.summit.active && !s.summit.step && !s.retreatScript && !s.retreatLimit);
  assert(e.destination.x==33074 && e.destination.y==32169 && e.replans==1);
  nowMs+=600;assert(e.brainPartyMove(b,home));assert(e.replans==1);
 }
 // A deferred search grants no attack, and retries never renew the deadline.
 {
  BotEngine e;BotState b;auto& s=e.runtime.sessions.at(1);
  constexpr Position home{32957,32076,7};
  nowMs=6000;s.started=nowMs;s_plannerStuck.clear();
  s.summit.active=true;s.summit.step=7;
  b.currentPos=b.player->position={33084,32141,7};b.player->tile.protectedZone=false;
  auto tick=[&](int delay){nowMs+=delay;assert(e.brainPartyMove(b,home));};
  tick(0);b.player->listWalkDir={1,1};tick(2999);
  assert(!e.probes && !e.attacks);
  b.player->listWalkDir.pop_front();tick(1);
  assert(e.probes==1 && !e.attacks && e.replans==1 && s.summit.step==7);
  e.searched=true;tick(3000);
  assert(e.probes==2 && e.attacks==1 && s.summit.step==7);
  tick(34001);
  assert(e.completed==1 && e.status=="failed" && e.reason=="return_route_unavailable");
 }
 testPatrolRope();
 Position home{30,30,6};
 {BotEngine e;BotState b;b.player->listWalkDir={1,1};s_plannerStuck.clear();nowMs=1000;
  e.brainPartyMove(b,home);assert(e.plans==0);nowMs+=PLANNER_STUCK_MS+1;
  e.brainPartyMove(b,home);assert(e.replans==1 && e.plans==1);}
 {BotEngine e;BotState b;b.player->listWalkDir={1,1};s_plannerStuck.clear();nowMs=1000;
  e.brainPartyMove(b,home);nowMs+=PLANNER_STUCK_MS+1;b.currentPos.x++;
  e.brainPartyMove(b,home);assert(e.replans==0 && e.plans==0);}
 {BotEngine e;BotState b;b.pendingWalkPauseEventId=99;nowMs=10000;
  e.brainPartyMove(b,home);assert(e.plans==0 && e.replans==0);}
 {BotEngine e;BotState b;b.currentPos=b.player->position=home;nowMs=10000;
  e.brainPartyMove(b,home);assert(e.completed==1 && e.reason=="temple_reached" && e.plans==0);}
 // A cached position or an unprotected tile cannot confirm a solo retreat.
 {BotEngine e;BotState b;b.currentPos=home;nowMs=10000;
  e.brainPartyMove(b,home);assert(e.completed==0);
  b.player->position=home;b.player->tile.protectedZone=false;nowMs+=500;
  e.brainPartyMove(b,home);assert(e.completed==0);}
 // Travel passes through the same blocked-walk watchdog, never the retreat arrival guard.
 {BotEngine e;BotState b;b.currentPos=b.player->position=home;nowMs=10000;
  e.runtime.sessions.at(1).action="travel";b.player->listWalkDir={1,1};s_plannerStuck.clear();
  e.brainPartyMove(b,home);assert(e.travelSteps==1 && e.replans==0);
  nowMs+=PLANNER_STUCK_MS+1;e.brainPartyMove(b,home);
  assert(e.travelSteps==2 && e.replans==1 && e.completed==0 && e.plans==0);}
 // The real movement branch must hand the follower only the town prefix.
 {BotEngine e;BotState b;nowMs=6000;Position temple{33023,31521,11};b.currentPos={33037,31483,11};
  auto& s=e.runtime.sessions.at(1);s.retreatScript=1223;s.retreatLimit=2;
  e.huntScripts_={{1223,{{{33037,31483,11}},{{33024,31528,11}},{{32210,32298,6}}}}};
  e.brainPartyMove(b,temple);assert(e.exposedSteps==2 && s.retreatScript==0 && e.plans==0);
  nowMs+=500;e.brainPartyMove(b,temple);assert(e.plans==1 && e.destination==temple);
  b.currentPos=b.player->position=temple;nowMs+=500;e.brainPartyMove(b,temple);assert(e.reason=="temple_reached");}
 // Do not convert a blocked centre into a failed retreat before trying the legal arrival ring.
 {BotEngine e;BotState b;nowMs=6000;e.blockedPlans=1;
  e.brainPartyMove(b,home);assert(e.plans==1 && e.completed==0);
  nowMs+=499;e.brainPartyMove(b,home);assert(e.plans==1);
  ++nowMs;e.brainPartyMove(b,home);assert(e.plans==2 && e.destination.z==home.z);
  assert(Position::getDiagonalDistance(home,e.destination)==3);
  b.currentPos=b.player->position=e.destination;nowMs+=500;e.brainPartyMove(b,home);assert(e.reason=="temple_reached");}
 {BotEngine e;BotState b;nowMs=6000;e.blockedPlans=3;
  e.brainPartyMove(b,home);nowMs+=500;e.brainPartyMove(b,home);
  const auto first=e.destination;assert(e.plans==2 && e.completed==0);
  nowMs+=500;e.brainPartyMove(b,home);
  assert(first!=e.destination && e.plans==3 && e.completed==1 && e.reason=="return_route_unavailable");}
 std::cout<<"PASS: summit retry respects budget and expiry, patrol rope waits for verified landing, blocked walk recovers, progressing walk and pending pause wait, arrival stops movement\n";
}
'''
with tempfile.TemporaryDirectory() as directory:
    path = Path(directory)
    (path / "movement.cpp").write_text(source)
    subprocess.run(["g++", "-std=c++20", "-O0", str(path / "movement.cpp"), "-o", str(path / "movement")], check=True)
    subprocess.run([str(path / "movement")], check=True)
