"""Export the monster records referenced by enabled Canary hunts for offline use."""

import csv
import json
import re
from collections import defaultdict
from pathlib import Path


REPO = Path(__file__).resolve().parents[3]
AUTHORED = REPO / "data/bot/authored"
DATAPACK = REPO / "data-otservbr-global"
OUTPUT = REPO / "docs/player-guide/assets/monster-data.js"

QUOTED = r"""(?:"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*')"""
TOKENS = re.compile(
    rf"(?P<comment>--\[(?P<equals>=*)\[.*?\](?P=equals)\]|--[^\n]*)"
    rf"|(?P<string>{QUOTED}|\[(?P<string_equals>=*)\[.*?\](?P=string_equals)\])"
    r"|(?P<symbol>[{}\[\](),;])",
    re.S,
)
MONSTER_NAME = re.compile(rf"Game\.createMonsterType\(\s*({QUOTED})\s*\)")
SPELL_NAME = re.compile(rf"\bspell:name\(\s*({QUOTED})\s*\)")
IDENTIFIER = re.compile(r"[A-Za-z_]\w*")
NUMBER = re.compile(r"-?\d+(?:\.\d+)?")
FIELD = re.compile(r"^([A-Za-z_]\w*)\s*=\s*(.*)\Z", re.S)
SCALAR_STATISTICS = ("health", "maxHealth", "experience", "speed")
SPELL_NUMBERS = {
    "minDamage": "min",
    "maxDamage": "max",
    "chance": "chance",
    "interval": "interval",
    "range": "range",
    "radius": "radius",
    "length": "length",
    "spread": "spread",
    "duration": "duration",
    "speedChange": "speedChange",
}
FIELD_ELEMENTS = {"firefield": "fire", "poisonfield": "earth", "energyfield": "energy"}


def read_csv(path):
    with path.open(encoding="utf-8-sig", newline="") as stream:
        return list(csv.DictReader(line for line in stream if line.strip() and not line.lstrip().startswith("#")))


def without_comments(source):
    return TOKENS.sub(
        lambda match: re.sub(r"[^\n]", " ", match[0]) if match["comment"] else match[0],
        source,
    )


def table_body(value):
    """Return the contents of one Lua table literal, respecting strings and comments."""
    if not value.startswith("{"):
        return None
    depth = 0
    for token in TOKENS.finditer(value):
        if token["symbol"] == "{":
            depth += 1
        elif token["symbol"] == "}":
            depth -= 1
            if not depth:
                return value[1:token.start()]
    return None


def table_items(body):
    start = depth = 0
    for token in TOKENS.finditer(body):
        symbol = token["symbol"]
        if symbol in ("{", "[", "("):
            depth += 1
        elif symbol in ("}", "]", ")"):
            depth -= 1
        elif symbol in (",", ";") and not depth:
            yield body[start:token.start()].strip()
            start = token.end()
    yield body[start:].strip()


def table_fields(body):
    return {field[1]: field[2] for item in table_items(body) if (field := FIELD.fullmatch(item))}


def array_records(body):
    for item in table_items(body):
        if (record := table_body(item)) is not None:
            yield table_fields(record)


def scalar(raw):
    value = raw.strip()
    if re.fullmatch(QUOTED, value):
        return re.sub(r"""\\(["'\\])""", r"\1", value[1:-1])
    if NUMBER.fullmatch(value):
        return float(value) if "." in value else int(value)
    if value in ("true", "false"):
        return value == "true"
    if IDENTIFIER.fullmatch(value):
        return value
    return None


def assignment(source, key):
    match = re.search(rf"^\s*monster\.{key}\s*=\s*", source, re.M)
    return source[match.end():] if match else None


def damage_type(raw):
    if raw.startswith("COMBAT_"):
        return raw.removeprefix("COMBAT_").removesuffix("DAMAGE").lower()
    return None


def condition_type(raw):
    return raw.removeprefix("CONDITION_").lower() if raw.startswith("CONDITION_") else None


