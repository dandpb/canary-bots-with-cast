"""Read the local OTClient 15.25 appearance data and original sprite frames.

The wire fields are from OTClient's src/protobuf/appearances.proto. The sheet
layout and pixel decoding follow src/client/spriteappearances.cpp. This reader
only uses an installed client catalog. Its methods do not write or download.
"""

from bisect import bisect_right
from colorsys import hsv_to_rgb
from dataclasses import dataclass
from functools import lru_cache
import json
import lzma
from pathlib import Path
from struct import unpack_from

from PIL import Image, ImageChops


APPEARANCE_FIELDS = {1: "object", 2: "outfit", 3: "effect", 4: "missile"}
SHEET_SIDE = 384
PIXEL_BYTES = SHEET_SIDE * SHEET_SIDE * 4
SPRITE_SIZES = (
    (32, 32), (32, 64), (64, 32), (64, 64),
    (32, 96), (32, 128), (32, 192), (32, 384),
    (64, 96), (64, 128), (64, 192), (64, 384),
    (96, 32), (96, 64), (96, 96), (96, 128), (96, 192), (96, 384),
    (128, 32), (128, 64), (128, 96), (128, 128), (128, 192), (128, 384),
    (192, 32), (192, 64), (192, 96), (192, 128), (192, 192), (192, 384),
    (384, 32), (384, 64), (384, 96), (384, 128), (384, 192), (384, 384),
)
OUTFIT_X = {
    "north": 0, "east": 1, "south": 2, "west": 3,
    "northeast": 1, "southeast": 1, "northwest": 3, "southwest": 3,
}
MISSILE_XY = {
    "northwest": (0, 0), "north": (1, 0), "northeast": (2, 0), "west": (0, 1),
    "east": (2, 1), "southwest": (0, 2), "south": (1, 2), "southeast": (2, 2),
}
COLOR_MASKS = ((255, 255, 0), (255, 0, 0), (0, 255, 0), (0, 0, 255))
PALETTE_ROWS = ((.25, 1), (.25, .75), (.5, .75), (.667, .75), (1, 1), (1, .75), (1, .5))
WHITE = (255, 255, 255)


def default_assets_path() -> Path:
    """Find the standard 15.25 install in the sibling client checkout."""
    return Path(__file__).resolve().parents[4] / "tibia-otclient/data/things/1525"


def read_varint(data: memoryview, offset: int) -> tuple[int, int]:
    value = 0
    for shift in range(0, 64, 7):
        if offset == len(data):
            break
        byte = data[offset]
        offset += 1
        value |= (byte & 0x7F) << shift
        if not byte & 0x80 and value < 1 << 64:
            return value, offset
    raise ValueError("Invalid appearance protobuf varint")


def protobuf_fields(data: memoryview):
    """Iterate the scalar and length-delimited fields used in appearances.proto."""
    offset = 0
    while offset < len(data):
        key, offset = read_varint(data, offset)
        field, wire = divmod(key, 8)
        if not field:
            raise ValueError("Invalid appearance protobuf field")
        if wire == 0:
            value, offset = read_varint(data, offset)
            yield field, value
            continue
        if wire == 2:
            length, offset = read_varint(data, offset)
        elif wire in (1, 5):
            length = 8 if wire == 1 else 4
        else:
            raise ValueError(f"Unsupported appearance protobuf wire type {wire}")
        end = offset + length
        if end > len(data):
            raise ValueError("Truncated appearance protobuf field")
        if wire == 2:
            yield field, data[offset:end]
        offset = end


@dataclass(frozen=True)
class Sheet:
    start: int
    end: int
    width: int
    height: int
    filename: str


@dataclass(frozen=True)
class FrameGroup:
    mode: int
    patterns_x: int
    patterns_y: int
    patterns_z: int
    layers: int
    sprite_ids: tuple[int, ...]
    phases: tuple[tuple[int, int], ...]

    @classmethod
    def parse(cls, data: memoryview):
        fields = dict(protobuf_fields(data))
        mode = fields.get(1, 0)
        sizes = [1, 1, 1, 1]
        sprite_ids = []
        phases = []
        for field, value in protobuf_fields(fields.get(3, memoryview(b""))):
            if 1 <= field <= 4:
                sizes[field - 1] = value
            elif field == 5:
                if isinstance(value, int):
                    sprite_ids.append(value)
                else:
                    packed_offset = 0
                    while packed_offset < len(value):
                        sprite, packed_offset = read_varint(value, packed_offset)
                        sprite_ids.append(sprite)
            elif field == 6:
                for animation_field, phase in protobuf_fields(value):
                    if animation_field == 6:
                        timing = dict(protobuf_fields(phase))
                        phases.append((timing.get(1, 0), timing.get(2, 0)))
        return cls(mode, *sizes, tuple(sprite_ids), tuple(phases or [(0, 0)]))


