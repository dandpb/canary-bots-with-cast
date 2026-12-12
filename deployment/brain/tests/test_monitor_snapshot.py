import json
import os
import sqlite3
import subprocess
import sys
import time
from contextlib import closing
from pathlib import Path

import pytest

from canary_brain.monitor_cli import arguments, configured_server
from canary_brain.monitor_snapshot import publish_snapshots, snapshot
from canary_brain.store import Store, month_now


def test_snapshot_includes_committed_wal_and_preserves_previous_copy(
    tmp_path: Path,
) -> None:
    source = tmp_path / "brain.sqlite3"
    target = tmp_path / "snapshot.sqlite3"
    with closing(sqlite3.connect(source)) as writer:
        writer.execute("PRAGMA journal_mode=WAL")
        writer.execute("CREATE TABLE decisions (text TEXT)")
        writer.execute("INSERT INTO decisions VALUES ('first')")
        writer.commit()
        snapshot(source, target)
        with closing(sqlite3.connect(target.as_uri() + "?mode=ro", uri=True)) as prior:
            assert prior.execute("PRAGMA journal_mode").fetchone() == ("delete",)
            assert prior.execute("SELECT text FROM decisions").fetchall() == [
                ("first",)
            ]
            writer.execute("INSERT INTO decisions VALUES ('second')")
            writer.commit()
            snapshot(source, target)
            assert prior.execute("SELECT text FROM decisions").fetchall() == [
                ("first",)
            ]
    with closing(sqlite3.connect(target.as_uri() + "?mode=ro", uri=True)) as current:
        assert current.execute("SELECT text FROM decisions").fetchall() == [
            ("first",),
            ("second",),
        ]
    with pytest.raises(sqlite3.OperationalError):
        snapshot(tmp_path / "missing.sqlite3", target)
    assert target.is_file()


def prepare(tmp_path: Path, state: str, budget: str | None) -> Path:
    config = tmp_path / "config"
    config.mkdir(exist_ok=True)
    worker = {
        "state_file": f"/var/lib/canary-brain/{state}",
        "budget_file": budget,
        "provider": "fake",
        "monthly_usd": 10,
        "credential_file": "PRIVATE_TEST_CREDENTIAL",
        "gateway": {"api_key": "PRIVATE_TEST_CREDENTIAL"},
    }
    (config / "worker.json").write_text(json.dumps(worker))
    (config / "server.json").write_text("{}")
    public = tmp_path / "monitor"
    script = Path(__file__).resolve().parents[2] / "wsl/monitor-population.py"
    subprocess.run(
        [sys.executable, "-B", str(script), "--directory", str(public), "--prepare"],
        cwd=tmp_path,
        check=True,
        timeout=10,
    )
    for path in public.iterdir():
        assert "PRIVATE_TEST_CREDENTIAL" not in path.read_text()
    return public / "snapshot-sources.json"


def monitor(state: Path, ledger: Path):
    api = configured_server(
        arguments().parse_args(
            [
                "--state",
                str(state),
                "--ledger",
                str(ledger),
                "--snapshot-max-age",
                "30",
            ]
        )
    )
    assert api.monitor is not None
    return api.monitor


def test_wsl_monitor_uses_the_configured_ledger_even_with_divergent_state(tmp_path):
    root = tmp_path / "brain"
    root.mkdir()
    output = tmp_path / "snapshot"
    output.mkdir()
    state = Store(root / "custom.sqlite3")
    state.put(
        "status",
        "65001",
        {"name": "Grizzle", "xp": 20, "last_observation": time.time()},
    )
    ledger = Store(root / "shared.sqlite3")
    ledger.reserve("separate", 200, month_now())
    manifest = prepare(
        tmp_path, state.path.name, "/var/lib/canary-brain/shared.sqlite3"
    )
    assert json.loads(manifest.read_text()) == {
        "version": 1,
        "state_file": "custom.sqlite3",
        "budget_file": "shared.sqlite3",
    }
    source = root / "state.sqlite3"
    target, usage = output / "state.sqlite3", output / "ledger.sqlite3"
    with ledger.connection() as writer:
        writer.execute("UPDATE requests SET spent=100 WHERE id='separate'")
        writer.commit()
        assert ledger.path.with_suffix(".sqlite3-wal").is_file()
        publish_snapshots(source, target, manifest, usage)
    api = monitor(target, usage)
    assert api.overview()["usage"]["totals"]["spent_nanousd"] == 100
    assert not target.samefile(usage)

    state.reserve("wrong", 999, month_now())
    state.settle("wrong", 999)
    publish_snapshots(source, target, manifest, usage)
    view = api.overview()
    assert view["bots"][0]["xp"] == 20
    assert view["usage"]["available"] is True
    assert view["usage"]["budget"]["spent"] == 100
    assert view["usage"]["totals"]["spent_nanousd"] == 100

    expired = time.time() - 60
    os.utime(usage, (expired, expired))
    stale = api.overview()
    assert stale["usage"]["available"] is False
    assert stale["bots"][0]["xp"] == 20