def spell_record(fields):
    name = scalar(fields.get("name", ""))
    script = scalar(fields.get("script", ""))
    if not isinstance(name, str) and not isinstance(script, str):
        return None

    spell = {"name": name or script}
    raw_type = fields.get("type", "").strip()
    element = damage_type(raw_type) or FIELD_ELEMENTS.get(name)
    if name == "melee":
        element = element or "physical"
    if element:
        spell["type"] = element
    if script:
        spell["script"] = script

    for lua_key, key in SPELL_NUMBERS.items():
        value = scalar(fields.get(lua_key, ""))
        if type(value) in (int, float):
            spell[key] = value
    target = scalar(fields.get("target", ""))
    if isinstance(target, bool):
        spell["target"] = target

    condition = condition_type(raw_type)
    if (nested := table_body(fields.get("condition", ""))) is not None:
        condition = condition_type(table_fields(nested).get("type", "")) or condition
    if name == "speed" and spell.get("speedChange", 0) < 0:
        condition = "paralyze"
    if condition:
        spell["condition"] = condition
    return spell


def elemental_records(body):
    result = []
    for fields in array_records(body):
        element = damage_type(fields.get("type", "").strip())
        percent = scalar(fields.get("percent", ""))
        if element and type(percent) in (int, float) and percent:
            result.append({"type": element, "percent": percent})
    return result


def summon_records(body):
    summons = table_body(table_fields(body).get("summons", ""))
    result = []
    for fields in array_records(summons or ""):
        name = scalar(fields.get("name", ""))
        if not isinstance(name, str):
            continue
        summon = {"name": name}
        for lua_key, key in (("chance", "chance"), ("interval", "interval"), ("count", "max")):
            value = scalar(fields.get(lua_key, ""))
            if type(value) is int:
                summon[key] = value
        result.append(summon)
    return result


def index_monsters():
    definitions = defaultdict(list)
    # The player guide describes the default OTServBR Global datapack. The
    # optional data-canary pack must not override its combat statistics.
    for path in sorted((DATAPACK / "monster").rglob("*.lua")):
        source = without_comments(path.read_text(encoding="utf-8-sig"))
        for declaration in MONSTER_NAME.finditer(source):
            name = scalar(declaration[1])
            definitions[name.casefold()].append((name, path))
    return definitions


def index_spell_hints():
    by_name = defaultdict(list)
    by_script = {}
    directory = DATAPACK / "scripts/spells/monster"
    for path in sorted(directory.rglob("*.lua")):
        source = without_comments(path.read_text(encoding="utf-8-sig"))
        types = {
            damage_type(match)
            for match in re.findall(r":setParameter\(\s*COMBAT_PARAM_TYPE\s*,\s*(COMBAT_\w+)\s*\)", source)
        }
        conditions = {
            condition_type(kind)
            for variable, kind in re.findall(r"\b(\w+)\s*=\s*Condition\(\s*(CONDITION_\w+)\s*\)", source)
            if re.search(rf":addCondition\(\s*{variable}\s*\)", source)
        }
        summons = {
            scalar(match)
            for match in re.findall(rf"Game\.createMonster\(\s*({QUOTED})\s*,", source)
        }
        hints = {"scriptSource": path.relative_to(REPO).as_posix()}
        if len(types) == 1:
            hints["type"] = next(iter(types))
        if len(conditions) == 1:
            hints["condition"] = next(iter(conditions))
        if re.search(r":setArea\(", source):
            hints["area"] = True
        if re.search(r"\bspell:needDirection\(\s*true\s*\)", source):
            hints["directional"] = True
        if re.search(r"\bspell:needTarget\(\s*true\s*\)", source):
            hints["target"] = True
        if summons:
            hints["summonNames"] = sorted(summons, key=str.casefold)
        for declaration in SPELL_NAME.finditer(source):
            by_name[scalar(declaration[1]).casefold()].append(hints)
        by_script[path.relative_to(directory).with_suffix("").as_posix()] = hints
    return {key: values[0] for key, values in by_name.items() if len(values) == 1}, by_script


def punctuation_key(name):
    return "".join(character for character in name.casefold() if character.isalnum())


