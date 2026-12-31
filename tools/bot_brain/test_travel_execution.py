"""Compile the live travel code with a deterministic clock, player and two ports.

Run with python3 tools/bot_brain/test_travel_execution.py. No server or DB.
"""
from pathlib import Path
import subprocess
import tempfile


BOT = Path(__file__).resolve().parents[2] / "src/creatures/players/bot"


def section(file, start, end):
    source = (BOT / file).read_text(encoding="utf8")
    first = source.index(start)
    return source[first:source.index(end, first)]


travel = section("bot_travel.cpp", "namespace {", "void BotEngine::startTravel(")
recover = section("bot_tick.cpp", "// A pending city", "// Recover an idle explorer")
reroll = section("bot_tick.cpp", "void BotEngine::doActivityReroll(", "// BOT_PARTY_INVITE_RENDEZVOUS")
temple = section("bot_brain_protocol.hpp", "struct RetreatWaypoint {", "inline constexpr uint32_t eventRoomTown")

fixture = r"""
#include <algorithm>
#include <cassert>
#include <cmath>
#include <cstdint>
#include <memory>
#include <string>
#include <unordered_map>
#include <unordered_set>
#include <vector>
int64_t now = 100000;
int64_t botMonoMs() { return now; }
int64_t OTSYS_TIME() { return now; }
constexpr int TILESTATE_PROTECTIONZONE=1, TALKTYPE_SAY=2, RETURNVALUE_NOERROR=0;
enum class BotAIState { IDLE, DWELLING, TRAVELING };
enum class FloorChangeState { NONE, ACTIVE };
struct Position {
    uint16_t x=0, y=0;
    uint8_t z=0;
    bool operator==(const Position&) const = default;
    static int getDiagonalDistance(Position p, Position q) {
        return std::max(std::abs(p.x-q.x),std::abs(p.y-q.y));
    }
};
constexpr Position issavi{33921,31477,5}, yalahar{32787,31276,7};
constexpr Position portA{33902,31462,6}, portB{32816,31272,6};
struct Tile { bool pz=true; bool hasFlag(int) const { return pz; } };
struct Player {
    Position pos=issavi;
    Tile tile;
    bool locked=false, attacked=false, party=false;
    int hp=100, level=177;
    std::vector<int> listWalkDir;
    bool isRemoved() const {return false;}
    int getHealth() const {return hp;}
    int getMaxHealth() const {return 100;}
    bool isPzLocked() const {return locked;}
    bool getAttackedCreature() const {return attacked;}
    bool getParty() const {return party;}
    Position getPosition() const {return pos;}
    Tile* getTile() {return &tile;}
    void stopEventWalk() {}
};
struct Town {
    Position pos;
    Position getTemplePosition() const {return pos;}
    std::string getName() const {return pos==issavi?"Issavi":"Yalahar";}
};
struct Towns {
    Town a{issavi}, b{yalahar};
    Town* getTown(uint32_t id) {return id==22?&a:id==17?&b:nullptr;}
};
struct Map {Towns towns; Tile t; Tile* getTile(Position) {return &t;} };
struct Game {
    Map map;
    int transfers=0, greetings=0;
    bool succeeds=true;
    void internalCreatureSay(auto, int, const char*, bool) {++greetings;}
    int internalTeleport(auto p, Position to, bool) {
        ++transfers;
        if (succeeds) p->pos=to;
        return RETURNVALUE_NOERROR;
    }
} game;
Game& g_game() {return game;}
#define BOT_TELEPORT(...) g_game().internalTeleport(__VA_ARGS__)
struct Dispatcher {void stopEvent(uint64_t) {}};
Dispatcher g_dispatcher() {return {};}
struct BotState {
    uint32_t guid=65001, townId=22, attackerId=0, huntTargetId=0, huntScriptId=0, travelDestTownId=0;
    int64_t stopCooldownUntil=0, huntCooldownUntil=0, nextRerollTime=0;
    uint64_t pendingWalkPauseEventId=0;
    bool hasWalkTarget=false, followingCityRoute=false, hasDepotTarget=false;
    bool aiPaused=false, pendingHuntAfterTravel=false;
    std::string pendingNavDest="depot", townName="Issavi";
    BotAIState state=BotAIState::IDLE;
    FloorChangeState fcState=FloorChangeState::NONE;
    Position currentPos=issavi;
    std::shared_ptr<Player> player=std::make_shared<Player>();
    auto getPlayer() const {return player;}
    void arrive(Position p){currentPos=player->pos=p;}
};
struct Session {
    uint32_t travelTown=0, travelOrigin=0;
    int64_t travelBoardAt=0, travelOfferUntil=0, started=now, lastMove=0;
    std::string actionId, action;
};
struct Brain {
    bool travelV1=true;
    std::unordered_map<uint32_t,Session> sessions{{65001,{}}};
    bool usesNativeFallback(uint32_t) const {return true;}
};
std::unordered_set<uint32_t> s_rvMember,s_gangByGuid,s_reclaimToInactive;
bool isSparring(uint32_t) {return false;}
struct BotEngine {
    Brain brain;
    Brain* brain_=&brain;
    std::unordered_map<uint32_t,std::vector<std::pair<Position,std::string>>> travelPositions_{
        {22,{{portA,"boat"}}},{17,{{portB,"boat"}}}};
    std::unordered_map<uint32_t,std::vector<uint32_t>> travelDestinationsCache_{{22,{17}}};
    std::unordered_set<uint32_t> s_debugPinned,s_walkObsPending,walkPauseInfo_,pendingRescues_;
    Position goal;
    bool owned=true, unsafe=false, rerolled=false;
    std::string status, reason;
    bool soloExplorer(const BotState& b) const {return b.guid==65001 && !b.player->party;}
    bool brainOwns(uint32_t) const {return owned;}
    bool isRoamingActive(uint32_t) const {return false;}
    bool isBotPzLocked(const BotState& b) const {return b.player->locked;}
    void clearPlannerWalk(uint32_t) {}
    void resetFloorChange(BotState&) {}
    bool planScopedWalk(BotState&,Position target,int) {goal=target;return true;}
    bool isUnsafeWakeTile(BotState&, Position) {return unsafe;}
    Position safePlacementTail(BotState&,Position,std::unordered_set<uint64_t>&,bool wide,bool fallback,const char*) {
        assert(!wide && !fallback); return {};
    }
    void finishBrain(BotState& b,std::string result,std::string detail) {
        status=result;reason=detail;endBrainTravel(b);
    }
    bool brainTravelReady(const BotState&) const;
    bool canBrainTravel(const BotState&,uint32_t) const;
    void beginBrainTravel(BotState&,uint32_t);
    void stepBrainTravel(BotState&);
    void endBrainTravel(BotState&);
    void doActivityReroll(BotState&);
    void tickIdle(BotState& bot) {
"""

