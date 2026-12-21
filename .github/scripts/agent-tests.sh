#!/bin/sh
set -eu

# Match the optional WSL environment used by validar_tibia.py.
qa="$HOME/.local/share/tibia-qa"
if [ -d "$qa/bin" ]; then
    export PATH="$qa/bin:$PATH"
    if ! python3 -c "import pytest" 2>/dev/null && [ -x "$qa/venv/bin/python3" ]; then
        export PATH="$qa/venv/bin:$PATH"
    fi
fi

python3 -m pytest -q tests/fixture/test_agent_hooks.py
python3 tools/qa/check.py quick
