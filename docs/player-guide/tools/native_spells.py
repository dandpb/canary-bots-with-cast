"""Export the installed client's icons and effects for the guide's Canary spells."""

from argparse import ArgumentParser
from collections.abc import Iterable
from dataclasses import dataclass
import json
from pathlib import Path
import re


GUIDE = Path(__file__).resolve().parents[1]
SERVER = GUIDE.parents[1]
CLIENT = SERVER.parent / "tibia-otclient"
ASSET_VERSION = "1525"
ICON_SOURCE = "data/images/game/spells/spell-icons-32x32.png"
SPELL_INFO_SOURCE = "modules/gamelib/spells.lua"
FRAME_DIRECTORY = Path("assets/native/spells")
MANIFEST = Path("assets/native-spells.js")

SPELL_WORDS = re.compile(r'\bspell:words\("([^"]+)"\)')
SPELL_ICONS = re.compile(r"\bwords\s*=\s*'([^']+)'.*?\bclientId\s*=\s*(\d+)")
EFFECT_CALL = re.compile(
    r"setParameter\(\s*COMBAT_PARAM_(?:EFFECT|DISTANCEEFFECT)\s*,\s*"
    r"(?P<combat>CONST_(?:ME|ANI)_\w+)"
    r"|sendMagicEffect\(\s*(?P<direct>CONST_ME_\w+)"
)
NUMERIC_EFFECT = re.compile(r"^\s*(CONST_(?:ME|ANI)_\w+)\s*=\s*(0x[0-9a-fA-F]+|\d+)\s*,", re.M)

# Combat::addDistanceEffect resolves WEAPONTYPE to a known sprite for these
# weapon classes. Other equipped missile weapons use their item shootType.
WEAPON_MISSILES = {
    "CONST_ANI_WHIRLWINDSWORD": "Projétil com espada",
    "CONST_ANI_WHIRLWINDAXE": "Projétil com machado",
    "CONST_ANI_WHIRLWINDCLUB": "Projétil com clava",
    "CONST_ANI_CAKE": "Projétil com arma de punho",
}

# Combat::monkEffectByElementalBond can substitute these IDs when a Monk is
# using a weapon with the corresponding elemental bond. The white Lua effect
# stays available as the first non-weapon variant.
MONK_VARIANTS = {
    "CONST_ME_CLAW_WHITE": (
        ("CONST_ME_CLAW_GREEN", "Efeito com vínculo de terra"),
        ("CONST_ME_CLAW_PINK", "Efeito com vínculo de fogo"),
    ),
    "CONST_ME_WHIRLWIND_BLOW_WHITE": (
        ("CONST_ME_WHIRLWIND_BLOW_GREEN", "Efeito com vínculo de terra"),
        ("CONST_ME_WHIRLWIND_BLOW_PINK", "Efeito com vínculo de fogo"),
    ),
}
HARMONY_SPELLS = {"exori infir pug", "exori infir nia", "exori pug", "exori nia", "exori mas pug"}

ROLE_LABELS = {
    ("exani tera", "CONST_ME_POFF"): "Fumaça no ponto de partida",
    ("exani tera", "CONST_ME_TELEPORT"): "Efeito na saída, se a subida funcionar",
    ("exura sio", "CONST_ME_MAGIC_BLUE"): "Efeito no conjurador",
    ("exura sio", "CONST_ME_MAGIC_GREEN"): "Efeito no aliado",
    ("exura tio sio", "CONST_ME_MAGIC_GREEN"): "Efeito no aliado",
    ("utevo lux", "CONST_ME_MAGIC_BLUE"): "Brilho da conjuração",
    ("utani hur", "CONST_ME_MAGIC_GREEN"): "Brilho da conjuração",
}

NOTES = {
    "exani tera": "O ponto de partida recebe a fumaça antes da verificação. A saída recebe o efeito de teleporte se a subida funcionar.",
    "exura sio": "O brilho azul aparece no conjurador. O brilho verde acompanha a cura do aliado.",
    "exori ico": "O projétil depende da arma equipada. As variantes abaixo vêm dos tipos de arma definidos no servidor.",
    "exori hur": "O projétil depende da arma equipada. As variantes abaixo vêm dos tipos de arma definidos no servidor.",
    "utevo lux": "O brilho da conjuração é um sprite. A iluminação persistente vem do sistema de luz do cliente.",
    "utani hur": "O brilho ocorre na conjuração. O movimento acelerado usa o deslocamento normal do cliente.",
}


