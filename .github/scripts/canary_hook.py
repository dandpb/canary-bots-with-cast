"""Copilot hooks. Inspect tool arguments without executing or logging them."""

import json
import re
import sys

# Recognize direct commands, including steps in a shell command chain.
# Shell expansions and indirect invocations are outside this check.
VOLUME_REMOVAL = re.compile(
    r"(?:^|[;&|])\s*(?:sudo\s+)?docker(?:\.exe)?"
    r"(?:"
    r"\s+volume\s+(?:rm|remove|prune)\b"
    r"|\s+system\s+prune\b[^;&|\n]*\s--volumes\b"
    r"|(?:\s+|-)compose\b[^;&|\n]*\bdown\b[^;&|\n]*\s(?:-v|--volumes)\b"
    r")",
    re.IGNORECASE | re.MULTILINE,
)
CONFLICT = re.compile(r"^(?:<{7}|>{7})(?:\s|$)", re.MULTILINE)


def inspect_tool(phase, payload):
    tool = payload.get("toolName")
    args = payload.get("toolArgs", {})
    if isinstance(args, str):
        if tool == "apply_patch" and args.lstrip().startswith("*** Begin Patch"):
            args = {"input": args}
        else:
            args = json.loads(args)
    if not isinstance(args, dict):
        return {}

    if (
        phase == "pre"
        and tool in ("bash", "powershell")
        and VOLUME_REMOVAL.search(args.get("command", ""))
    ):
        return {
            "permissionDecision": "ask",
            "permissionDecisionReason": (
                "This can delete Docker volumes containing Canary data. "
                "Confirm the target and authorization before removing volumes."
            ),
        }

    if phase == "post":
        if tool == "apply_patch":
            added = "\n".join(
                line[1:]
                for line in (args.get("input") or args.get("patch") or "").splitlines()
                if line.startswith("+")
            )
        elif tool == "create":
            added = args.get("file_text", "")
        else:
            added = args.get("new_str", "")
        if added and CONFLICT.search(added):
            return {
                "additionalContext": (
                    "This edit introduced a possible merge conflict marker. "
                    "Inspect the added lines before staging the file."
                )
            }
    return {}


if __name__ == "__main__":
    print(json.dumps(inspect_tool(sys.argv[1], json.load(sys.stdin.buffer))))
