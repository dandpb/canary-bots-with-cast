"""Build the offline item catalog from Canary data and static acquisition sources."""

import json
import re
import xml.etree.ElementTree as ET
from collections import defaultdict
from math import hypot

from build_map_data import map_locations
from build_monster_data import (
    DATAPACK,
    MONSTER_NAME,
    QUOTED,
    REPO,
    array_records,
    scalar,
    table_body,
    table_fields,
    table_items,
    without_comments,
)


OUTPUT = REPO / "docs/player-guide/assets/item-data.js"
STAT_KEYS = {
    "attack", "defense", "extradef", "armor", "weight", "range", "hitchance",
    "shootrange", "speed", "containersize", "charges", "duration", "magiclevelpoints",
    "manashield", "healthgain", "managain", "criticalhitchance", "criticalhitamount",
    "lifeleechchance", "lifeleechamount", "manaleechchance", "manaleechamount",
    "imbuementslot", "classification", "weapontype", "slottype", "elementtype",
}
EQUIPMENT = {
    "ammunition", "amulets and necklaces", "armors", "boots", "extra slot",
    "helmet", "helmets", "legs", "rings", "shields", "spellbooks",
}
NPC_NAME = re.compile(rf"\blocal\s+internalNpcName\s*=\s*({QUOTED})")
POTION_ROW = re.compile(r"\[(\d+)\]\s*=\s*(\{.*)", re.S)


def literal(source, assignment):
    match = re.search(assignment + r"\s*=\s*", source)
    return table_body(source[match.end():]) if match else None


def attributes(element):
    return {attr.get("key", "").lower(): attr.get("value", "") for attr in element.findall("attribute")}


def potions():
    source = without_comments((REPO / "data/scripts/actions/items/potions.lua").read_text(encoding="utf-8"))
    for entry in table_items(literal(source, r"\blocal potions")):
        if match := POTION_ROW.fullmatch(entry):
            fields = table_fields(table_body(match[2]))
            stats = {}
            for key in ("health", "mana"):
                if values := table_body(fields.get(key, "")):
                    stats[key] = "–".join(value.strip() for value in table_items(values))
            vocations = [name.title() for name in re.findall(r"VOCATION\.BASE_ID\.([A-Z]+)", fields.get("vocations", ""))]
            yield int(match[1]), (stats, scalar(fields.get("level", "")), vocations)


def catalog():
    potion_data = dict(potions())
    items = {}
    names = defaultdict(list)
    for element in ET.parse(REPO / "data/items/items.xml").getroot().findall("item"):
        name = element.get("name", "").strip()
        if not name:
            continue
        start = int(element.get("id") or element.get("fromid"))
        end = int(element.get("toid") or start)
        attrs = attributes(element)
        restrictions = [attributes(node) for node in element.findall("attribute")
                        if node.get("key", "").lower() == "script"
                        and {"weapon", "moveevent"}.intersection(node.get("value", "").split(";"))]
        equip = [rule for rule in restrictions if rule.get("vocation") or rule.get("level")
                 or rule.get("maglevel") or rule.get("magiclevel")]
        rules = [{
            "vocations": [name.split(";")[0].strip() for name in rule.get("vocation", "").split(",") if name.strip()],
            "level": int(rule["level"]) if rule.get("level", "").isdigit() else None,
            "magic": rule.get("maglevel") or rule.get("magiclevel"),
            "penalty": rule.get("unproperly", "").lower() == "true",
        } for rule in equip]
        category = attrs.get("primarytype") or attrs.get("type") or "outros"
        equipped = bool(restrictions or attrs.get("slottype") or category in EQUIPMENT or category.endswith(" weapons"))
        stats = {key: value for key, value in attrs.items()
                 if key in STAT_KEYS or key.startswith(("absorbpercent", "fieldabsorbpercent", "skill", "element"))}
        for key in ("weapontype", "slot"):
            value = next((rule[key] for rule in restrictions if rule.get(key)), None)
            if value:
                stats.setdefault(key, value)
        for item_id in range(start, end + 1):
            row = {"id": item_id, "name": name, "type": category, "gear": equipped}
            if item_id in potion_data:
                effects, level, vocations = potion_data[item_id]
                row.update(type="potions", rules=[{"vocations": vocations, "level": level}])
                row["stats"] = {**stats, **effects}
            else:
                if rules:
                    row["rules"] = rules
                if stats:
                    row["stats"] = stats
            items[item_id] = row
            names[name.casefold()].append(item_id)
    return items, names