def export_bestiary(targets, definitions):
    aliases = defaultdict(list)
    for key in definitions:
        aliases[punctuation_key(key)].append(key)
    labels = {}
    entries = {}

    for target in sorted(targets, key=str.casefold):
        labels[target] = matches = []
        if target.strip().casefold() == "all creatures":
            continue
        # Imported route labels can contain a whole comma-separated list or
        # a clipped last member. Only accept individually verified names in
        # such lists. Keep standalone unknown labels visible as such.
        tokens = (target,) if target.strip().casefold() in definitions else target.split(",")
        for token in tokens:
            name = token.strip()
            key = name.casefold()
            candidates = aliases.get(punctuation_key(name), ())
            if key not in definitions and len(candidates) == 1:
                key = candidates[0]
            if key in definitions:
                title = definitions[key][0][0]
                if title not in entries:
                    entries[title] = monster_record(title, definitions[key])
            elif len(tokens) == 1 and name:
                title = name
                entries.setdefault(title, unknown_record(title))
            else:
                continue
            if title not in matches:
                matches.append(title)
    by_name, by_script = index_spell_hints()
    for record in entries.values():
        for spell in record["attacks"] + record["defenses"]:
            hints = by_script.get(spell["script"]) if "script" in spell else by_name.get(spell["name"].casefold())
            if hints:
                for key, value in hints.items():
                    spell.setdefault(key, value)
    return entries, labels


def unknown_record(title):
    return {
        "title": title,
        "source": None,
        "incomplete": True,
        "attacks": [],
        "defenses": [],
        "summons": [],
        "elements": [],
        "immunities": [],
    }


def monster_record(title, definitions):
    record = unknown_record(title)
    if len(definitions) != 1:
        return record
    _, path = definitions[0]
    source = without_comments(path.read_text(encoding="utf-8-sig"))
    if len(MONSTER_NAME.findall(source)) != 1:
        return record

    record["source"] = path.relative_to(REPO).as_posix()
    record["incomplete"] = False
    for key in SCALAR_STATISTICS:
        raw = assignment(source, key)
        if raw is None:
            continue
        value = scalar(raw.splitlines()[0])
        if type(value) is int:
            record[key] = value
        else:
            record["incomplete"] = True

    tables = {}
    for key in ("attacks", "defenses", "elements", "immunities", "summon", "reflects", "heals", "flags"):
        raw = assignment(source, key)
        if raw is None:
            tables[key] = ""
        elif (body := table_body(raw)) is not None:
            tables[key] = body
        else:
            record["incomplete"] = True
            tables[key] = ""

    for key in ("attacks", "defenses"):
        for fields in array_records(tables[key]):
            spell = spell_record(fields)
            if spell is None:
                record["incomplete"] = True
            else:
                record[key].append(spell)

    record["elements"] = elemental_records(tables["elements"])
    for key in ("reflects", "heals"):
        effects = elemental_records(tables[key])
        if effects:
            record[key] = effects

    record["immunities"] = [
        name
        for entry in array_records(tables["immunities"])
        if entry.get("condition") == "true" or entry.get("combat") == "true"
        if isinstance(name := scalar(entry.get("type", "")), str)
    ]
    record["summons"] = summon_records(tables["summon"])
    distance = scalar(table_fields(tables["flags"]).get("targetDistance", ""))
    if type(distance) is int:
        record["targetDistance"] = distance
    return record


def main():
    script_ids = {row["id"] for row in read_csv(AUTHORED / "hunt_scripts.csv") if row["enabled"] == "1"}
    targets = {
        row["monster_name"]
        for row in read_csv(AUTHORED / "hunt_targets.csv")
        if row["script_id"] in script_ids and row["monster_name"].strip()
    }
    entries, labels = export_bestiary(targets, index_monsters())

    with OUTPUT.open("w", encoding="utf-8", newline="\n") as stream:
        stream.write("// Gerado por tools/build_monster_data.py a partir do datapack do Canary.\n")
        for name, data in (("Monsters", entries), ("MonsterTargets", labels)):
            stream.write(f"window.canaryGuide{name} = Object.assign(Object.create(null), {{\n")
            for key in sorted(data, key=str.casefold):
                encoded_key = json.dumps(key, ensure_ascii=False)
                encoded_data = json.dumps(data[key], ensure_ascii=False, separators=(",", ":"))
                stream.write(f"  {encoded_key}: {encoded_data},\n")
            stream.write("});\n")

    sourced = sum(record["source"] is not None for record in entries.values())
    complete = sum(not record["incomplete"] for record in entries.values())
    print(f"{len(entries)} monsters ({sourced} with a Lua source, {complete} with static data), {len(labels)} raw target labels")


if __name__ == "__main__":
    main()