@dataclass(frozen=True)
class NativeVisual:
    kind: str
    id: int
    label: str
    constant: str


def guide_spells(guide: Path) -> dict[str, str]:
    page = (guide / "index.html").read_text(encoding="utf-8")
    table = page.split('<tbody id="spell-rows">', 1)[1].split("</tbody>", 1)[0]
    spells = {
        name.strip(): words.split(' "', 1)[0]
        for name, words in re.findall(r'<th scope="row">([^<]+)<code>([^<]+)</code></th>', table)
    }
    if not spells:
        raise ValueError("The guide has no readable spell rows")
    if len(spells) != len(set(spells.values())):
        raise ValueError("The guide repeats a spell incantation")
    return spells


def spell_scripts(server: Path, words: Iterable[str]) -> dict[str, tuple[Path, str]]:
    expected = set(words)
    sources: dict[str, tuple[Path, str]] = {}
    for path in sorted((server / "data/scripts/spells").rglob("*.lua")):
        script = path.read_text(encoding="utf-8-sig")
        for match in SPELL_WORDS.finditer(script):
            registered_words = match[1]
            if registered_words not in expected:
                continue
            if registered_words in sources:
                raise ValueError(f"Multiple registrations for {registered_words}: {sources[registered_words][0]} and {path}")
            sources[registered_words] = (path.relative_to(server), script)
    if missing := expected.difference(sources):
        raise ValueError(f"Spells are missing from the local server: {', '.join(sorted(missing))}")
    return sources


def native_visuals(words: str, script: str, effects_ids: dict[str, int]) -> list[NativeVisual]:
    constants: dict[str, str] = {}
    for match in EFFECT_CALL.finditer(script):
        constant = match["combat"] or match["direct"]
        if constant == "CONST_ANI_WEAPONTYPE":
            constants.update(WEAPON_MISSILES)
            continue
        if constant in {"CONST_ME_NONE", "CONST_ANI_NONE"}:
            continue
        fallback = "Projétil" if constant.startswith("CONST_ANI_") else "Efeito da magia"
        constants[constant] = ROLE_LABELS.get((words, constant), fallback)
        constants.update(MONK_VARIANTS.get(constant, ()))
    if words == "exura sio":
        # The direct cast effect runs before the target combat in the callback.
        constants = dict(sorted(constants.items(), key=lambda entry: entry[0] != "CONST_ME_MAGIC_BLUE"))
    if words in HARMONY_SPELLS:
        # Spell::postCastSpell routes Harmony healing through Combat::harmonyHeal.
        constants["CONST_ME_MAGIC_BLUE"] = "Brilho quando Harmony cura"
    return [
        NativeVisual("missile" if constant.startswith("CONST_ANI_") else "effect", effects_ids[constant], label, constant)
        for constant, label in constants.items()
    ]


def read_effect_ids(server: Path = SERVER) -> dict[str, int]:
    header = (server / "src/utils/utils_definitions.hpp").read_text(encoding="utf-8")
    return {constant: int(value, 0) for constant, value in NUMERIC_EFFECT.findall(header)}


