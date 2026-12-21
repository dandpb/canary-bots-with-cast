"""Exercise the one-way Unix socket in a private directory against Python."""

import json
import select
import socket
import subprocess
import tempfile
import time
from pathlib import Path

from benchmark import HERE, batch
from reference import Reference


def check():
    with tempfile.TemporaryDirectory() as root:
        folder = Path(root) / "worker"
        path = folder / "shadow.sock"
        worker = subprocess.Popen(
            [str(HERE / "target/release/brain-v2"), "--socket-dir", str(folder)],
            stdout=subprocess.PIPE,
        )
        try:
            deadline = time.monotonic() + 5
            while not path.exists():
                if time.monotonic() > deadline or worker.poll() is not None:
                    raise RuntimeError("shadow socket unavailable")
                time.sleep(0.01)
            ref = Reference()
            with socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM) as sender:
                sender.settimeout(2)
                frames = batch(10, 1).splitlines()
                for frame in [*frames, *frames]:
                    sender.sendto(frame, str(path))
                    expected = ref.step(frame).model_dump()
                    if not select.select([worker.stdout], [], [], 2)[0]:
                        raise RuntimeError("shadow socket timed out")
                    if json.loads(worker.stdout.readline()) != expected:
                        raise RuntimeError("different shadow decision")
        finally:
            worker.terminate()
            worker.wait(timeout=3)


if __name__ == "__main__":
    check()
