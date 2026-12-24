"""Local HTTP and TCP fixtures only. Never connect a test to the live game."""

import asyncio
import tempfile
import unittest
from pathlib import Path

from aiohttp import web
from aiohttp.test_utils import TestClient, TestServer
from perfil import Profile, profile
from preparar import graphics, once, read_build
from servidor import create_app, login_fields


class Packaging(unittest.TestCase):
    def test_unexpected_inputs(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            catalog = root / "catalog-content.json"
            catalog.write_text(
                '[{"type":"appearances","file":"missing.dat"},{"type":"sprite","file":"missing.lzma"}]'
            )
            with self.assertRaisesRegex(ValueError, "catalog entry"):
                graphics(root)
            with self.assertRaisesRegex(ValueError, "SHA-256"):
                read_build(catalog)
        for source in ["", "marker marker"]:
            with self.assertRaises(ValueError):
                once(source, "marker", "changed")

    def test_profiles(self):
        self.assertNotEqual(profile(True).folder, profile(False).folder)
        self.assertFalse(set(profile(True)[:3]) & set(profile(False)[:3]))
        body = {"type": "login", "email": "test@example.invalid", "password": "dummy"}
        with self.assertRaises(web.HTTPForbidden):
            login_fields(body, True)
        login_fields(dict(body, email="pilot@example.invalid"), True)
        for fields in [
            {"password": ""},
            {"email": "@other"},
            {"email": "@cast"},
            {"token": "a\nb"},
        ]:
            with self.assertRaises(web.HTTPForbidden):
                login_fields({**body, **fields}, False)


class Relay(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        folder = Path(self.temp.name)
        (folder / "otclient.html").write_text("home")
        (folder / "secret.txt").write_text("internal")
        self.received = []

        async def echo(reader, writer):
            try:
                writer.write(await reader.read(64))
                await writer.drain()
            finally:
                writer.close()
                await writer.wait_closed()

        tcp = await asyncio.start_server(echo, "127.0.0.1", 0)
        self.addAsyncCleanup(tcp.wait_closed)
        self.addCleanup(tcp.close)
        port = tcp.sockets[0].getsockname()[1]
        self.world = {
            "externaladdressprotected": "127.0.0.1",
            "externalportprotected": port,
        }

        async def login(request):
            self.received.append(await request.json())
            return web.json_response({"playdata": {"worlds": [self.world]}})

        backend = web.Application()
        backend.router.add_post("/login.php", login)
        server = TestServer(backend)
        await server.start_server()
        self.addAsyncCleanup(server.close)
        config = Profile(18725, port, server.port, folder)
        self.client = TestClient(TestServer(create_app(config)))
        await self.client.start_server()
        self.addAsyncCleanup(self.client.close)
        self.headers = {"Host": "127.0.0.1:18725", "Origin": "http://127.0.0.1:18725"}

    async def test_origin_and_files(self):
        for path, overrides in [
            ("/world", {"Origin": "https://example.invalid"}),
            ("/", {"Host": "example.invalid"}),
            ("/", {"Sec-Fetch-Site": "cross-site"}),
        ]:
            response = await self.client.get(path, headers=self.headers | overrides)
            self.assertEqual(response.status, 403)
        response = await self.client.get("/secret.txt", headers=self.headers)
        self.assertEqual(response.status, 404)
        response = await self.client.get("/", headers=self.headers)
        self.assertEqual(await response.text(), "home")
        self.assertEqual(
            response.headers["Cross-Origin-Embedder-Policy"], "require-corp"
        )
        self.assertEqual(response.headers["Cross-Origin-Opener-Policy"], "same-origin")

    async def test_login_and_cast(self):
        async def post(**payload):
            return await self.client.post(
                "/login.php", json={"type": "login", **payload}, headers=self.headers
            )

        response = await post(email="@cast", password="", extra=True)
        self.assertEqual(response.headers["Cache-Control"], "no-store")
        self.assertIn("playdata", await response.json())
        self.assertEqual(
            self.received,
            [
                {
                    "type": "login",
                    "email": "@cast",
                    "password": "",
                    "stayloggedin": False,
                }
            ],
        )
        response = await post(
            email="test@example.invalid",
            password="dummy",
            token="123456",
            stayloggedin=True,
        )
        self.assertIn("playdata", await response.json())
        self.assertFalse(self.received[-1]["stayloggedin"])
        self.assertEqual(self.received[-1]["token"], "123456")
        self.world["externaladdressprotected"] = "example.invalid"
        response = await post(email="@cast", password="")
        self.assertNotIn("playdata", await response.json())

    async def test_world(self):
        async with self.client.ws_connect(
            "/world", headers=self.headers, protocols=["binary"]
        ) as ws:
            await ws.send_bytes(b"test")
            self.assertEqual(await asyncio.wait_for(ws.receive_bytes(), 2), b"test")
