"""Serve one local client and relay only its configured Canary endpoints."""

import argparse
import asyncio
import webbrowser

from aiohttp import ClientError, ClientSession, ClientTimeout, WSMsgType, web
from perfil import Profile, profile

CONFIG = web.AppKey("config", Profile)
STATIC = ("otclient.html", "otclient.js", "otclient.data", "otclient.wasm")


@web.middleware
async def local(req, handler):
    host = f"127.0.0.1:{req.app[CONFIG].port}"
    if req.headers.get("Host") != host or req.headers.get(
        "Sec-Fetch-Site", "none"
    ) not in ("same-origin", "none"):
        raise web.HTTPForbidden()
    if (
        req.path in ("/login.php", "/world")
        and req.headers.get("Origin") != "http://" + host
    ):
        raise web.HTTPForbidden()
    return await handler(req)


async def static(req):
    name = req.path[1:] or "otclient.html"
    if name not in STATIC:
        raise web.HTTPNotFound()
    config = req.app[CONFIG]
    return web.FileResponse(
        config.folder / name,
        headers={
            "Cross-Origin-Embedder-Policy": "require-corp",
            "Cross-Origin-Opener-Policy": "same-origin",
            "Cross-Origin-Resource-Policy": "same-origin",
            "Cache-Control": "no-cache",
            "Content-Security-Policy": f"connect-src 'self' ws://127.0.0.1:{config.port}; frame-ancestors 'none'; object-src 'none'; base-uri 'none'; form-action 'none'",
        },
    )


def login_fields(body, pilot):
    if not isinstance(body, dict) or body.get("type") != "login":
        raise web.HTTPForbidden()
    email, password, token = (
        body.get("email"),
        body.get("password"),
        body.get("token", ""),
    )
    if not all(
        isinstance(s, str) and not any(c in s for c in ("\r", "\n", "\x00"))
        for s in (email, password, token)
    ):
        raise web.HTTPForbidden()
    email = email.strip()
    cast = email == "@cast"
    if (
        not email
        or (cast and (password or token))
        or (not cast and (email.startswith("@") or not password))
    ):
        raise web.HTTPForbidden()
    if pilot and not cast and email != "pilot@example.invalid":
        raise web.HTTPForbidden()
    data = {
        "type": "login",
        "email": email,
        "password": password,
        "stayloggedin": False,
    }
    if token:
        data["token"] = token
    return data


async def login(req):
    if req.content_type != "application/json":
        raise web.HTTPUnsupportedMediaType()
    try:
        body = await req.json()
        config = req.app[CONFIG]
        data = login_fields(body, config == profile(True))
    except (ValueError, UnicodeError):
        raise web.HTTPBadRequest() from None
    try:
        async with (
            ClientSession(timeout=ClientTimeout(total=10)) as client,
            client.post(
                f"http://127.0.0.1:{config.web}/login.php",
                json=data,
                allow_redirects=False,
            ) as res,
        ):
            if res.status != 200:
                raise ValueError()
            answer = await res.json(content_type=None)
            if not isinstance(answer, dict):
                raise TypeError()
            if "playdata" in answer:
                for w in answer["playdata"]["worlds"]:
                    if (
                        w["externaladdressprotected"] != "127.0.0.1"
                        or int(w["externalportprotected"]) != config.game
                    ):
                        raise ValueError()
    except (ClientError, TimeoutError, ValueError, KeyError, TypeError):
        answer = {
            "errorCode": 1,
            "errorMessage": "Canary is unavailable. Check your local server.",
        }
    return web.json_response(
        answer, headers={"Cache-Control": "no-store", "Pragma": "no-cache"}
    )


async def world(req):
    ws = web.WebSocketResponse(
        protocols=("binary",), max_msg_size=131072, compress=False
    )
    if not ws.can_prepare(req).ok:
        raise web.HTTPBadRequest()
    try:
        reader, w = await asyncio.wait_for(
            asyncio.open_connection("127.0.0.1", req.app[CONFIG].game), timeout=10
        )
    except OSError:
        raise web.HTTPBadGateway() from None

    async def upstream():
        async for msg in ws:
            if msg.type != WSMsgType.BINARY:
                break

            w.write(msg.data)
            await w.drain()

    async def downstream():
        while data := await reader.read(65536):
            await ws.send_bytes(data)

    tasks = []
    try:
        await ws.prepare(req)
        tasks = [asyncio.create_task(f()) for f in (upstream, downstream)]
        await asyncio.wait(tasks, return_when=asyncio.FIRST_COMPLETED)
    finally:
        for task in tasks:
            task.cancel()
        await asyncio.gather(*tasks, return_exceptions=True)
        w.close()
        try:
            await w.wait_closed()
        except OSError:
            pass
        if ws.prepared:
            await ws.close()
    return ws


def create_app(config):
    app = web.Application(middlewares=[local], client_max_size=4096)
    app[CONFIG] = config
    app.router.add_post("/login.php", login)
    app.router.add_get("/world", world)
    app.router.add_get("/{name:.*}", static)
    return app


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--piloto", action="store_true")
    cli.add_argument("--abrir", action="store_true")
    args = cli.parse_args()
    config = profile(args.piloto)
    if not all((config.folder / name).is_file() for name in STATIC):
        cli.error("Run preparar.py for this profile first. See README.md.")

    def ready(_message):
        url = f"http://127.0.0.1:{config.port}/"
        print(f"Local Canary server at {url}")
        print("Keep this window open while playing. Press Ctrl+C to stop the server.")
        if args.abrir:
            webbrowser.open(url)

    web.run_app(
        create_app(config),
        host="127.0.0.1",
        port=config.port,
        access_log=None,
        print=ready,
    )


if __name__ == "__main__":
    main()