def sprite_file(image_module, destination: Path, visual: NativeVisual, frames, *, frame_directory: Path = FRAME_DIRECTORY) -> dict:
    width, height = frames[0][0].size
    columns = min(len(frames), max(1, 1024 // width))
    rows = (len(frames) + columns - 1) // columns
    sheet = image_module.new("RGBA", (width * columns, height * rows))
    poster = 0
    poster_area = -1
    for index, (frame, _) in enumerate(frames):
        if frame.size != (width, height):
            raise ValueError(f"Non-uniform native frames for {visual.constant}")
        frame = frame.convert("RGBA")
        alpha = frame.getchannel("A").histogram()
        visible_pixels = width * height - alpha[0]
        if visible_pixels > poster_area:
            poster = index
            poster_area = visible_pixels
        sheet.paste(frame, (index % columns * width, index // columns * height))
    if poster_area <= 0:
        return {}
    path = frame_directory / f"{visual.kind}-{visual.id}.png"
    sheet.save(destination / path, optimize=True)
    return {
        "src": path.as_posix(),
        "width": width,
        "height": height,
        "frameCount": len(frames),
        "frameMs": [duration for _, duration in frames],
        "columns": columns,
        "poster": poster,
    }


def export_spells(
    *,
    server: Path = SERVER,
    client: Path = CLIENT,
    guide: Path = GUIDE,
    destination: Path = GUIDE,
    assets: Path | None = None,
) -> dict:
    from PIL import Image

    from native_client_assets import ClientAssets

    spells = guide_spells(guide)
    sources = spell_scripts(server, spells.values())
    effects_ids = read_effect_ids(server)
    icons = dict(SPELL_ICONS.findall((client / SPELL_INFO_SOURCE).read_text(encoding="utf-8")))
    native = ClientAssets(assets or client / "data/things" / ASSET_VERSION)
    manifest: dict[str, dict] = {}
    cache: dict[tuple[str, int], dict] = {}
    (destination / FRAME_DIRECTORY).mkdir(parents=True, exist_ok=True)
    with Image.open(client / ICON_SOURCE) as icon_sheet:
        for name, words in spells.items():
            source, script = sources[words]
            choices = native_visuals(words, script, effects_ids)
            if (icon := icons.get(words)) is not None:
                choices.insert(0, NativeVisual("icon", int(icon), "Ícone do cliente", ""))
            sequences = []
            missing = []
            for visual in choices:
                key = (visual.kind, visual.id)
                if key not in cache:
                    if visual.kind == "icon":
                        left = visual.id * 32
                        frames = [(icon_sheet.crop((left, 0, left + 32, 32)), 0)] if left + 32 <= icon_sheet.width and icon_sheet.height >= 32 else []
                    else:
                        frames = native.frames(visual.kind, visual.id, direction="east")
                    cache[key] = sprite_file(Image, destination, visual, frames) if frames else {}
                if frame := cache[key]:
                    sequences.append({**frame, "label": visual.label, "kind": visual.kind, "id": visual.id, "constant": visual.constant})
                else:
                    missing.append({"kind": visual.kind, "id": visual.id, "constant": visual.constant})
            note = NOTES.get(words, "")
            if icon is None:
                note = f"O Spell List local não tem uma entrada para esta magia. {note}".rstrip()
            if words in HARMONY_SPELLS:
                note = "O brilho azul aparece quando Harmony cura."
                if any(item.constant in MONK_VARIANTS for item in choices):
                    note += " A cor do golpe pode mudar com o vínculo elemental da arma."
            manifest[words] = {
                "name": name,
                "source": source.as_posix(),
                "sequences": sequences,
                "missing": missing,
                "note": note,
            }
    (destination / MANIFEST).write_text(
        "window.canaryGuideNativeSpells = " + json.dumps(manifest, ensure_ascii=False, indent=2) + ";\n",
        encoding="utf-8",
        newline="\n",
    )
    return manifest


def main() -> None:
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("--client", type=Path, default=CLIENT, help="Path to the installed OTClient checkout")
    parser.add_argument("--assets", type=Path, help="Override the local 15.25 things directory")
    parser.add_argument("--output", type=Path, default=GUIDE, help="Output directory for the guide files")
    args = parser.parse_args()
    manifest = export_spells(client=args.client, assets=args.assets, destination=args.output)
    icons = sum(any(item["kind"] == "icon" for item in record["sequences"]) for record in manifest.values())
    effects = sum(any(item["kind"] == "effect" for item in record["sequences"]) for record in manifest.values())
    missing = sum(len(record["missing"]) for record in manifest.values())
    print(f"{len(manifest)} guide spells; {icons} native icons; {effects} spells with a native impact effect; {missing} missing appearances")


if __name__ == "__main__":
    main()
