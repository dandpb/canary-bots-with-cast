"""Export the bestiary's configured appearances from a local OTClient catalog."""

import argparse
import hashlib
import io
import json
import re
from pathlib import Path

from PIL import Image

from build_monster_data import DATAPACK, REPO, SPELL_NAME, array_records, assignment, scalar, table_body, table_fields, without_comments
from native_client_assets import ClientAssets, default_assets_path
from native_spells import EFFECT_CALL, read_effect_ids


GUIDE = REPO / "docs/player-guide"
MONSTER_DATA = GUIDE / "assets/monster-data.js"
MANIFEST = GUIDE / "assets/native-monsters.js"
SPRITE_DIR = GUIDE / "assets/native/monsters"
COLOR_KEYS = ("lookHead", "lookBody", "lookLegs", "lookFeet")
GROUPS = (("idle", "Em repouso · sul"), ("moving", "Caminhando · sul"))
ABILITY_NAMES = {
    "melee": "Corpo a corpo", "combat": "Combate", "condition": "Condição", "speed": "Velocidade",
    "outfit": "Transformação", "drunk": "Embriaguez", "invisible": "Invisibilidade",
    "firefield": "Campo de fogo", "poisonfield": "Campo de veneno", "energyfield": "Campo de energia",
}
ELEMENT_NAMES = {
    "physical": "Físico", "fire": "Fogo", "energy": "Energia", "earth": "Terra", "ice": "Gelo",
    "death": "Morte", "holy": "Sagrado", "healing": "Cura", "lifedrain": "Dreno de vida",
    "manadrain": "Dreno de mana", "drown": "Afogamento", "poison": "Veneno",
}
CAST_CALLBACK = re.compile(r"\b(?:function\s+spell\.onCastSpell\s*\(|spell\.onCastSpell\s*=\s*function\s*\()")
COMBAT_OWNER = re.compile(r"\b([A-Za-z_]\w*):$")


def monster_profiles() -> dict[str, dict]:
    text = MONSTER_DATA.read_text(encoding="utf-8")
    _, marker, entries = text.partition("window.canaryGuideMonsters = Object.assign(Object.create(null), {")
    if not marker:
        raise ValueError(f"Bestiary profile data is missing in {MONSTER_DATA}")
    entries, marker, _ = entries.partition("\n});")
    if not marker:
        raise ValueError(f"Bestiary profile data is incomplete in {MONSTER_DATA}")
    return json.loads("{" + entries.rstrip().removesuffix(",") + "}")


def read_outfit(text: str) -> dict[str, int]:
    literal = assignment(text, "outfit")
    body = table_body(literal) if literal else None
    if body is None:
        return {}

    outfit = {}
    for name, value in table_fields(body).items():
        parsed = scalar(value)
        if type(parsed) is int:
            outfit[name] = parsed
    return outfit


def named_spells() -> dict[str, str]:
    by_name = {}
    duplicates = set()
    for root in (REPO / "data/scripts/spells", DATAPACK / "scripts/spells"):
        for file in sorted(root.rglob("*.lua")):
            text = without_comments(file.read_text(encoding="utf-8-sig"))
            declarations = list(SPELL_NAME.finditer(text))
            for declaration in declarations:
                name = scalar(declaration[1]).casefold()
                if len(declarations) != 1 or name in by_name:
                    duplicates.add(name)
                by_name[name] = text
    return {name: script for name, script in by_name.items() if name not in duplicates}


def registered_effects(script: str):
    cast = CAST_CALLBACK.search(script)
    registration = SPELL_NAME.search(script)
    if cast is None or registration is None or cast.start() >= registration.start():
        return

    callback = script[cast.start():registration.start()]
    for match in EFFECT_CALL.finditer(script):
        if match["direct"] and cast.start() <= match.start() < registration.start():
            yield match["direct"]
        elif match["combat"]:
            owner = COMBAT_OWNER.search(script[max(0, match.start() - 80):match.start()])
            if owner and re.search(rf"\b{re.escape(owner[1])}:execute\s*\(", callback):
                yield match["combat"]


def monster_combat_visuals(text: str, spells: dict[str, str], identifiers: dict[str, int]):
    for field, group in (("attacks", "Ataque"), ("defenses", "Defesa")):
        values = assignment(text, field) or ""
        for index, ability in enumerate(array_records(table_body(values) or ""), 1):
            name = scalar(ability.get("name", ""))
            if not isinstance(name, str):
                continue

            # Registered spells take precedence over the fields in a monster's spell table.
            if name.casefold() in spells:
                constants = registered_effects(spells[name.casefold()])
            elif name in ABILITY_NAMES or name == "effect":
                effect = scalar(ability.get("effect", ""))
                missile = scalar(ability.get("shootEffect", "")) or scalar(ability.get("shooteffect", ""))
                constants = (effect,) if name == "melee" else (effect, missile)
            else:
                continue

            raw = ability.get("type", "").removeprefix("COMBAT_").removeprefix("CONDITION_").removesuffix("DAMAGE").lower()
            name_label = ABILITY_NAMES.get(name, name)
            if raw in ELEMENT_NAMES:
                name_label += " · " + ELEMENT_NAMES[raw]
            for constant in dict.fromkeys(constants):
                if not isinstance(constant, str) or not (identifier := identifiers.get(constant)):
                    continue
                kind = "missile" if constant.startswith("CONST_ANI_") else "effect"
                visual = "Projétil" if kind == "missile" else "Efeito"
                label = f"{group} {index} · {name_label} · {visual} {identifier}"
                yield kind, identifier, label


