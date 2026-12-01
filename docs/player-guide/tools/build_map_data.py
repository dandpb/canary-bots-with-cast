"""Export a portable browser catalog from Canary's authored route data."""

import csv
import json
import xml.etree.ElementTree as ET
from collections import defaultdict
from pathlib import Path


REPO = Path(__file__).resolve().parents[3]
GUIDE = REPO / "docs/player-guide"
AUTHORED = REPO / "data/bot/authored"
SPAWNS = REPO / "data-otservbr-global/world/otservbr-npc.xml"
HOUSES = REPO / "data-otservbr-global/world/otservbr-house.xml"
FLOOR_ASSETS = "deployment/web/plugins/worldmap/static/floors"
# The World Map plugin uses the same one-pixel-per-tile floor renders.
ORIGIN_X, ORIGIN_Y, WIDTH, HEIGHT = 31744, 30976, 2560, 2048
PHASES = ("travel_to", "hunt_patrol", "travel_from")
VOCATIONS = ("Sorcerer", "Druid", "Paladin", "Knight")
TOWN_LABELS = {"Rookgard": "Rookgaard", "Svagrond": "Svargrond", "Unknown": "Não indicada"}
NPC_LANDMARKS = {
    "Inigo": (2, "npc"),
    "Oressa": (2, "npc"),
    "Captain Dreadnought": (2, "boat"),
    "Captain Greyhound": (6, "boat"),
    "Guide Luke": (8, "npc"),
    "Captain Bluebear": (8, "boat"),
    "Naji": (8, "bank"),
    "Captain Fearless": (9, "boat"),
    "Gregor": (8, "npc"),
    "Elane": (8, "npc"),
    "Marvik": (8, "npc"),
    "Muriel": (8, "npc"),
    "King Tibianus": (8, "npc"),
    "Ambassador Manop": (2, "npc"),
    "Enpa Rudra": (None, "npc"),
    "Enpa-Deia Pema": (None, "npc"),
}
MONK_LANDMARKS = (
    ("monk-start", 2, "Templo de Dawnport", "temple", [32064, 31894, 6]),
    ("monk-stairs-hall", 2, "Escadaria norte do salão", "stairs", [32063, 31890, 6]),
    ("monk-west-corridor", 2, "Desvio sul do corredor", "waypoint", [32057, 31890, 5]),
    ("monk-stairs-west", 2, "Escadaria da saída oeste", "stairs", [32051, 31890, 5]),
    ("monk-shrine-west", 2, "Santuário oeste", "shrine", [32048, 31888, 6]),
    ("monk-arrival", None, "Chegada a Blue Valley", "temple", [33614, 31494, 7]),
)


def read_csv(path):
    with path.open(encoding="utf-8-sig", newline="") as stream:
        source = (line for line in stream if line.strip() and not line.lstrip().startswith("#"))
        return list(csv.DictReader(source))


def position(row):
    return [int(row[f"pos_{axis}"]) for axis in "xyz"]


def map_locations():
    poi_rows = [row for row in read_csv(AUTHORED / "city_pois.csv") if row["enabled"] == "1"]
    towns = {
        int(row["town_id"]): {
            "id": int(row["town_id"]),
            "name": row["name"].removesuffix(" Temple"),
            "position": position(row),
        }
        for row in poi_rows
        if row["poi_type"] == "temple"
    }
    landmarks = [
        {
            "id": f"poi-{index}",
            "townId": int(row["town_id"]),
            "town": towns[int(row["town_id"])]["name"],
            "name": row["name"],
            "type": row["poi_type"],
            "position": position(row),
        }
        for index, row in enumerate(poi_rows, start=1)
        if row["poi_type"] in {"depot", "temple", "shop"}
    ]

    # Resolve NPC markers against the spawn registry. Blue Valley is a region,
    # with no home town id of its own.
    found = {}
    for anchor in ET.parse(SPAWNS).getroot():
        for spawn in anchor:
            name = spawn.get("name")
            if name in NPC_LANDMARKS:
                found[name] = [
                    int(anchor.get("centerx")) + int(spawn.get("x")),
                    int(anchor.get("centery")) + int(spawn.get("y")),
                    int(spawn.get("z")),
                ]
    if found.keys() != NPC_LANDMARKS.keys():
        raise ValueError(f"Missing NPC spawns: {sorted(NPC_LANDMARKS.keys() - found.keys())}")
    towns[2] = {"id": 2, "name": "Dawnport", "position": found["Oressa"]}

    npc_landmarks = (
        (f"npc-{index}", town_id, name, kind, found[name])
        for index, (name, (town_id, kind)) in enumerate(NPC_LANDMARKS.items(), start=1)
    )
    for landmark_id, town_id, name, kind, coordinates in (*npc_landmarks, *MONK_LANDMARKS):
        landmarks.append(
            {
                "id": landmark_id,
                "townId": town_id,
                "town": towns[town_id]["name"] if town_id is not None else "Blue Valley",
                "name": name,
                "type": kind,
                "position": coordinates,
            }
        )
    example_house = ET.parse(HOUSES).find("house[@houseid='2881']")
    if example_house is None:
        raise ValueError("Missing the example house 2881")
    town_id = int(example_house.attrib["townid"])
    landmarks.append(
        {
            "id": "house-2881",
            "townId": town_id,
            "town": towns[town_id]["name"],
            "name": example_house.attrib["name"],
            "type": "house",
            "position": [int(example_house.attrib[f"entry{axis}"]) for axis in "xyz"],
        }
    )
    return sorted(towns.values(), key=lambda town: town["name"]), landmarks


