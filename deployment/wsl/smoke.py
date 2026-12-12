"""Check the deployed HTTP login/cast contract and native game endpoints."""

import argparse
import json
import re
import socket
import time
import urllib.request
import xml.etree.ElementTree as ET
from urllib.parse import urljoin, urlsplit

PRODUCTION = (8080, 7171, 7172, 7173)


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args, **kwargs):
        return None


def ports(argv):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--pilot-ports",
        nargs=4,
        type=int,
        metavar=("WEB", "LOGIN", "GAME", "STATUS"),
        help="Use four distinct loopback ports outside the running installation.",
    )
    chosen = parser.parse_args(argv).pilot_ports
    if chosen is None:
        return PRODUCTION
    if (
        len(set(chosen)) != 4
        or set(chosen).intersection({*PRODUCTION, 4000, 4318, 8091, 8092})
        or not all(1024 <= port <= 65535 for port in chosen)
    ):
        parser.error(
            "pilot ports must be distinct, unprivileged and isolated from production"
        )
    return tuple(chosen)


def check_map(opener, origin):
    map_url = origin + "/index.php/worldmap"
    with opener.open(map_url, timeout=15) as response:
        page = response.read().decode()
    if "Server Offline" in page:
        raise RuntimeError("World Map reports an offline game")
    config = json.loads(
        re.search(r"window\.WORLDMAP_CFG\s*=\s*(\{.*?\});", page).group(1)
    )
    data_url = urljoin(map_url, config["dataUrl"])
    if urlsplit(data_url)[:2] != urlsplit(map_url)[:2]:
        raise RuntimeError("World Map crosses origins")
    with opener.open(data_url, timeout=15) as response:
        markers = json.load(response).get("markers")
    if not markers:
        raise RuntimeError("World Map has no character positions")
    print(f"PASS World Map online and same-origin: {origin}, {len(markers)} positions")


def check_viewers(opener, base, pilot_port=None):
    for descriptor in ("@cast", "@livestream"):
        if descriptor == "@livestream":
            time.sleep(1)
        request = urllib.request.Request(
            base + "/login.php",
            data=json.dumps(
                {"type": "login", "accountname": descriptor, "password": ""}
            ).encode(),
            headers={"Content-Type": "application/json"},
        )
        with opener.open(request, timeout=15) as response:
            payload = json.load(response)
        if "errorCode" in payload or "errorMessage" in payload:
            raise RuntimeError(f"{descriptor} login failed")
        if payload["session"]["sessionkey"] != descriptor + "\n":
            raise RuntimeError(f"{descriptor} session mismatch")
        characters = payload["playdata"]["characters"]
        if not isinstance(characters, list) or not characters:
            raise RuntimeError(f"{descriptor} has no broadcasting characters yet")
        if pilot_port is not None:
            worlds = payload["playdata"]["worlds"]
            if len(worlds) != 1 or any(
                worlds[0]["externaladdress" + suffix] not in ("127.0.0.1", "localhost")
                or int(worlds[0]["externalport" + suffix]) != pilot_port
                for suffix in ("", "protected", "unprotected")
            ):
                raise RuntimeError(f"{descriptor} advertises a world outside the pilot")
        print(f"PASS {descriptor} login: {len(characters)} characters")


def main(argv=None):
    selected = ports(argv)
    if selected == PRODUCTION:
        return check_contract(*selected)
    import qa_tsqp

    with qa_tsqp.exclusive():
        return check_contract(*selected, pilot_probe=qa_tsqp.probe)


def check_contract(web, login, game, status_port, *, pilot_probe=None):
    base = f"http://127.0.0.1:{web}"
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}), NoRedirect())
    with opener.open(base, timeout=15) as response:
        if response.status != 200:
            raise RuntimeError("Website unavailable")
    print("PASS website HTTP 200")
    for origin in (base, f"http://localhost:{web}"):
        check_map(opener, origin)
    check_viewers(opener, base, game if game != PRODUCTION[2] else None)
    for port in (login, game, status_port):
        time.sleep(1)
        if port == status_port and pilot_probe is not None:
            sample = pilot_probe(status_port)
            if sample["error"]:
                raise RuntimeError("Pilot status failed " + json.dumps(sample))
            print(f"PASS TCP {port}")
            print(
                "PASS native status:", sample["protocol"], "players:", sample["online"]
            )
            return
        with socket.create_connection(("127.0.0.1", port), timeout=10) as connection:
            if port == game and not connection.recv(1024):
                raise RuntimeError("Game protocol did not send its challenge")
            if port == status_port:
                connection.sendall(b"\x06\x00\xff\xffinfo")
                chunks = []
                while chunk := connection.recv(65536):
                    chunks.append(chunk)
        print(f"PASS TCP {port}")
    status = ET.fromstring(b"".join(chunks))
    if status.tag != "tsqp":
        raise RuntimeError("Unexpected native status")
    print(
        "PASS native status:",
        status.find("serverinfo").attrib["client"],
        "players:",
        status.find("players").attrib["online"],
    )


if __name__ == "__main__":
    main()
