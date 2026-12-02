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
from package_guide import GUIDE, MAP_LICENSE, PUBLIC_PDF, REPOSITORY, WORLD_MAP_FLOORS


GUIDE_URL = "/docs/player-guide/"
SPRITE_URL = GUIDE_URL + "item-sprites/"
SPRITE_READY = SPRITE_URL + "ready"
HOSTED_GUIDE = "https://guia-canary.dandpb.chatgpt.site"
SPRITE_PATH = re.compile(re.escape(SPRITE_URL) + r"([0-9]{1,5})\.png")


def handler_for(assets):
    @lru_cache(maxsize=256)
    def preview(item_id):
        frames = assets.frames("object", item_id)
        if not frames:
            return None
        image = BytesIO()
        frames[0][0].save(image, format="PNG")
        return image.getvalue()

    index = (GUIDE / "index.html").read_text(encoding="utf-8")
    index = index.replace(
        '<html lang="pt-BR">', f'<html lang="pt-BR" data-item-sprites="{SPRITE_URL}">',
        1,
    ).encode()
    catalog = (GUIDE / "assets/item-data.js").read_text(encoding="utf-8")
    entries = json.loads(catalog.removeprefix("window.CanaryItemCatalog = ").rstrip(";\n"))
    item_ids = frozenset(item["id"] for item in entries["items"])
    floor_urls = {f"/{WORLD_MAP_FLOORS}/floor-{floor:02}.png" for floor in range(16)}

    class GuideHandler(SimpleHTTPRequestHandler):
        def local_host(self):
            return self.headers.get("Host") == f"127.0.0.1:{self.server.server_port}"

        def allow_hosted_guide(self):
            self.send_header("Access-Control-Allow-Origin", HOSTED_GUIDE)
            self.send_header("Vary", "Origin")

        def do_OPTIONS(self):
            path = urlsplit(self.path).path
            if (not self.local_host() or self.headers.get("Origin") != HOSTED_GUIDE
                    or (path != SPRITE_READY and not SPRITE_PATH.fullmatch(path))
                    or self.headers.get("Access-Control-Request-Method") != "GET"):
                self.send_error(403)
                return
            self.send_response(204)
            self.allow_hosted_guide()
            self.send_header("Access-Control-Allow-Methods", "GET")
            if self.headers.get("Access-Control-Request-Private-Network") == "true":
                self.send_header("Access-Control-Allow-Private-Network", "true")
            self.end_headers()

        def payload(self, content, content_type):
            self.send_response(200)
            self.send_header("Content-Type", content_type)
            self.send_header("Content-Length", str(len(content)))
            self.end_headers()
            return BytesIO(content)

        def send_head(self):
            if not self.local_host():
                self.send_error(403)
                return None
            path = unquote(urlsplit(self.path).path)
            is_sprite = SPRITE_PATH.fullmatch(path)
            origin = self.headers.get("Origin")
            if path == SPRITE_READY or is_sprite:
                if origin and origin not in {HOSTED_GUIDE, f"http://127.0.0.1:{self.server.server_port}"}:
                    self.send_error(403)
                    return None
                if not origin and self.headers.get("Sec-Fetch-Site") == "cross-site":
                    self.send_error(403)
                    return None
                if path == SPRITE_READY:
                    self.send_response(204)
                    if origin == HOSTED_GUIDE:
                        self.allow_hosted_guide()
                    self.end_headers()
                    return None
            if path == "/":
                self.send_response(302)
                self.send_header("Location", GUIDE_URL + "index.html#itens")
                self.end_headers()
                return None
            if path in {GUIDE_URL, GUIDE_URL + "index.html"}:
                return self.payload(index, "text/html; charset=utf-8")
            if is_sprite:
                item_id = int(is_sprite[1])
                if item_id in item_ids and (image := preview(item_id)):
                    self.send_response(200)
                    self.send_header("Content-Type", "image/png")
                    self.send_header("Content-Length", str(len(image)))
                    self.allow_hosted_guide()
                    self.end_headers()
                    return BytesIO(image)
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
                    if parts[0] != "native" and not candidate.name.startswith(("native-monsters", "native-spells")):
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
