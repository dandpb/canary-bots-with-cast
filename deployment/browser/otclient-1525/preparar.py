"""Build the loopback OTClient 15.25 profile from an unmodified WebAssembly build."""

import argparse
import hashlib
import json
import re
import subprocess
import sys
import zipfile
from pathlib import Path
from tempfile import TemporaryDirectory

from perfil import BASE, profile

sys.path.insert(0, str(BASE.parents[1] / "client"))
from pin_client import pin

ZIP_SHA256 = "cf94af1903977cebfe24bea313d37a338e65d3670363751f26ff68dc3fa6fa50"


def digest(path):
    with path.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


def read_build(path):
    names = ["otclient." + ext for ext in ("wasm", "js", "data", "html")]
    if path.is_dir():
        return {name: (path / name).read_bytes() for name in names}
    if digest(path) != ZIP_SHA256:
        raise ValueError(
            "Unexpected CI archive SHA-256. Use the pinned ZIP or build from source."
        )
    with zipfile.ZipFile(path) as archive:
        return {name: archive.read("build-emscripten-web/" + name) for name in names}


def graphics(assets):
    catalog = assets / "catalog-content.json"
    entries = json.loads(catalog.read_bytes())
    if not {"appearances", "sprite"} <= {item["type"] for item in entries}:
        raise ValueError("Missing 15.25 appearances or sprites")
    names = {item["file"] for item in entries}
    for name in names:
        if (
            not re.fullmatch(r"[a-zA-Z0-9_.-]+", name)
            or name in (".", "..")
            or not (assets / name).is_file()
        ):
            raise ValueError(f"Invalid or missing catalog entry: {name}")
    names.update(name + ".lzma" for name in [*names, catalog.name])
    names.update([catalog.name, "assets.json.sha256"])
    return sorted(
        p
        for p in assets.iterdir()
        if (
            p.name in names
            or re.fullmatch(
                r"(?:satellite|minimap|subarea)-[0-9-]+[a-f0-9]{64}\.bmp\.lzma", p.name
            )
        )
        and p.is_file()
        and p.suffix in (".dat", ".lzma", ".json", ".jpg", ".sha256")
    )


def once(s, a, b):
    if s.count(a) != 1:
        raise ValueError(a)
    return s.replace(a, b)


def patch(name, data, login, port, public_key, fingerprint, out):
    if name == "/modules/gamelib/game.lua":
        source = out / "game.lua"
        source.write_bytes(data)
        return pin(source, public_key, login, fingerprint).encode()
    if name == "/modules/game_things/things.lua":
        return once(
            data.decode(),
            "if g_sounds then",
            'if g_sounds and g_settings.getBoolean("enableAudio") then',
        ).encode()
    if name == "/init.lua":
        s = once(data.decode(), "enabled = true,", "enabled = false,")
        s = (
            s[: s.index("Servers_init = {}")]
            + f"""Servers_init = {{ ["{login}"] = {{port = {port}, protocol = 1525, httpLogin = true, useAuthenticator = false}} }}
Services.status = nil
Services.createAccount = nil
WEB_CAST = false
"""
            + s[s.index("g_app.setName(") :]
        )
        s = once(
            s,
            "g_modules.ensureModuleLoaded('corelib')",
            f"""g_modules.ensureModuleLoaded('corelib')
g_settings.set('locale','en')
g_settings.set('client-version',1525)
g_settings.set('host','{login}')
g_settings.set('port',{port})
g_settings.set('httpLogin',true)
g_settings.set('backgroundFrameRate',60)
g_settings.set('enableAudio',false)
g_settings.set('soundMaster',0)
g_settings.setDefault('showFps',true)
g_settings.setDefault('enableLights',false)
if WEB_CAST then
    g_settings.set('last-used-character','Grizzle Alyronia')
    g_settings.set('last-used-world','Canary bots with cast - WSL')
end""",
        )
        if s.index("g_settings.set(") < s.index(
            "g_modules.ensureModuleLoaded('corelib')"
        ):
            raise ValueError("corelib")
        return (s + "\n" + (BASE / "preferencias.lua").read_text("utf8")).encode()
    if name == "/modules/client_entergame/entergame.lua":
        s = once(
            data.decode(),
            "function EnterGame.firstShow()\n    EnterGame.show()",
            """function EnterGame.firstShow()
    EnterGame.show()
    EnterGame.clearAccountFields()
    for _, id in ipairs({'rememberEmailBox','autoLoginBox','stayLoggedBox'}) do
        local box = enterGame:getChildById(id)
        box:setChecked(false)
        box:setEnabled(false)
        box:hide()
    end
    enterGame:setText('Canary 15.25')
    enterGame:getChildById('emailLabel'):setText('Email:')
    if WEB_CAST then
        enterGame:getChildById('accountNameTextEdit'):setText('@cast')
        scheduleEvent(function() EnterGame.doLogin() end, 500)
    else
        EnterGame.hide()
        local reply = json.decode(g_resources.readFileContents('/entrada.json'))
        print('Canary session loaded')
        G.host = enterGame:getChildById('serverHostTextEdit'):getText()
        G.port = tonumber(enterGame:getChildById('serverPortTextEdit'):getText())
        G.clientVersion = 1525
        G.requestId = 1
        G.account = json.decode(reply.session).sessionkey:match('^[^%c]+')
        G.password = ''
        G.stayLogged = false
        g_game.chooseRsa(G.host)
        EnterGame.loginSuccess(G.requestId,reply.session,reply.worlds,reply.characters)
        return
    end""",
        )
        s = once(
            s,
            "    onError(nil, msg, result)",
            """    if msg:find('two%-factor') or msg:find('Two%-factor') then result = 6 end
    onError(nil, msg, result)""",
        )
        return s.encode()
    return data