def main():
    towns, landmarks = map_locations()
    targets = defaultdict(list)
    for row in read_csv(AUTHORED / "hunt_targets.csv"):
        targets[int(row["script_id"])].append(row["monster_name"])

    actions = []
    hunts = []
    for row in read_csv(AUTHORED / "hunt_scripts.csv"):
        if row["enabled"] != "1":
            continue
        hunt_id, mask = int(row["id"]), int(row["vocation_mask"])
        waypoints = read_csv(AUTHORED / "hunt_waypoints" / f"{hunt_id}.csv")
        first_patrol = next((position(point) for point in waypoints if point["phase"] == "hunt_patrol"), None)
        start = next((position(point) for point in waypoints if point["phase"] == "travel_to"), None)
        town = TOWN_LABELS.get(row["town_name"], row["town_name"])
        info = {
            "id": hunt_id,
            "name": row["name"],
            "townId": int(row["town_id"]),
            "town": town,
            "minLevel": int(row["min_level"]),
            "maxLevel": int(row["max_level"]),
            "vocationMask": mask,
            "vocations": [name for index, name in enumerate(VOCATIONS) if not mask or mask & (1 << index)],
            "kind": row["script_category"],
            "isQuest": row["is_quest"] == "1",
            "position": first_patrol or start or (position(waypoints[0]) if waypoints else None),
            "routeStart": start,
            "targets": sorted(set(targets[hunt_id]), key=str.casefold),
        }
        route = []
        for point in waypoints:
            action = point["waypoint_type"]
            if action not in actions:
                actions.append(action)
            packed = [*position(point), PHASES.index(point["phase"]), actions.index(action)]
            if point["label"]:
                packed.append(point["label"])
            route.append(packed)
        hunts.append((info, route))

    floors = []
    for floor in range(16):
        image = f"{FLOOR_ASSETS}/floor-{floor:02}.png"
        if not (REPO / image).is_file():
            raise FileNotFoundError(image)
        floors.append({"z": floor, "src": f"../../{image}"})
    map_data = {
        "bounds": {
            "minX": ORIGIN_X,
            "minY": ORIGIN_Y,
            "maxX": ORIGIN_X + WIDTH - 1,
            "maxY": ORIGIN_Y + HEIGHT - 1,
            "width": WIDTH,
            "height": HEIGHT,
        },
        "attribution": "tibia-map-data / tibiamaps.io (MIT), mapas do World Map do Canary",
        "floors": floors,
        "towns": towns,
        "landmarks": landmarks,
    }

    def serialize(value):
        return json.dumps(value, ensure_ascii=False, separators=(",", ":"))

    output = GUIDE / "assets/map-data.js"
    output.parent.mkdir(parents=True, exist_ok=True)
    with output.open("w", encoding="utf-8", newline="\n") as stream:
        stream.write("// Gerado por tools/build_map_data.py a partir dos dados do Canary.\n")
        stream.write("(() => {\n")
        stream.write(f"  const phases = {serialize(PHASES)};\n")
        stream.write(f"  const actions = {serialize(actions)};\n")
        stream.write("  const entries = [\n")
        for info, route in hunts:
            stream.write(f"    [{serialize(info)},{serialize(route)}],\n")
        stream.write("  ];\n")
        stream.write(f"  const map = {serialize(map_data)};\n")
        stream.write("""
  // Decode waypoints only when the guide opens a route.
  map.hunts = entries.map(([hunt, points]) => {
    let route;
    return Object.defineProperty(hunt, "route", {
      enumerable: true,
      get() {
        route ??= points.map(([x, y, z, phase, action, label = ""]) => ({
          position: [x, y, z],
          phase: phases[phase],
          action: actions[action],
          label,
        }));
        return route;
      },
    });
  });
  window.canaryGuideMap = map;
})();
""")
    print(f"{len(hunts)} routes, {sum(len(route) for _, route in hunts)} waypoints, "
          f"{len(floors)} floors and {len(landmarks)} map landmarks exported to {output.name}")


if __name__ == "__main__":
    main()