def test_missing_ledger_withdraws_integrated_copy_and_keeps_gameplay_on_boot(tmp_path):
    root, output = tmp_path / "brain", tmp_path / "snapshot"
    root.mkdir()
    output.mkdir()
    state = Store(root / "state.sqlite3")
    state.reserve("wrong", 900, month_now())
    state.settle("wrong", 900)
    target, usage = output / "state.sqlite3", output / "ledger.sqlite3"
    manifest = prepare(tmp_path, state.path.name, None)
    publish_snapshots(state.path, target, manifest, usage)
    assert target.samefile(usage)
    assert monitor(target, usage).overview()["usage"]["budget"]["spent"] == 900

    state.put(
        "status",
        "65001",
        {"name": "Grizzle", "xp": 45, "last_observation": time.time()},
    )
    manifest = prepare(
        tmp_path, state.path.name, "/var/lib/canary-brain/budget.sqlite3"
    )
    with pytest.raises(sqlite3.OperationalError):
        publish_snapshots(state.path, target, manifest, usage)
    assert not usage.exists()
    assert not (root / "budget.sqlite3").exists()
    api = monitor(target, usage)
    degraded = api.overview()
    assert degraded["usage"]["available"] is False
    assert degraded["usage"]["totals"]["spent_nanousd"] is None
    assert degraded["bots"][0]["xp"] == 45

    budget = Store(root / "budget.sqlite3")
    budget.reserve("real", 700, month_now())
    budget.settle("real", 600)
    publish_snapshots(state.path, target, manifest, usage)
    assert api.overview()["usage"]["budget"]["spent"] == 600


@pytest.mark.parametrize(
    "raw",
    [
        None,
        "{",
        '{"provider":"fake"}',
        '{"version":1,"state_file":"state.sqlite3"}',
        '{"version":1,"state_file":"state.sqlite3","budget_file":"../config/worker.json"}',
    ],
)
def test_missing_old_or_unsafe_mapping_cannot_restore_state_spending(tmp_path, raw):
    root, output = tmp_path / "brain", tmp_path / "snapshot"
    root.mkdir()
    output.mkdir()
    state = Store(root / "state.sqlite3")
    target, usage = output / "state.sqlite3", output / "ledger.sqlite3"
    manifest = tmp_path / "snapshot-sources.json"
    if raw is not None:
        manifest.write_text(raw)
    usage.write_bytes(b"previous")
    with pytest.raises(ValueError, match="mapping"):
        publish_snapshots(state.path, target, manifest, usage)
    assert target.is_file() and not usage.exists()
    assert monitor(target, usage).overview()["usage"]["available"] is False


def test_prepare_does_not_publish_outside_paths_or_retain_an_older_mapping(tmp_path):
    manifest = prepare(tmp_path, "state.sqlite3", "/etc/PRIVATE_TEST_CREDENTIAL")
    assert json.loads(manifest.read_text()) == {
        "version": 1,
        "state_file": "state.sqlite3",
        "budget_file": None,
    }
    (tmp_path / "config/worker.json").write_text("[]")
    script = Path(__file__).resolve().parents[2] / "wsl/monitor-population.py"
    result = subprocess.run(
        [
            sys.executable,
            "-B",
            str(script),
            "--directory",
            str(manifest.parent),
            "--prepare",
        ],
        cwd=tmp_path,
        check=False,
        capture_output=True,
        timeout=10,
    )
    assert result.returncode != 0
    assert not manifest.exists()
