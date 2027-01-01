"""Run production dispatcher methods against controlled futures and GC replies."""

from pathlib import Path
import shutil
import subprocess
import tempfile

import pytest

ROOT = Path(__file__).resolve().parents[2]


def section(source, start, end):
    a = source.index(start)
    return source[a:source.index(end, a)]


def test_dispatcher_maintenance():
    compiler = shutil.which("g++")
    if not compiler:
        pytest.skip("needs g++ (Linux CI)")
    save = (ROOT / "src/game/scheduling/save_manager.cpp").read_text()
    lua = (ROOT / "src/lua/scripts/lua_environment.cpp").read_text()
    body = section(save, "size_t SaveManager::playerFailures", "size_t SaveManager::saveWorld")
    body += section(save, "bool SaveManager::scheduleIntervalSave", "void SaveManager::scheduleAll")
    body += section(lua, "void LuaEnvironment::requestGarbageCollection", "void LuaEnvironment::collectGarbage")
    assert "intervalSave_.reset()" in section(save, "void SaveManager::beginFinalSave", "bool SaveManager::saveFinal(")
    assert "pendingGarbageCycles = 0" in section(lua, "bool LuaEnvironment::closeState", "lua_close(luaState)")
    capture = section(save, "SaveManager::SaveBatch SaveManager::captureBatch", "size_t SaveManager::playerFailures")
    assert "if (fenceLivePlayers)" in capture and "future.wait();" in capture
    header = (ROOT / "src/creatures/players/bot/bot_engine_impl.hpp").read_text()
    body += section(header, "struct VirtualHuntWatch", "std::unordered_map<uint32_t, VirtualHuntWatch>")
    with tempfile.TemporaryDirectory() as folder:
        binary = Path(folder) / "maintenance"
        subprocess.run([compiler, "-std=c++20", "-pthread", "-x", "c++", "-", "-o", binary],
                       input=STUBS + body + CASES, text=True, check=True)
        subprocess.run([binary], timeout=5, check=True)


STUBS = r"""
#include <cassert>
#include <chrono>
#include <future>
#include <optional>
#include <string>
#include <vector>
enum class HuntPhase { PREPARING, TRAVEL_TO, LEAVING };
struct BotHuntClock { int64_t startedAt; };
struct BotState { uint32_t huntScriptId; BotHuntClock huntClock; HuntPhase huntPhase; };
constexpr int GAME_STATE_NORMAL = 1;
struct SaveManager {
    struct Rotation { using Clock = std::chrono::steady_clock; };
    struct SaveBatch {
        std::vector<std::pair<std::shared_future<bool>, std::string>> players;
        std::vector<int> guilds;
    };
    struct IntervalSave {
        SaveBatch batch;
        Rotation::Clock::time_point start;
        size_t failures;
    };
    std::optional<IntervalSave> intervalSave_;
    struct Game { int state = 1; int getGameState() {return state;} } game;
    struct Log {
        int errors = 0, successes = 0;
        template<class... T> void error(T...) { ++errors; }
        template<class... T> void info(T...) { ++successes; }
    } logger;
    bool finalSaving_ = false;
    SaveBatch next;
    int captures = 0, worlds = 0;
    size_t worldFailure = 0;
    SaveBatch captureBatch(bool fence) { assert(fence); ++captures; return next; }
    size_t saveWorld(const SaveBatch&) { ++worlds; return worldFailure; }
    size_t playerFailures(const SaveBatch&);
    bool scheduleIntervalSave();
    void pollIntervalSave();
};
constexpr int LUA_GCSTEP = 5;
struct LuaEnvironment {
    bool luaState = true, collecting = false, shuttingDown = false;
    int pendingGarbageCycles = 0, calls = 0;
    void requestGarbageCollection();
    void stepGarbageCollection();
    int lua_gc(bool, int op, int work) {
        assert(op == LUA_GCSTEP && work > 0 && work <= 64);
        assert(collecting);
        stepGarbageCollection();
        return (++calls % 3) == 0;
    }
};
"""

