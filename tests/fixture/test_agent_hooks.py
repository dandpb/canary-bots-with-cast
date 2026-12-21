"""Exercise the Copilot command hooks with inert tool payloads."""

import json
import re
import shlex
import subprocess
import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
HOOKS = json.loads((ROOT / ".github/hooks/canary.json").read_text(encoding="utf-8"))[
    "hooks"
]


def invoke(event, tool, args):
    (hook,) = HOOKS[event]
    assert re.fullmatch(hook["matcher"], tool)
    # Use the test interpreter on both platforms. Never run the payload.
    python, *command = shlex.split(hook["bash"])
    assert python == "python3"
    assert shlex.split(hook["powershell"]) == ["python", *command]
    result = subprocess.run(
        [sys.executable, *command],
        cwd=ROOT / hook["cwd"],
        input=json.dumps({"toolName": tool, "toolArgs": args}),
        capture_output=True,
        text=True,
        check=True,
        timeout=hook["timeoutSec"],
    )
    assert not result.stderr
    return json.loads(result.stdout)


@pytest.mark.parametrize(
    "command",
    [
        "docker compose down -v",
        "cd deployment/wsl && docker compose -p canary-bots-wsl down --volumes",
        "docker-compose -f local.yml down --remove-orphans -v",
        "sudo docker volume prune -f",
        "docker volume rm data",
        "docker system prune --volumes",
    ],
)
def test_volume_removal_needs_confirmation(command):
    reply = invoke("preToolUse", "bash", {"command": command})
    assert reply["permissionDecision"] == "ask"
    assert "volume" in reply["permissionDecisionReason"]


@pytest.mark.parametrize(
    "command",
    [
        "docker compose config --quiet",
        "docker compose down",
        "docker compose down; docker run -v data:/data image",
        "docker volume ls",
        "echo 'docker volume prune'",
    ],
)
def test_preserve_normal_permissions(command):
    assert invoke("preToolUse", "bash", {"command": command}) == {}


def test_powershell_string_args():
    args = json.dumps({"command": "Docker.exe compose down --volumes"})
    assert invoke("preToolUse", "powershell", args)["permissionDecision"] == "ask"


@pytest.mark.parametrize(
    ("tool", "args"),
    [
        ("create", {"file_text": "<<<<<<< HEAD\nprivate text"}),
        ("edit", {"new_str": "line\n>>>>>>> incoming\n"}),
        ("apply_patch", {"input": "@@ context\n+<<<<<<< HEAD\n"}),
        ("apply_patch", {"patch": "@@ context\n+>>>>>>> incoming\n"}),
        ("apply_patch", "*** Begin Patch\n+<<<<<<< HEAD\n*** End Patch"),
    ],
)
def test_conflict_feedback_without_echoing_source(tool, args):
    reply = invoke("postToolUse", tool, args)
    assert "conflict" in reply["additionalContext"]
    assert "private text" not in str(reply)


def test_removing_conflict_is_silent():
    args = {"old_str": "<<<<<<< HEAD", "new_str": "resolved"}
    assert invoke("postToolUse", "str_replace_editor", args) == {}
    assert invoke("postToolUse", "apply_patch", {"input": "-<<<<<<< HEAD\n+ok"}) == {}
