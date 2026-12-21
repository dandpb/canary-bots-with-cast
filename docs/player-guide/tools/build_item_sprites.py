"""Pack the installed client's item and vocation sprites into sheets for the guide."""

from argparse import ArgumentParser
import hashlib
import json
from pathlib import Path

from PIL import Image, ImageChops

from native_client_assets import ClientAssets, default_assets_path
from package_guide import GUIDE, vocation_avatars


SHEET_DIRECTORY = Path("assets/native/items")
MANIFEST = Path("assets/native-items.js")
GUTTER = 1
# One side holds 16 small sprites or 8 large ones, with a gutter between neighbors.
SHEET_SIDE = 16 * (32 + GUTTER) - GUTTER


def clean(frame: Image.Image) -> Image.Image:
    """Copy a frame without color under its transparent pixels, so sheets compress fully."""
    image = frame.copy()
    image.paste((0, 0, 0, 0), (0, 0, *image.size), ImageChops.invert(image.getchannel("A")))
    return image


class Shelf:
    """Rows of one sprite height on square sheets."""

    def __init__(self, side: int, height: int):
        self.side, self.height, self.sheets = side, height, []
        self.start_sheet()

    def start_sheet(self) -> None:
        self.image = Image.new("RGBA", (self.side, self.side))
        self.x = self.y = 0

    def place(self, frame: Image.Image) -> list[int]:
        width = frame.width
        if self.x + width > self.side:
            self.x, self.y = 0, self.y + self.height + GUTTER
        if self.y + self.height > self.side:
            self.sheets.append(self.image)
            self.start_sheet()
        self.image.paste(frame, (self.x, self.y))
        rect = [len(self.sheets), self.x, self.y, width, self.height]
        self.x += width + GUTTER
        return rect

    def finish(self) -> list[Image.Image]:
        self.sheets.append(self.image)
        return self.sheets


class Packer:
    """Shelf-pack frames in catalog order. Each sprite height fills its own shelf, so rows stay dense."""

    def __init__(self, side: int):
        self.side = side
        self.shelves: dict[int, Shelf] = {}

    def place(self, frame: Image.Image) -> list[int]:
        if max(frame.size) > self.side:
            raise ValueError(f"Sprite {frame.size} does not fit a {self.side} px sheet")
        shelf = self.shelves.setdefault(frame.height, Shelf(self.side, frame.height))
        return [frame.height, *shelf.place(frame)]

    def finish(self) -> tuple[list[Image.Image], dict[int, int]]:
        """Concatenate the shelves and report where the sheets of each height begin."""
        sheets, offsets = [], {}
        for height, shelf in self.shelves.items():
            offsets[height] = len(sheets)
            sheets.extend(shelf.finish())
        return sheets, offsets


def catalog_items() -> list[dict]:
    catalog = (GUIDE / "assets/item-data.js").read_text(encoding="utf-8")
    return json.loads(catalog.removeprefix("window.CanaryItemCatalog = ").rstrip(";\n"))["items"]


def build(assets: ClientAssets) -> dict:
    """Map every catalog entry with a client appearance to its first frame on a sheet."""
    packer = Packer(SHEET_SIDE)
    rects: dict[tuple[tuple[int, int], bytes], list[int]] = {}
    catalog = {"sheets": [], "vocations": {}, "items": {}, "unique": 0}

    def rect_of(frame: Image.Image) -> list[int]:
        image = clean(frame)
        digest = (image.size, hashlib.sha256(image.tobytes()).digest())
        if digest not in rects:
            rects[digest] = packer.place(image)
        return rects[digest]

    for name, look in vocation_avatars().items():
        if frames := assets.frames("outfit", look):
            catalog["vocations"][name] = rect_of(frames[0][0])
    for item in catalog_items():
        if frames := assets.frames("object", item["id"]):
            catalog["items"][str(item["id"])] = rect_of(frames[0][0])
    sheets, offsets = packer.finish()
    # The catalog shares these lists, so renumbering them in place reaches every entry.
    for rect in rects.values():
        height, sheet, x, y, width, _ = rect
        rect[:] = [offsets[height] + sheet, x, y, width, height]
    catalog["sheets"] = write_sheets(sheets)
    catalog["unique"] = len(rects)
    return catalog


def write_sheets(sheets: list[Image.Image]) -> list[str]:
    directory = GUIDE / SHEET_DIRECTORY
    directory.mkdir(parents=True, exist_ok=True)
    for stale in directory.glob("sheet-*.png"):
        stale.unlink()
    names = [f"sheet-{number:03}.png" for number in range(1, len(sheets) + 1)]
    for sheet, name in zip(sheets, names):
        sheet.save(directory / name, optimize=True)
    return [(SHEET_DIRECTORY / name).as_posix() for name in names]


def write_manifest(catalog: dict) -> None:
    entries = [f'    "{identifier}":{json.dumps(rect)}' for identifier, rect in catalog["items"].items()]
    (GUIDE / MANIFEST).write_text(
        "// Gerado por tools/build_item_sprites.py com os assets originais do OTClient 15.25.\n"
        "window.canaryGuideNativeItems = {\n"
        f'  "sheets": {json.dumps(catalog["sheets"])},\n'
        f'  "vocations": {json.dumps(catalog["vocations"])},\n'
        '  "items": {\n' + ",\n".join(entries) + "\n  }\n};\n",
        encoding="utf-8",
        newline="\n",
    )


def main() -> None:
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("--assets", type=Path, default=default_assets_path())
    args = parser.parse_args()
    items = catalog_items()
    catalog = build(ClientAssets(args.assets))
    write_manifest(catalog)
    size = sum((GUIDE / sheet).stat().st_size for sheet in catalog["sheets"])
    print(
        f"{len(catalog['items'])}/{len(items)} item sprites ({catalog['unique']} distinct frames) "
        f"and {len(catalog['vocations'])} vocation avatars in {len(catalog['sheets'])} sheets, "
        f"{size / 1048576:.1f} MiB"
    )


if __name__ == "__main__":
    main()
