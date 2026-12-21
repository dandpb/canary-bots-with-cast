"""Serve the guide on localhost with read-only previews from the installed client."""

import json
import re
from argparse import ArgumentParser
from functools import lru_cache
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from io import BytesIO
from pathlib import Path
from urllib.parse import unquote, urlsplit

from native_client_assets import ClientAssets, default_assets_path
from package_guide import (
    GUIDE, MAP_LICENSE, NATIVE_MANIFESTS, PUBLIC_PDF, REPOSITORY, WORLD_MAP_FLOORS, client_media, entry,
    vocation_avatars,
)


GUIDE_URL = "/docs/player-guide/"
SPRITE_URL = GUIDE_URL + "item-sprites/"
SPRITE_PATH = re.compile(re.escape(SPRITE_URL) + r"([0-9]{1,5})\.png")
VOCATION_URL = GUIDE_URL + "vocation-sprites/"
VOCATION_PATH = re.compile(re.escape(VOCATION_URL) + r"([a-z]+)\.png")


def handler_for(assets):
    @lru_cache(maxsize=256)
    def preview(kind, appearance_id):
        frames = assets.frames(kind, appearance_id)
        if not frames:
            return None
        image = BytesIO()
        frames[0][0].save(image, format="PNG")
        return image.getvalue()

    catalog = (GUIDE / "assets/item-data.js").read_text(encoding="utf-8")
    entries = json.loads(catalog.removeprefix("window.CanaryItemCatalog = ").rstrip(";\n"))
    item_ids = frozenset(item["id"] for item in entries["items"])
    avatars = vocation_avatars()
    local_manifests = []
    local_media = set()
    for manifest in NATIVE_MANIFESTS:
        if (GUIDE / manifest).is_file():
            local_manifests.append(manifest)
            local_media.update(client_media(manifest))
    floor_urls = {f"/{WORLD_MAP_FLOORS}/floor-{floor:02}.png" for floor in range(16)}

    class GuideHandler(SimpleHTTPRequestHandler):
        def payload(self, content, content_type):
            self.send_response(200)
            self.send_header("Content-Type", content_type)
            self.send_header("Content-Length", str(len(content)))
            self.end_headers()
            return BytesIO(content)

        def send_head(self):
            if self.headers.get("Host") != f"127.0.0.1:{self.server.server_port}":
                self.send_error(403)
                return None
            path = unquote(urlsplit(self.path).path)
            if path == "/":
                self.send_response(302)
                self.send_header("Location", GUIDE_URL + "index.html#itens")
                self.end_headers()
                return None
            if path in {GUIDE_URL, GUIDE_URL + "index.html"}:
                index = entry(local_manifests).replace(
                    '<html lang="pt-BR">',
                    f'<html lang="pt-BR" data-item-sprites="{SPRITE_URL}" data-vocation-sprites="{VOCATION_URL}">',
                    1,
                )
                return self.payload(index.encode(), "text/html; charset=utf-8")
            if match := SPRITE_PATH.fullmatch(path):
                item_id = int(match[1])
                if item_id in item_ids and (image := preview("object", item_id)):
                    return self.payload(image, "image/png")
            if match := VOCATION_PATH.fullmatch(path):
                if (appearance := avatars.get(match[1])) and (image := preview("outfit", appearance)):
                    return self.payload(image, "image/png")
            local_file = self.guide_file(path)
            if local_file:
                self.local_file = local_file
                return super().send_head()
            self.send_error(404)
            return None

        @staticmethod
        def guide_file(path):
            if path in floor_urls or path == "/" + MAP_LICENSE:
                return REPOSITORY / path.lstrip("/")
            if path == GUIDE_URL + PUBLIC_PDF:
                return GUIDE / PUBLIC_PDF
            if path.startswith(GUIDE_URL + "assets/"):
                relative = Path(path.removeprefix(GUIDE_URL))
                candidate = (GUIDE / relative).resolve()
                public_assets = GUIDE / "assets"
                if candidate.is_relative_to(public_assets) and candidate.is_file():
                    parts = candidate.relative_to(public_assets).parts
                    if relative.as_posix() in local_media or (
                        parts[0] != "native" and not candidate.name.startswith(("native-items", "native-monsters", "native-spells"))
                    ):
                        return candidate
            return None

        def translate_path(self, _path):
            return str(self.local_file)

    return GuideHandler


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("--assets", type=Path, default=default_assets_path())
    parser.add_argument("--port", type=int, default=8765)
    args = parser.parse_args()
    assets = ClientAssets(args.assets)
    with ThreadingHTTPServer(("127.0.0.1", args.port), handler_for(assets)) as server:
        print(f"http://127.0.0.1:{server.server_port}{GUIDE_URL}index.html#itens", flush=True)
        try:
            server.serve_forever()
        except KeyboardInterrupt:
            pass


if __name__ == "__main__":
    main()
