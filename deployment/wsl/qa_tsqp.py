"""Read-only QA probes for the Canary TSQP endpoint. Standard library only."""

import socket
import time
import xml.etree.ElementTree as ET
from contextlib import contextmanager
from datetime import UTC, datetime
from pathlib import Path

INTERVAL = 1.5
TIMEOUT = 1.2
LIMIT = 256 * 1024
PROTOCOL = "15.25"


@contextmanager
def exclusive():
    """Keep WSL smoke and scheduled status probes out of each other's windows."""
    import fcntl

    directory = Path.home() / ".local/state/canary-qa"
    directory.mkdir(parents=True, mode=0o700, exist_ok=True)
    with (directory / "status.lock").open("a") as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError as error:
            raise RuntimeError("Another QA status check is already running") from error
        yield


def probe(port):
    """Record one attempt without fallback, retries or the XML payload."""
    started = time.monotonic()
    data = bytearray()
    row = {
        "at_utc": datetime.now(UTC).isoformat(timespec="milliseconds"),
        "stage": "connect",
        "connected_ms": None,
        "first_byte_ms": None,
        "rtt_ms": None,
        "online": None,
        "error": None,
    }

    def elapsed():
        return round(1000 * (time.monotonic() - started), 3)

    def remaining():
        seconds = TIMEOUT - (time.monotonic() - started)
        if seconds <= 0:
            raise TimeoutError
        return seconds

    try:
        with socket.create_connection(("127.0.0.1", port), timeout=remaining()) as conn:
            row["connected_ms"] = elapsed()
            row["stage"] = "send"
            conn.settimeout(remaining())
            conn.sendall(b"\x06\x00\xff\xffinfo")
            row["stage"] = "receive"
            while b"</tsqp>" not in data:
                conn.settimeout(remaining())
                chunk = conn.recv(min(8192, LIMIT + 1 - len(data)))
                if not chunk:
                    row["error"] = "truncated" if data else "empty"
                    return row
                if not data:
                    row["first_byte_ms"] = elapsed()
                data.extend(chunk)
                if len(data) > LIMIT:
                    row["error"] = "oversize"
                    return row
            remaining()
            row["rtt_ms"] = elapsed()
        row["stage"] = "xml"
        if b"<!DOCTYPE" in data or b"<!ENTITY" in data:
            row["error"] = "invalid_xml"
            return row
        root = ET.fromstring(data)
        row["stage"] = "validate"
        server, players = root.find("serverinfo"), root.find("players")
        if root.tag != "tsqp" or server is None or server.get("client") != PROTOCOL:
            row["error"] = "unexpected_protocol"
        elif (
            players is None
            or not (online := players.get("online", "")).isascii()
            or not online.isdecimal()
            or len(online) > 10
        ):
            row["error"] = "invalid_online"
        else:
            row.update(stage="complete", online=int(online), protocol=PROTOCOL)
    except TimeoutError:
        row["error"] = "timeout"
    except OSError as exc:
        row.update(error="socket", errno=exc.errno)
    except (ET.ParseError, LookupError, ValueError):
        row["error"] = "invalid_xml"
    finally:
        row.update(bytes=len(data), elapsed_ms=elapsed())
    return row


def measure(port, count):
    """Space starts without catch-up bursts or replacement samples."""
    start = due = time.monotonic()
    for number in range(1, count + 1):
        wait = due - time.monotonic()
        if wait > 0:
            time.sleep(wait)
        now = time.monotonic()
        due = now + INTERVAL
        yield {"sample": number, "offset_s": round(now - start, 3), **probe(port)}