checks = r"""
struct Trip {
    BotEngine engine;
    BotState bot;
    Session& s=engine.brain.sessions.at(bot.guid);
    Trip() {game={};}
    void depart() {
        engine.tickIdle(bot);
        assert(bot.pendingNavDest.empty());
        assert(engine.canBrainTravel(bot,17));
        s.actionId="trip"; s.action="travel"; s.started=now;
        engine.beginBrainTravel(bot,17);
        engine.stepBrainTravel(bot);
        assert(engine.goal==portA && game.transfers==0);
    }
    void startBoarding() {
        depart();
        now+=1000;
        bot.arrive(portA);
        engine.stepBrainTravel(bot);
        assert(game.greetings==1 && !game.transfers);
    }
    void atDock() {
        startBoarding();
        now+=2999; engine.stepBrainTravel(bot);
        assert(game.transfers==0);
        ++now;
    }
};
int main() {
    { Trip t; auto& b=t.bot; auto& e=t.engine;
      assert(b.player->level==177);
      b.hasWalkTarget=true; e.tickIdle(b); assert(!b.pendingNavDest.empty());
      b.hasWalkTarget=false;
      e.s_debugPinned.insert(b.guid);e.tickIdle(b);assert(!b.pendingNavDest.empty());
      e.s_debugPinned.clear();
      t.s.actionId="hold";e.tickIdle(b);assert(!b.pendingNavDest.empty());t.s.actionId.clear();
      e.brain.travelV1=false;e.tickIdle(b);assert(!b.pendingNavDest.empty());e.brain.travelV1=true;
      b.player->party=true;e.tickIdle(b);assert(!b.pendingNavDest.empty());b.player->party=false;
      b.player->tile.pz=false;e.tickIdle(b);assert(!b.pendingNavDest.empty());b.player->tile.pz=true;
      e.tickIdle(b);
      assert(b.pendingNavDest.empty() && !e.canBrainTravel(b,22) && !e.canBrainTravel(b,999));
      b.stopCooldownUntil=now+1000;assert(!e.canBrainTravel(b,17));b.stopCooldownUntil=0;
      b.huntScriptId=123;assert(!e.canBrainTravel(b,17));b.huntScriptId=0;
      b.travelDestTownId=17;assert(!e.canBrainTravel(b,17));b.travelDestTownId=0;
      e.travelPositions_.erase(17); assert(!e.canBrainTravel(b,17));
      t.s.travelOfferUntil=now+500;e.doActivityReroll(b);assert(!e.rerolled);
      now+=501;e.doActivityReroll(b);assert(e.rerolled);
    }
    { Trip t;t.atDock();auto& e=t.engine;auto& b=t.bot;
      e.stepBrainTravel(b); assert(game.transfers==1 && b.player->pos==portB && e.reason.empty());
      now+=1000; e.stepBrainTravel(b); assert(e.goal==yalahar && game.transfers==1);
      b.currentPos=yalahar;now+=1000;e.stepBrainTravel(b);assert(e.reason.empty());
      b.arrive(yalahar);b.player->tile.pz=false;now+=1000;e.stepBrainTravel(b);assert(e.reason.empty());
      b.player->tile.pz=true;now+=1000;e.stepBrainTravel(b);
      assert(e.reason=="travel_arrived" && e.status=="completed" && t.s.travelTown==0);
    }
    { Trip t;t.atDock();t.bot.player->locked=true;t.engine.stepBrainTravel(t.bot);
      assert(!game.transfers && t.engine.status=="failed"); }
    { Trip t;t.atDock();t.bot.stopCooldownUntil=now+1000;t.engine.stepBrainTravel(t.bot);
      assert(!game.transfers && t.engine.status=="cancelled"); }
    { Trip t;t.atDock();t.bot.hasWalkTarget=true;t.bot.pendingNavDest="temple";
      t.bot.player->listWalkDir={1,2};t.engine.stepBrainTravel(t.bot);
      assert(!game.transfers && t.engine.status=="cancelled");
      assert(t.bot.pendingNavDest=="temple" && t.bot.player->listWalkDir.size()==2); }
    { Trip t;t.atDock();t.bot.player->hp=70;t.engine.stepBrainTravel(t.bot);
      assert(!game.transfers && t.engine.status=="failed"); }
    { Trip t;t.atDock();t.bot.arrive(issavi);t.engine.stepBrainTravel(t.bot);
      assert(!game.transfers && t.engine.status=="failed"); }
    // A real departure invalidates the wait even if the walker is busy or
    // the cached bot position still says docked. Returning at 3 s cannot board.
    for (int gate : {0,1,2}) {
        Trip t; t.startBoarding();
        now+=1000;
        t.bot.player->pos.x+=3;
        if (gate!=2) t.bot.currentPos=t.bot.player->pos;
        if (gate==0) t.bot.player->listWalkDir={1};
        if (gate==1) t.bot.pendingWalkPauseEventId=1;
        t.engine.stepBrainTravel(t.bot);
        t.bot.player->listWalkDir.clear();
        t.bot.pendingWalkPauseEventId=0;
        t.bot.arrive(portA);
        now+=2000;
        if (t.engine.status.empty()) t.engine.stepBrainTravel(t.bot);
        assert(!game.transfers && t.engine.status=="failed" && !t.s.travelBoardAt);
    }
    { Trip t;t.atDock();t.engine.unsafe=true;t.engine.stepBrainTravel(t.bot);
      assert(!game.transfers && t.engine.status=="failed"); }
    { Trip t;t.atDock();game.succeeds=false;t.engine.stepBrainTravel(t.bot);
      assert(game.transfers==1 && t.bot.townId==22 && t.engine.status=="failed"); }
    { Trip t;t.depart();now+=300000;t.engine.stepBrainTravel(t.bot);
      assert(!game.transfers && t.engine.status=="failed" && !t.s.travelTown); }
    { Trip t;t.atDock();t.engine.endBrainTravel(t.bot);assert(!t.s.travelTown && !t.s.travelBoardAt && !t.s.travelOrigin); }
}
"""

with tempfile.TemporaryDirectory() as temp:
    source = Path(temp) / "trip.cpp"
    binary = Path(temp) / "trip"
    source.write_text(fixture + recover + "}\n};\n" + reroll + "rerolled=true;\n}\n"
                      + "namespace botbrain {\n" + temple + "constexpr uint32_t eventRoomTown=23;\n}\n"
                      + travel + checks)
    subprocess.run(["g++", "-std=c++20", str(source), "-o", str(binary)], check=True)
    subprocess.run([str(binary)], cwd=temp, check=True)
    print("PASS Issavi travel: idle recovery, dock, landing, arrival, timeout and cancellation")