def spawn_positions(kind):
    """Use the same floor and XY offsets as the server. Sample distinct map areas."""
    samples = defaultdict(dict)
    world = DATAPACK / "world" / f"otservbr-{kind}.xml"
    for _, group in ET.iterparse(world, events=("end",)):
        if "centerx" not in group.attrib:
            continue
        x, y, z = (int(group.get(f"center{axis}")) for axis in "xyz")
        for child in group:
            if not (name := child.get("name")):
                continue
            px = x + int(child.get("x", "0"))
            py = y + int(child.get("y", "0"))
            samples[name.casefold()].setdefault((px // 64, py // 64, z), [px, py, z])
        group.clear()
    limit = 8 if kind == "monster" else 20
    return {name: list(points.values())[:limit] for name, points in samples.items()}


def loot_entries(body):
    for entry in array_records(body):
        chance = scalar(entry.get("chance", ""))
        if chance is not None and (type(chance) not in (int, float) or chance <= 0):
            continue
        yield entry
        if children := table_body(entry.get("child", "")):
            yield from loot_entries(children)


def item_sources(items, names):
    shops, buyers, drops = defaultdict(set), defaultdict(set), defaultdict(set)
    for path in sorted((DATAPACK / "npc").glob("*.lua")):
        source = without_comments(path.read_text(encoding="utf-8-sig"))
        name = NPC_NAME.search(source)
        shop = literal(source, r"\bnpcConfig\.shop")
        if name and shop and scalar(name[1]) != "Test Server":
            npc = scalar(name[1])
            currency = re.search(r"^\s*npcConfig\.currency\s*=\s*(\d+)", source, re.M)
            currency_id = int(currency[1]) if currency else None
            for entry in array_records(shop):
                item_id = scalar(entry.get("clientId", entry.get("clientid", "")))
                if item_id not in items:
                    continue
                for field, offers in (("buy", shops), ("sell", buyers)):
                    price = scalar(entry.get(field, ""))
                    if type(price) is int and price > 0:
                        offers[item_id].add((npc, price, currency_id))

    for path in sorted((DATAPACK / "monster").rglob("*.lua")):
        source = without_comments(path.read_text(encoding="utf-8-sig"))
        name = MONSTER_NAME.search(source)
        loot = literal(source, r"\bmonster\.loot")
        if name and loot:
            for entry in loot_entries(loot):
                item_id = scalar(entry.get("id", ""))
                item_name = scalar(entry.get("name", ""))
                if item_id is None and isinstance(item_name, str):
                    matching = names.get(item_name.casefold(), [])
                    if len(matching) == 1:
                        item_id = matching[0]
                if item_id in items:
                    drops[item_id].add(scalar(name[1]))

    for key, offers_by_id, direction in (("shops", shops, 1), ("buyers", buyers, -1)):
        for item_id, offers in offers_by_id.items():
            items[item_id][key] = sorted(offers, key=lambda offer: (
                offer[2] or 0, direction * offer[1], offer[0].casefold(),
            ))
    for item_id, sources in drops.items():
        items[item_id]["drops"] = sorted(sources, key=str.casefold)


def main():
    items, names = catalog()
    item_sources(items, names)
    payload = {
        "items": sorted(items.values(), key=lambda item: (not item["gear"] and not item.get("rules"),
                        not (item.get("shops") or item.get("drops")), item["name"].casefold(), item["id"])),
        "shops": spawn_positions("npc"),
        "drops": spawn_positions("monster"),
        "currency": {offer[2]: items[offer[2]]["name"] for item in items.values()
                     for key in ("shops", "buyers") for offer in item.get(key, ())
                     if offer[2] in items},
    }
    _, landmarks = map_locations()
    anchors = [(mark["town"], mark["position"]) for mark in landmarks
               if mark["type"] in {"temple", "depot", "shop"}]
    cities = {}
    for name, points in payload["shops"].items():
        locations = []
        for x, y, z in points:
            nearby = [(hypot(x - ax, y - ay), city) for city, (ax, ay, az) in anchors
                      if abs(z - az) <= 4 and hypot(x - ax, y - ay) <= 72]
            locations.append(min(nearby)[1] if nearby else None)
        if any(locations):
            cities[name] = locations
    payload["shopCities"] = cities
    OUTPUT.write_text("window.CanaryItemCatalog = " + json.dumps(payload, ensure_ascii=False, separators=(",", ":")) + ";\n",
                      encoding="utf-8", newline="\n")
    print(f"{len(items)} itens, {sum('shops' in item for item in items.values())} à venda, "
          f"{sum('buyers' in item for item in items.values())} com compradores, "
          f"{sum('drops' in item for item in items.values())} em listas de saque")


if __name__ == "__main__":
    main()
