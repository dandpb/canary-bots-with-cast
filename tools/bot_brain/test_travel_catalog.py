"""Exercise the C++ travel filter with the authored Issavi incident and nearby level boundaries.

This checks static candidates only. Boat pathing, occupied spawns and portal
availability are revalidated by the running game.
"""

import csv
import subprocess
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
DATA = ROOT / "data/bot/authored"


def rows(name):
    with (DATA / name).open(encoding="utf-8-sig") as source:
        return list(csv.DictReader(line for line in source if line.strip() and not line.startswith("#")))


def catalog():
    mapping = {row["source_name"]: row["canary_town_id"] for row in rows("town_mapping.csv")}
    # The game's loader skips unmapped ports (Goroma) and separates carpets.
    boats = {mapping[row["source_name"]] for row in rows("travel_positions.csv")
             if row["source_name"] in mapping and "carpet" not in row["source_name"].lower()}
    assert mapping["Issavi"] == "22" and "22" in boats
    for row in rows("hunt_scripts.csv"):
        waypoints = rows(f"hunt_waypoints/{int(row['id'])}.csv")
        fields = ("town_id", "min_level", "max_level", "vocation_mask", "enabled", "is_quest", "script_category")
        yield " ".join([*(row[key] for key in fields),
                        str(int(any(w["phase"] == "hunt_patrol" for w in waypoints))),
                        str(int(row["town_id"] in boats))])


PROBE = r"""
#include "creatures/players/bot/bot_brain_travel_catalog.hpp"
#include <cassert>
#include <iostream>
#include <string>

struct Script {
    uint32_t townId, levelMin, levelMax, vocationMask;
    bool enabled, isQuest;
    std::string scriptCategory;
    std::vector<int> patrolWaypoints;
};

int main() {
    std::vector<Script> scripts;
    std::map<uint32_t, bool> boats;
    Script s;
    bool patrol, boat;
    while (std::cin >> s.townId) {
        if (!(std::cin >> s.levelMin >> s.levelMax >> s.vocationMask >> s.enabled
                       >> s.isQuest >> s.scriptCategory >> patrol >> boat)) return 1;
        boats[s.townId] = boat;
        s.patrolWaypoints.resize(patrol ? 1 : 0);
        scripts.push_back(s);
    }
    assert(std::cin.eof());
    auto choices = [&](unsigned level) {
        return botbrain::huntDestinations(scripts, 22, level, 8,
            [&](uint32_t town) { return boats.at(town); },
            [](const Script &) { return true; });
    };
    for (unsigned level : {168, 177}) {
        std::map<uint32_t, uint32_t> available;
        for (auto destination : choices(level)) {
            assert(boats.at(destination.townId));
            assert(available.emplace(destination.townId, destination.huntOptions).second);
        }
        assert(!available.contains(22));
        assert(available.at(12) >= 2 && available.at(17) >= 2);
    }
    assert(!botbrain::hasCompatibleHunt(scripts, 22, 499, 8));
    assert(botbrain::hasCompatibleHunt(scripts, 22, 500, 8));
    assert(choices(500).empty());
}
"""


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as folder:
        binary = Path(folder) / "travel"
        subprocess.run(["g++", "-std=c++20", "-I", ROOT / "src", "-x", "c++", "-", "-o", binary],
                       input=PROBE, text=True, check=True)
        subprocess.run([binary], input="\n".join(catalog()), text=True, check=True)
    print("PASS: Issavi, Farmine and Yalahar static travel options at levels 168, 177, 499 and 500")