def outfit_color(index: int) -> tuple[int, int, int]:
    """Apply the client's standard outfit palette, from src/client/outfit.cpp."""
    row, hue = divmod(index if 0 <= index < 133 else 0, 19)
    saturation, value = PALETTE_ROWS[row] if hue else (0, 1 - row / 7)
    return tuple(int(channel * 255) for channel in hsv_to_rgb(hue / 18, saturation, value))


def tint_outfit(base: Image.Image, mask: Image.Image, palette: tuple) -> Image.Image:
    """Multiply the base pixels in the palette regions used by the client."""
    colors = dict(zip(COLOR_MASKS, palette))
    result = base.copy()
    source = base.load()
    selectors = mask.load()
    pixels = result.load()
    for y in range(base.height):
        for x in range(base.width):
            red, green, blue, alpha = selectors[x, y]
            color = colors.get((red, green, blue)) if alpha == 255 else None
            if color and color != WHITE:
                origin = source[x, y]
                channels = tuple((channel * factor + 127) // 255 for channel, factor in zip(origin, color))
                pixels[x, y] = (*channels, origin[3])
    return result


class ClientAssets:
    """An installed OTClient asset catalog, indexed without rewriting its files."""

    def __init__(self, root: Path | str):
        self.root = Path(root).resolve()
        catalog = json.loads((self.root / "catalog-content.json").read_text(encoding="utf-8"))
        self.sheets = sorted(
            (self._sheet(row) for row in catalog if row["type"] == "sprite"),
            key=lambda sheet: sheet.start,
        )
        self.sheet_starts = [sheet.start for sheet in self.sheets]
        if any(a.end >= b.start for a, b in zip(self.sheets, self.sheets[1:])):
            raise ValueError("Sprite ranges overlap in the local catalog")
        self.appearances_file = next(row["file"] for row in catalog if row["type"] == "appearances")
        self._appearances = {kind: {} for kind in APPEARANCE_FIELDS.values()}
        data = memoryview(self._asset_path(self.appearances_file).read_bytes())
        for field, appearance in protobuf_fields(data):
            if field in APPEARANCE_FIELDS:
                identifier = next((value for tag, value in protobuf_fields(appearance) if tag == 1), None)
                if identifier is not None:
                    self._appearances[APPEARANCE_FIELDS[field]][identifier] = appearance

    def _asset_path(self, filename: str) -> Path:
        path = Path(filename)
        if path.name != filename or path.drive or filename in {"", ".", ".."}:
            raise ValueError(f"Expected a filename in the OTClient catalog: {filename!r}")
        return self.root / filename

    @staticmethod
    def _sheet(row: dict) -> Sheet:
        layout = int(row["spritetype"])
        width, height = SPRITE_SIZES[layout] if 0 <= layout < len(SPRITE_SIZES) else SPRITE_SIZES[0]
        start = int(row["firstspriteid"])
        capacity = (SHEET_SIDE // width) * (SHEET_SIDE // height)
        end = min(int(row["lastspriteid"]), start + capacity - 1)
        return Sheet(start, end, width, height, row["file"])

    @lru_cache(maxsize=64)
    def _read_sheet(self, filename: str) -> Image.Image:
        chunk = self._asset_path(filename).read_bytes()
        # The 32-byte catalog header precedes LZMA properties and compressed data.
        # Its LZMA length slot is compressed size, so an ALONE decoder is unsuitable.
        if len(chunk) < 45 or b"\x70\x0a\xfa\x80\x24" not in chunk[:32]:
            raise ValueError(f"Unexpected client sprite header: {filename}")
        descriptor, dictionary = unpack_from("<BI", chunk, 32)
        lc, remainder = descriptor % 9, descriptor // 9
        lp, pb = remainder % 5, remainder // 5
        if dictionary > 64 * 1024 * 1024:
            raise ValueError(f"Unexpected sprite dictionary size: {filename}")
        decoder = lzma.LZMADecompressor(
            format=lzma.FORMAT_RAW,
            filters=[{"id": lzma.FILTER_LZMA1, "lc": lc, "lp": lp, "pb": pb, "dict_size": dictionary}],
        )
        bitmap = decoder.decompress(chunk[45:], max_length=PIXEL_BYTES + 4096)
        if not decoder.eof or len(bitmap) < 54 or bitmap[:2] != b"BM":
            raise ValueError(f"Invalid client sprite bitmap: {filename}")
        pixel_offset = unpack_from("<I", bitmap, 10)[0]
        width, height, planes, bits = unpack_from("<iiHH", bitmap, 18)
        if width != SHEET_SIDE or abs(height) != SHEET_SIDE or (planes, bits) != (1, 32):
            raise ValueError(f"Unexpected client sprite dimensions: {filename}")
        pixels = bitmap[pixel_offset:pixel_offset + PIXEL_BYTES]
        if pixel_offset < 54 or len(pixels) != PIXEL_BYTES:
            raise ValueError(f"Truncated client sprite bitmap: {filename}")
        orientation = -1 if height > 0 else 1
        image = Image.frombytes("RGBA", (SHEET_SIDE, SHEET_SIDE), pixels, "raw", "BGRA", 0, orientation)
        red, green, blue, _ = image.split()
        magenta = ImageChops.multiply(
            ImageChops.darker(red, blue).point([0] * 255 + [255]),
            green.point([255] + [0] * 255),
        )
        image.paste((0, 0, 0, 0), (0, 0, SHEET_SIDE, SHEET_SIDE), magenta)
        return image

    def sprite(self, identifier: int) -> Image.Image | None:
        """Return a tile cropped losslessly from its original sprite sheet."""
        index = bisect_right(self.sheet_starts, identifier) - 1
        if identifier == 0 or index < 0 or identifier > self.sheets[index].end:
            return None
        sheet = self.sheets[index]
        row, column = divmod(identifier - sheet.start, SHEET_SIDE // sheet.width)
        x, y = column * sheet.width, row * sheet.height
        try:
            return self._read_sheet(sheet.filename).crop((x, y, x + sheet.width, y + sheet.height))
        except FileNotFoundError:
            return None

    def frames(
        self,
        kind: str,
        identifier: int,
        *,
        direction: str = "south",
        pattern_x: int = 0,
        pattern_y: int = 0,
        pattern_z: int = 0,
        animation: str = "moving",
        colors: tuple[int, int, int, int] | None = None,
        addons: int = 0,
        strict_group: bool = False,
    ) -> list[tuple[Image.Image, int]]:
        """Return native ordered RGBA frames and durations; [] means unavailable.

        Outfits use the selected pose/direction and default to their walking
        group. Effects take the longest declared phase duration as the client's
        effect renderer does. The midpoint is used for a variable outfit phase.
        With strict_group, an absent outfit pose returns [] instead of the
        first available group. Missile travel time depends on the path.
        """
        appearance = self._appearances[kind].get(identifier)
        if appearance is None:
            return []
        groups = [FrameGroup.parse(value) for field, value in protobuf_fields(appearance) if field == 2]
        groups = [group for group in groups if group.sprite_ids]
        if not groups:
            return []
        if kind == "outfit":
            mode = {"idle": 0, "moving": 1}[animation]
            group = next((group for group in groups if group.mode == mode), None)
            if group is None:
                if strict_group:
                    return []
                group = groups[0]
            pattern_x = OUTFIT_X[direction]
        else:
            group = groups[0]
            if kind == "missile":
                pattern_x, pattern_y = MISSILE_XY[direction]
        x = min(max(0, pattern_x), group.patterns_x - 1)
        y = min(max(0, pattern_y), group.patterns_y - 1)
        z = min(max(0, pattern_z), group.patterns_z - 1)
        patterns_y = [y] + [index for index in range(1, group.patterns_y) if index != y and addons & (1 << (index - 1))]
        palette = tuple(outfit_color(index) for index in colors) if colors else None
        images = []
        for phase, (minimum, maximum) in enumerate(group.phases):
            layers = []
            for addon in patterns_y:
                start = (((phase * group.patterns_z + z) * group.patterns_y + addon) * group.patterns_x + x) * group.layers
                end = start + group.layers
                if end > len(group.sprite_ids):
                    return []
                tiles = [self.sprite(identifier) for identifier in group.sprite_ids[start:end]]
                if kind == "outfit":
                    base, mask, *_ = [*tiles, None]
                    if base and mask and palette:
                        base = tint_outfit(base, mask, palette)
                    layers.append(base)
                else:
                    layers.extend(tiles)
            if phase == 0 and not any(layers):
                return []
            duration = maximum if kind == "effect" else (minimum + maximum) // 2
            images.append((layers, duration or 75))
        sprites = [sprite for frame, _ in images for sprite in frame if sprite is not None]
        width = max(sprite.width for sprite in sprites)
        height = max(sprite.height for sprite in sprites)
        result = []
        for layers, duration in images:
            frame = Image.new("RGBA", (width, height))
            for sprite in layers:
                if sprite:
                    frame.alpha_composite(sprite, (width - sprite.width, height - sprite.height))
            result.append((frame, duration))
        return result