def sprite_sheet(frames: list[tuple[Image.Image, int]], label: str) -> dict:
    width, height = frames[0][0].size
    if any(frame.size != (width, height) for frame, _ in frames):
        raise ValueError("One outfit animation uses differently sized frames")

    columns = min(4, len(frames))
    rows = (len(frames) + columns - 1) // columns
    sheet = Image.new("RGBA", (width * columns, height * rows))
    poster = 0
    poster_area = 0
    for index, (frame, _) in enumerate(frames):
        area = width * height - frame.getchannel("A").histogram()[0]
        if area > poster_area:
            poster, poster_area = index, area
        sheet.paste(frame, ((index % columns) * width, (index // columns) * height))

    buffer = io.BytesIO()
    sheet.save(buffer, format="PNG", optimize=True)
    png = buffer.getvalue()
    sprite = SPRITE_DIR / (hashlib.sha256(png).hexdigest()[:24] + ".png")
    if not sprite.exists():
        sprite.write_bytes(png)

    return {
        "src": sprite.relative_to(GUIDE).as_posix(),
        "width": width,
        "height": height,
        "frameCount": len(frames),
        "frameMs": [duration for _, duration in frames],
        "columns": columns,
        "label": label,
        "poster": poster,
    }


def export_monsters(reader: ClientAssets) -> dict[str, dict]:
    SPRITE_DIR.mkdir(parents=True, exist_ok=True)
    entries = {}
    previews = {}
    effect_previews = {}
    effects_ids = read_effect_ids(REPO)
    scripts = named_spells()
    for name, profile in monster_profiles().items():
        path = profile.get("source")
        text = without_comments((REPO / path).read_text(encoding="utf-8-sig")) if path else ""
        entry = {"lookType": None, "sequences": [], "combat": []}
        if outfit := read_outfit(text):
            look_type = outfit.get("lookType", 0)
            colors = tuple(outfit.get(field, 0) for field in COLOR_KEYS)
            addons = outfit.get("lookAddons", 0)
            if look_type > 0 and not any(outfit.get(field) for field in ("lookTypeEx", "lookMount")):
                entry["lookType"] = look_type
                preview_key = (look_type, colors, addons)
                if preview_key not in previews:
                    sequences = []
                    for group, label in GROUPS:
                        frames = reader.frames(
                            "outfit", look_type, direction="south", animation=group,
                            colors=colors, addons=addons, strict_group=True,
                        )
                        if frames:
                            rendered = sprite_sheet(frames, label)
                            signatures = {(record["src"], tuple(record["frameMs"])) for record in sequences}
                            if (rendered["src"], tuple(rendered["frameMs"])) not in signatures:
                                sequences.append(rendered)
                    if not sequences:
                        frames = reader.frames("outfit", look_type, direction="south", colors=colors, addons=addons)
                        if frames:
                            sequences.append(sprite_sheet(frames, "Quadros do cliente · sul"))
                    previews[preview_key] = sequences
                entry["sequences"] = previews[preview_key]
        for kind, identifier, label in monster_combat_visuals(text, scripts, effects_ids):
            key = (kind, identifier)
            if key not in effect_previews:
                frames = reader.frames(kind, identifier, direction="east")
                effect_previews[key] = sprite_sheet(frames, label) if frames else None
            if tabs := effect_previews[key]:
                entry["combat"].append({**tabs, "label": label, "kind": kind, "id": identifier})
        entries[name] = entry
    return entries


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--client-assets", type=Path, help="path to the local OTClient 15.25 assets")
    args = parser.parse_args()
    reader = ClientAssets(args.client_assets or default_assets_path())
    entries = export_monsters(reader)
    payload = json.dumps(entries, ensure_ascii=False, separators=(",", ":"), indent=2)
    MANIFEST.write_text(
        "// Gerado por tools/native_monsters.py com os assets originais do OTClient 15.25.\n"
        f"window.canaryGuideNativeMonsters = {payload};\n",
        encoding="utf-8", newline="\n",
    )
    available = sum(bool(record["sequences"]) for record in entries.values())
    print(f"{available}/{len(entries)} monsters with native client media")
    combat = sum(len(record["combat"]) for record in entries.values())
    with_combat = sum(bool(record["combat"]) for record in entries.values())
    print(f"{combat} configured native effect references across {with_combat} monsters")
    unavailable = [name for name, record in entries.items() if not record["sequences"]]
    if unavailable:
        print(f"Missing source or matching client appearance: {', '.join(unavailable)}")


if __name__ == "__main__":
    main()
