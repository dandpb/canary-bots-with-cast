"""Exercise the production graph and tool dispatch on stacked Yalahar holes.

Run python3 tools/bot_brain/test_hunt_alternatives.py with a C++20 compiler.
The fixture substitutes a single map column and records the actual stack index
sent to the action. No game, database, or authored-data writes are required.
"""
import csv
import subprocess
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
BOT = ROOT / "src/creatures/players/bot"
DATA = ROOT / "data/bot/authored"


def rows(path):
    with (DATA / path).open(encoding="utf8") as f:
        return list(csv.DictReader(line for line in f if line.strip() and not line.startswith("#")))


def farmine():
    scripts = rows("hunt_scripts.csv")
    ids = [s["id"] for s in scripts]
    assert len(ids) == len(set(ids))
    assert int(dict((x["key"], x["value"]) for x in rows("meta.csv"))["next_script_id"]) > max(map(int, ids))
    pair = [s for s in scripts if s["id"] in ("1223", "2090")]
    assert len(pair) == 2
    for s in pair:
        assert s["enabled"] == "1" and s["town_id"] == "12" and s["script_category"] == "hunt"
        assert s["is_quest"] == "0" and int(s["vocation_mask"]) == 8
        assert int(s["min_level"]) <= 167 <= int(s["max_level"])

    def patrol(sid):
        return {(int(w["pos_x"]) // 8, int(w["pos_y"]) // 8, int(w["pos_z"]))
                for w in rows(f"hunt_waypoints/{sid}.csv") if w["phase"] == "hunt_patrol"}

    long, short = patrol(1223), patrol(2090)
    assert {z for _, _, z in long} == {11, 12}
    assert {z for _, _, z in short} == {12}
    # Same mine: keep enough overlap to share its physical spawn reservation.
    assert len(short & long) >= max(3, len(short) / 2)


def route_cases():
    protocol = (BOT / "bot_brain_protocol.hpp").read_text(encoding="utf8")
    start = protocol.index("struct RetreatWaypoint")
    end = protocol.index("\n\t}", protocol.index("HuntRouteCheck checkHuntRoute(")) + 3
    result = [protocol[start:end], r"""
void checkRoutes() {
    using Point = RetreatWaypoint;
    using Leg = std::vector<Point>;
    const Point farmine{33023,31521,11}, yalahar{32787,31276,7};
    auto point = [](Point p) { return p; };
    auto inspect = [&](int id, Point home, Leg out, Leg patrol, Leg back) {
        auto accept = [](Point, Point) { return true; };
        auto result = checkHuntRoute(home,home,out,patrol,back,point,accept);
        // Chosen needs transport across multiple floors. Never weaken this
        // guard just to create a second candidate.
        assert(result.eligible == (id != 2068));
        if (id == 2090) {
            for (auto p : patrol) assert(linkedHuntReturn(p,home,back,point));
            auto noExit = [](Point a, Point b) { return !(a.z==12 && b.z==11); };
            assert(!checkHuntRoute(home,home,out,patrol,back,point,noExit).eligible);
        }
        if (id == 1231) {
            auto noPile = [](Point a, Point b) {
                return !(a.x==32761 && a.y==31128 && a.z==7 && b.z==8);
            };
            assert(!checkHuntRoute(home,home,out,patrol,back,point,noPile).eligible);
        }
    };
"""]
    for sid, town in [(1223, "farmine"), (2090, "farmine"), (2068, "farmine"),
                      (80, "yalahar"), (1231, "yalahar")]:
        legs = {"travel_to": [], "hunt_patrol": [], "travel_from": []}
        for row in rows(f"hunt_waypoints/{sid}.csv"):
            x, y, z = (int(row[f"pos_{axis}"]) for axis in "xyz")
            teleport = int(row["waypoint_type"] == "teleport")
            legs[row["phase"]].append(f"{{{x},{y},{z},{teleport}}}")
        args = ", ".join("{" + ",".join(leg) + "}" for leg in legs.values())
        result.append(f"inspect({sid}, {town}, {args});")
    return "\n".join(result) + "\n}\n"


def source():
    header = (BOT / "bot_engine_impl.hpp").read_text(encoding="utf8")
    tick = (BOT / "bot_tick.cpp").read_text(encoding="utf8")
    graph = (BOT / "bot_zgraph.cpp").read_text(encoding="utf8")
    ids = "\n".join(line for line in header.splitlines() if any(
        key in line for key in (" SHOVEL_ITEM_ID =", " SHOVEL_HOLE_IDS =", " ROPE_SPOT_IDS =")))
    classify = graph[graph.index("bool idInVector("):graph.index("\n} // namespace", graph.index("void zClassifyCell("))]
    first = tick.index("\n}\n", tick.index("BotEngine::findSewerItem(")) + 3
    tools = tick[first:tick.index("static bool isRopeSpot(", first)]
    start = tick.index("if (waypoint.type == WaypointType::USE_WITH && waypoint.itemId > 0)")
    dispatch = tick[start:tick.index(" else if (waypoint.type", start)]
    return STUBS + ids + "\n" + classify + tools + "\nbool use() {\n" + dispatch + "\nreturn true;\n}\n" + route_cases() + CASES


STUBS = r"""
#include <algorithm>
#include <cassert>
#include <cstdint>
#include <memory>
#include <optional>
#include <vector>
constexpr int TILESTATE_FLOORCHANGE_DOWN = 1, MAP_MAX_LAYERS = 16, SEWER_ITEM_ID = 435;
struct Position { uint16_t x, y; uint8_t z; };
struct ItemType { bool isLadder() const { return false; } };
struct Item : ItemType {
    static inline ItemType items[65536];
    uint16_t id, destX=0, destY=0; uint8_t destZ=0;
    explicit Item(uint16_t id) : id(id) {}
    uint16_t getID() const { return id; }
    Position getDestPos() const { return {}; }
    static auto CreateItem(uint16_t id, int) { return std::make_shared<Item>(id); }
};
struct Player {};
auto player = std::make_shared<Player>();
using Ptr = std::shared_ptr<Item>;
struct Tile {
    Ptr ground;
    std::vector<Ptr> items;
    bool occupied = false;
    auto getGround() const { return ground; }
    auto getItemList() const { return &items; }
    Ptr getTeleportItem() const { return nullptr; }
    bool getTopVisibleCreature(const std::shared_ptr<Player>&) const { return occupied; }
    int getThingIndex(const Ptr& item) const {
        if (item == ground) return 0;
        return 1 + (std::find(items.begin(), items.end(), item) - items.begin());
    }
    Ptr getUseItem(int index) const { return index ? items.at(index-1) : ground; }
};
auto tile = std::make_shared<Tile>();
struct Map { auto getTile(Position) { return tile; } };
struct Game { Map map; };
Game g_game() { return {}; }
int used = -1;
struct Actions {
    bool useItemEx(std::shared_ptr<Player>, Position, Position, uint8_t idx, Ptr tool, bool) {
        assert(tool->id == 3457);
        used = idx;
        return true;
    }
};
Actions g_actions() { return {}; }
struct Bot { Position currentPos; } bot;
enum class WaypointType { USE_WITH };
struct Waypoint { WaypointType type; uint16_t itemId; } waypoint{WaypointType::USE_WITH,3457};
Position wp{32761,31128,7};
#define castLog(...) ((void)0)
#define castLogError(...) ((void)0)
namespace botnav {
enum class ZPortalKind { TELEPORT, HOLE, STAIRS, LADDER, ROPE_SPOT, SEWER, SHOVEL_HOLE };
enum class ZSnapMode { UP_SCAN, DOWN_FORCED };
struct ZPortal { Position pos, land; ZPortalKind kind; bool down; bool forced=false; };
void zSnapLandingT(int x, int y, int z, ZSnapMode, auto, Position& land, bool&) {
    land = Position(x,y,z);
}
}
struct ZCell {
    std::shared_ptr<Tile> tile;
    const Tile* cached;
    bool exists() const { return tile || cached; }
};
bool landing = true;
ZCell zCellAt(int, int, int) { return {landing ? tile : nullptr, nullptr}; }
int flags = 0;
int cachedFcFlags(const Tile*) { return flags; }
int zFcFlagsAt(int,int,int) { return flags; }
bool isLadderItemId(int) { return false; }
bool zWalkableAt(int,int,int) { return landing; }
bool zSnapLanding(auto...) { return false; }
bool zStairsDownLanding(auto...) { return true; }
bool zStairsUpLanding(auto...) { return false; }
"""

CASES = r"""
void verify(bool shovel) {
    for (auto cell : {ZCell{tile,nullptr}, ZCell{nullptr,tile.get()}}) {
        std::vector<botnav::ZPortal> out;
        zClassifyCell(wp.x,wp.y,wp.z,cell,out);
        if (shovel) {
            assert(out.size()==1 && out.front().kind==botnav::ZPortalKind::SHOVEL_HOLE);
            auto at = out.front().land;
            assert(at.x==wp.x && at.y==wp.y && at.z==wp.z+1 && out.front().down);
        } else {
            for (const auto& p : out) assert(p.kind != botnav::ZPortalKind::SHOVEL_HOLE);
        }
    }
}
int main() {
    checkRoutes();
    tile->ground = std::make_shared<Item>(976);
    auto pile = std::make_shared<Item>(867);
    tile->items = {std::make_shared<Item>(100),pile};
    verify(true);
    assert(isShovelHole(wp));
    use();
    assert(used==2);
    tile->items.erase(tile->items.begin());
    use();
    assert(used==1);
    used = -1;
    tile->occupied = true;
    use();
    assert(used==-1);
    tile->occupied = false;
    flags = TILESTATE_FLOORCHANGE_DOWN;
    verify(false);
    flags = 0;
    landing = false;
    verify(false);
    landing = true;
    wp.z = 15;
    verify(false);
    wp.z = 7;
    pile->id = 868;
    verify(false);
    assert(!isShovelHole(wp));
    tile->items.clear();
    tile->ground->id = 593;
    verify(true);
    use();
    assert(used==0);
}
"""

if __name__ == "__main__":
    farmine()
    with tempfile.TemporaryDirectory() as d:
        binary = Path(d) / "shovel"
        subprocess.run(["g++", "-std=c++20", "-x", "c++", "-", "-o", binary],
                       input=source(), text=True, check=True)
        subprocess.run([binary], cwd=d, check=True)
    print("PASS: Farmine alternatives, live and cached portals, shovel targeting")