CASES = r"""
int main() {
    VirtualHuntWatch watch;
    BotState b{10, {1}, HuntPhase::LEAVING};
    watch.observe(b, 100);
    watch.observe(b, 200);
    assert(watch.entered == 100);
    watch.warned = 150;
    b.huntScriptId++;
    watch.observe(b, 300);
    assert(watch.entered == 300 && watch.warned == 0);
    b.huntClock.startedAt++;
    watch.observe(b, 400);
    assert(watch.entered == 400);
    b.huntPhase = HuntPhase::TRAVEL_TO;
    watch.observe(b, 500);
    assert(watch.entered == 500);

    // The phase age still matters for non-patrol warnings and transition logs.
    constexpr int64_t limit = 1800000;
    assert(!watch.shouldWarn(500 + limit));
    assert(watch.shouldWarn(501 + limit));
    assert(!watch.shouldWarn(501 + limit + 300000));
    assert(watch.shouldWarn(502 + limit + 300000));

    // A long patrol can reach the same waypoint on a new lap, even on
    // one-point routes where the bot's uint8_t lap counter wraps.
    for (size_t length : {1, 60, 70, 81}) {
        VirtualHuntWatch patrol{.entered = 1000};
        size_t index = length / 2;
        for (int step = 1; step <= 720; ++step) {
            const auto now = 1000 + step * 5000;
            const auto next = (index + 1) % length;
            patrol.observePatrol(index, next, next == 0, now);
            assert(!patrol.shouldWarn(now));
            index = next;
        }
        assert(patrol.entered == 1000);
        const auto deadline = 1000 + 720 * 5000 + limit;
        assert(!patrol.shouldWarn(deadline));
        assert(patrol.shouldWarn(deadline + 1));
    }

    // Starting mid-lap, backtracking and revisiting the same high are a stall.
    VirtualHuntWatch patrol{.entered = 1000};
    patrol.observePatrol(42, 41, false, 901000);
    patrol.observePatrol(41, 42, false, 1701000);
    assert(patrol.shouldWarn(1001 + limit));
    patrol.observePatrol(42, 43, false, 1002 + 2 * limit);
    assert(!patrol.shouldWarn(1002 + 2 * limit));
    assert(patrol.entered == 1000);

    // Changing only the phase clears all diagnostic state.
    watch.lastProgress = watch.warned;
    watch.furthestWaypoint = 43;
    b.huntPhase = HuntPhase::LEAVING;
    watch.observe(b, 1003 + 2 * limit);
    assert(!watch.lastProgress && !watch.furthestWaypoint && !watch.warned);

    SaveManager s;
    std::promise<bool> pending;
    const auto future = pending.get_future().share();
    for (int i=0; i<101; ++i) s.next.players.emplace_back(future, "test");
    assert(s.scheduleIntervalSave());
    assert(!s.scheduleIntervalSave());
    s.pollIntervalSave();
    assert(s.captures == 1 && s.worlds == 1 && !s.logger.successes);
    pending.set_value(true);
    s.pollIntervalSave();
    s.pollIntervalSave();
    assert(s.logger.successes == 1 && !s.intervalSave_);
    s.next.players.clear();
    s.worldFailure = 1;
    assert(s.scheduleIntervalSave());
    assert(s.logger.errors == 1 && s.logger.successes == 1);
    s.worldFailure = 0;
    std::promise<bool> failed;
    s.next.players.emplace_back(failed.get_future().share(), "failed");
    assert(s.scheduleIntervalSave());
    failed.set_value(false);
    s.pollIntervalSave();
    assert(s.logger.errors == 3 && s.logger.successes == 1);
    s.next.players.clear();
    std::promise<bool> interrupted;
    s.next.players.emplace_back(interrupted.get_future().share(), "shutdown");
    assert(s.scheduleIntervalSave());
    s.finalSaving_ = true;
    interrupted.set_value(true);
    s.pollIntervalSave();
    assert(!s.scheduleIntervalSave() && s.logger.successes == 1);

    LuaEnvironment gc;
    gc.stepGarbageCollection();
    assert(!gc.calls);
    gc.requestGarbageCollection();
    for (int i=1; i<=6; ++i) {
        gc.requestGarbageCollection();
        gc.stepGarbageCollection();
        assert(gc.calls == i);
    }
    gc.stepGarbageCollection();
    assert(gc.calls == 6 && !gc.pendingGarbageCycles);
    gc.shuttingDown = true;
    gc.requestGarbageCollection();
    gc.stepGarbageCollection();
    assert(gc.calls == 6);
}
"""


def test_interval_lua():
    interpreter = shutil.which("luajit")
    if not interpreter:
        pytest.skip("needs LuaJIT (Linux CI)")
    subprocess.run([interpreter, "-"], input=LUA, text=True, cwd=ROOT, check=True)


LUA = r"""
SAVE_INTERVAL_CONFIG_TIME, SAVE_INTERVAL_TIME, SAVE_INTERVAL_TYPE = 30, 60000, "minute"
local accepted, starts, messages, warnings = true, 0, 0, 0
function GlobalEvent() return {interval=function() end,register=function(self) event=self end} end
configKeys = {TOGGLE_SAVE_INTERVAL=true, TOGGLE_SAVE_INTERVAL_CLEAN_MAP=false}
configManager = {getBoolean=function(key) return key end}
function scheduleIntervalSave() starts=starts+1 return accepted end
function addEvent(f, delay, interval) assert(delay==60000) pending=function() f(interval) end end
Game = {broadcastMessage=function(message)
    assert(not message:find("complete"))
    if message:find("started") then messages=messages+1 end
end}
logger = {info=function() end, warn=function() warnings=warnings+1 end}
Webhook = {sendMessage=function() end}
dofile("data/scripts/globalevents/save_interval.lua")
event.onTime(1800000)
event.onTime(1800000)
assert(starts==0 and messages==0)
pending()
assert(starts==1 and messages==1)
accepted = false
event.onTime(1000)
assert(starts==2 and messages==1 and warnings==1)
"""