def prepare(args, out):
    qa = args.piloto
    port, game, _, target = profile(qa)
    # The 15.25 release client requests port 443 for the default game port.
    requested = game if qa else 443
    login = f"http://127.0.0.1:{port}/login.php"
    inicio = (BASE / "inicio.html").read_text("utf8")
    if not all(
        label in inicio
        for label in (
            ">Play<",
            ">Watch<",
            ">Log in<",
            "observarMapa",
            "Disconnected from the game server.",
        )
    ):
        raise ValueError("inicio.html")
    build = read_build(args.build)
    js = build["otclient.js"].decode()
    raw = build["otclient.data"]
    (out / "otclient.wasm").write_bytes(build["otclient.wasm"])
    files = []

    def add(name, data):
        start = dest.tell()
        dest.write(data)
        files.append(
            "{filename:"
            + json.dumps(name)
            + ",start:"
            + str(start)
            + ",end:"
            + str(dest.tell())
            + "}"
        )

    meta = re.search(
        r'files:\[(\{filename:.*?)\],remote_package_size:(\d+),package_uuid:"sha256-([a-f0-9]+)"',
        js,
    )
    if (
        not meta
        or int(meta[2]) != len(raw)
        or hashlib.sha256(raw).hexdigest() != meta[3]
    ):
        raise ValueError("Inconsistent Emscripten package")
    entries = re.findall(
        r'\{filename:"([^"]+)",start:(\d+(?:e\d+)?),end:(\d+(?:e\d+)?)\}', meta[1]
    )
    entries = [(n, int(float(a)), int(float(b))) for n, a, b in entries]
    required = {
        "/init.lua",
        "/modules/gamelib/game.lua",
        "/modules/client_entergame/entergame.lua",
        "/modules/game_things/things.lua",
    }
    if not required <= {n for n, _, _ in entries}:
        raise ValueError("Unexpected client build")
    offset = 0
    for name, a, b in entries:
        if a != offset or b < a or b > len(raw):
            raise ValueError(name)
        offset = b
    if len(entries) != meta[1].count("filename:") or int(entries[-1][-1]) != len(raw):
        raise ValueError("empacotamento")
    options = next(
        raw[a:b].decode()
        for n, a, b in entries
        if n == "/modules/client_options/data_options.lua"
    )
    keys = sorted(
        set(re.findall(r"^    (\w+)\s+=", options, re.MULTILINE))
        - {
            "enableAudio",
            "soundMaster",
            "backgroundFrameRate",
            "fullscreen",
            "openMaximized",
        }
    )
    if {"password", "account", "token", "sessionkey", "email", "autologin"} & set(keys):
        raise ValueError("Sensitive client option")
    if not {"showFps", "enableLights", "showLeftPanel", "actionBarShowBottom1"} <= set(
        keys
    ):
        raise ValueError("client options")
    prefs = once(
        (BASE / "preferencias.js").read_text("utf8"),
        "__CLIENT_OPTIONS__",
        json.dumps(keys),
    )
    inicio = once(inicio, "/* WEB_PREFERENCES */", prefs)
    assets = graphics(args.assets)
    with (out / "otclient.data").open("wb") as dest:
        for n, a, b in entries:
            add(
                n,
                patch(n, raw[a:b], login, port, args.public_key, args.fingerprint, out),
            )
        add(
            "/config.ini",
            b"[graphics]\nmaxAtlasSize = 4096\nmapAtlasSize = 4096\nforegroundAtlasSize = 2048\n",
        )
        for p in assets:
            add("/data/things/1525/" + p.name, p.read_bytes())
        size = dest.tell()
    with (out / "otclient.data").open("rb") as f:
        digest = hashlib.file_digest(f, "sha256").hexdigest()
    js = (
        js[: meta.start()]
        + "files:["
        + ",".join(files)
        + "],remote_package_size:"
        + str(size)
        + ',package_uuid:"sha256-'
        + digest
        + '"'
        + js[meta.end() :]
    )
    js = once(
        js,
        'Module["FS_createPath"]("/data","things",true,true);',
        'Module["FS_createPath"]("/data","things",true,true);Module["FS_createPath"]("/data/things","1525",true,true);',
    )
    js = once(
        js,
        "var socket=protocols?new WebSocket(url,",
        f'if(url!=="wss://127.0.0.1:{requested}")return -1;url="ws://127.0.0.1:{port}/world";var socket=protocols?new WebSocket(url,',
    )
    js = once(
        js,
        'socket.binaryType="arraybuffer";var socketId=webSockets.allocate(socket);',
        'observarMapa(socket);socket.binaryType="arraybuffer";var socketId=webSockets.allocate(socket);',
    )
    if qa:
        inicio = inicio.replace("Welcome to Canary", "Canary test server")
    (out / "otclient.js").write_text(js, "utf8")
    html = (
        build["otclient.html"]
        .decode()
        .replace(">Loading<", ">Canary • OTClient 15.25<")
        .replace("<head>", '<head><link rel=icon href="data:,">')
        .replace("lang=en-us", "lang=en-US")
    )
    html = once(html, "<button id=start onclick=startGame()>Start</button>", inicio)
    html = once(
        html,
        html[html.index("preRun:[") : html.index("postRun:")],
        'preRun:[function(){if(!FS.analyzePath("/user").exists)FS.mkdir("/user")}],',
    )
    html = once(
        html,
        ",console.log(e)},printErr:",
        """;if(String(e).includes('Canary session loaded')&&FS.analyzePath('/entrada.json').exists)FS.unlink('/entrada.json');
if(String(e).endsWith('canary-web-preferences-saved')){preferences.ready();preferences.store();return}
console.log(e)},printErr:""",
    )
    if "IDBFS" in html:
        raise ValueError("Perfil persistente indevido")
    for block in re.findall(r"<script>(.*?)</script>", html, re.DOTALL):
        subprocess.run(["node", "--check"], input=block.encode("utf8"), check=True)
    (out / "otclient.html").write_text(html, "utf8")
    if (
        "lang=en-US" not in html
        or b"g_settings.set('locale','en')" not in (out / "otclient.data").read_bytes()
    ):
        raise ValueError("English locale missing")
    for filename in build:
        (out / filename).replace(target / filename)
    print(len(files), size, digest)


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument(
        "--build",
        type=Path,
        required=True,
        help="Pinned CI ZIP or trusted build-emscripten-web directory",
    )
    cli.add_argument("--assets", type=Path, required=True, help="data/things/1525")
    cli.add_argument("--public-key", type=Path, required=True)
    cli.add_argument(
        "--fingerprint",
        required=True,
        help="Trusted SHA-256 of DER SubjectPublicKeyInfo",
    )
    cli.add_argument("--piloto", action="store_true")
    args = cli.parse_args()
    target = profile(args.piloto)[3]
    target.mkdir(parents=True, exist_ok=True)
    with TemporaryDirectory(dir=target) as temp:
        prepare(args, Path(temp))


if __name__ == "__main__":
    main()
