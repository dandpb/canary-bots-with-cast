import json
import os
import sqlite3
from datetime import UTC, datetime

import pytest

from canary_brain import analytics
from canary_brain.analytics import Analytics, MapBot, MapFrame
from canary_brain.store import USD, Store


def observed(store, bot, name, at, position, *, xp=12_000):
    store.put(
        "status",
        str(bot),
        {
            "name": name,
            "last_observation": at,
            "level": 86,
            "health": 100,
            "position": position,
            "state": "HUNTING",
            "objective": "hunt",
            "autonomous": True,
            "learning": True,
            "xp": xp,
            "reflection": "SECRET_INTERNAL_PAYLOAD",
        },
    )


def test_analytics_reads_separate_ledger_and_separates_accounting_outcomes(
    tmp_path, monkeypatch
):
    now = 1795600000.0
    monkeypatch.setattr(analytics.time, "time", lambda: now)
    state = Store(tmp_path / "state.sqlite3")
    ledger = Store(tmp_path / "ledger.sqlite3", cap=12 * USD)
    observed(state, 65001, "Grizzle", now - 5, [33000, 32000, 7])
    observed(state, 65002, "Tarn", now - 60, [33001, 32000, 7])
    state.put(
        "episode",
        "hunt-one",
        {
            "bot": 65001,
            "candidate": "hunt:18",
            "status": "completed",
            "reason": "hunt_progress",
            "started": now - 60,
            "reward": 0.75,
            "metrics": {"xp_delta": 85.0, "defeats_delta": 2.0},
            "tool_call": {"prompt": "SECRET_INTERNAL_PAYLOAD"},
        },
    )
    state.put(
        "episode",
        "retreat-one",
        {
            "bot": 65001,
            "candidate": "retreat",
            "status": "failed",
            "reason": "return_route_unavailable",
            "started": now - 20,
        },
    )
    for key, endpoint, spent, created in (
        ("a", "decisions", 100, now - 10),
        ("b", "decisions", None, now - 20),
        ("c", "responses", 150, now),
        ("d", "responses", 200, now - 20),
        ("old", "decisions", 200, now - 9000),
    ):
        ledger.reserve(key, 2000, "2026-11", endpoint)
        if spent is not None:
            ledger.settle(key, spent)
        with ledger.connection() as db:
            db.execute("UPDATE requests SET created=? WHERE id=?", (created, key))
    ledger.put("request", "a", {"elapsed_ms": 100, "usage": {"input_tokens": 64}})
    ledger.put("request", "b", {"error": "TimeoutError", "elapsed_ms": 500})

    monitor = Analytics(state.path, ledger.path, cap_nanousd=12 * USD)
    view = monitor.overview(3600)
    assert view["coverage"]["brain_observed"] == 2
    assert view["coverage"]["brain_fresh"] == 1
    assert view["world"]["online"] is None
    assert view["world"]["awake"] is None
    assert view["bots"][0]["name"] == "Grizzle"
    assert view["bots"][1]["source"] == "brain_last"
    assert view["usage"]["totals"]["attempts"] == 4
    assert view["usage"]["totals"]["settled"] == 3
    assert view["usage"]["totals"]["unsettled"] == 1
    assert view["usage"]["totals"]["timeouts"] == 1
    assert view["usage"]["totals"]["input_tokens"] == 64
    assert view["usage"]["totals"]["avg_latency_ms"] == 300
    assert view["usage"]["totals"]["spent_nanousd"] == 450
    assert view["usage"]["buckets"][-1]["endpoints"]["responses"]["attempts"] == 2
    assert view["usage"]["budget"]["spent"] == 650
    assert view["usage"]["budget"]["reserved"] == 2000
    assert view["episodes"]["retreats"] == 1
    assert view["episodes"]["completed_hunts"] == 1
    assert view["episodes"]["rewarded"] == 1
    assert "SECRET_INTERNAL_PAYLOAD" not in json.dumps(view)


def test_large_monitor_queries_keep_temporary_tables_in_memory(tmp_path):
    store = Store(tmp_path / "state.sqlite3")
    with analytics._read_db(store.path) as db:
        assert db.execute("PRAGMA temp_store").fetchone()[0] == 2
        assert db.execute("PRAGMA query_only").fetchone()[0] == 1


def test_analytics_retains_brain_and_world_trajectories_with_provenance(
    tmp_path, monkeypatch
):
    now = [1795600000.0]
    monkeypatch.setattr(analytics.time, "time", lambda: now[0])
    monkeypatch.setattr(analytics.time, "monotonic", lambda: now[0])
    state = Store(tmp_path / "state.sqlite3")
    observed(state, 65001, "Grizzle", now[0] - 1, [33000, 32000, 7])
    bot = MapBot("GrizZle", 86, 4, (33050, 32055, 7))
    native = MapBot("Thorn", 19, 1, (33070, 32020, 6))
    frame = [MapFrame(now[0] - 2, {"grizzle": bot, "thorn": native}, False)]
    monkeypatch.setattr(analytics, "_read_map", lambda _url: frame[0])
    monkeypatch.setattr(analytics, "_read_native", lambda _address: {"online": 500})
    monitor = Analytics(
        state.path, status_address=("game", 7173), world_map_url="http://web/map"
    )
    start = monitor.overview()
    assert start["world"]["online"] == 500
    assert start["coverage"]["world_map_bots"] == 2
    assert [bot["key"] for bot in start["bots"]] == ["brain:65001", "world:Thorn"]
    assert start["bots"][0]["position"] == (33000, 32000, 7)
    assert start["bots"][0]["world_map_position"] == (33050, 32055, 7)

    now[0] += 31
    observed(state, 65001, "Grizzle", now[0] - 1, [33005, 32000, 7], xp=12011)
    native = native._replace(position=(33080, 32020, 7))
    frame[0] = MapFrame(now[0] - 2, {"grizzle": bot, "thorn": native}, False)
    monitor.sample()
    assert monitor.overview()["coverage"]["brain_track_bots"] == 1
    assert monitor.overview()["coverage"]["world_map_history_frames"] == 2
    grizzle = monitor.trajectory("brain:65001")
    assert grizzle["source"] == "brain_poll"
    assert [p["xp"] for p in grizzle["points"]] == [12000, 12011]
    thorn = monitor.trajectory("world:Thorn")
    assert thorn["source"] == "world_map_samples"
    assert [p["position"] for p in thorn["points"]] == [
        (33070, 32020, 6),
        (33080, 32020, 7),
    ]
    assert all(p["xp"] is None for p in thorn["points"])
    assert monitor.trajectory("world:Unknown")["points"] == []


def test_analytics_labels_legacy_subset_and_anchors(tmp_path):
    state = Store(tmp_path / "state.sqlite3")
    logs = tmp_path / "logs"
    logs.mkdir()
    stamp = datetime.now(UTC).isoformat()
    (logs / "game-json.log").write_text(
        json.dumps(
            {
                "log": "[BotHibernation] 500 bots: hibernated=499 awake=1, 1 real players\n",
                "time": stamp,
            }
        )
        + "\n",
        encoding="utf-8",
    )
    world = Analytics(state.path, game_logs=logs).overview()["world"]
    assert (
        world["legacy_tracked"],
        world["legacy_awake"],
        world["legacy_hibernated"],
    ) == (500, 1, 499)
    assert world["anchors"] == 1
    assert all(
        world[key] is None
        for key in (
            "registered",
            "active",
            "awake",
            "hibernated",
            "humans",
            "real_players",
            "materialized",
        )
    )


def test_population_native_rollback_outage_and_freshness(tmp_path, monkeypatch):
    start = 1795600000.0
    now = [start]
    monkeypatch.setattr(analytics.time, "time", lambda: now[0])
    monkeypatch.setattr(analytics.time, "monotonic", lambda: now[0])
    monitor = Analytics(
        Store(tmp_path / "state.sqlite3").path, game_logs=tmp_path / "population.log"
    )
    log = tmp_path / "population.log"

    def line(at, msg):
        return f"{datetime.fromtimestamp(at, UTC).isoformat()} {msg}\n"

    population = "[BotPopulation] v2 registered=500 active=499 awake=0 hibernated=499 materialized=0 humans=0 watched_bots=0 viewers=2 anchors=0"
    legacy = "[BotHibernation] 0 bots: hibernated=0 awake=0, 0 real players"
    log.write_text(line(start - 18, population) + line(start - 1, legacy))
    world = monitor.overview()["world"]
    assert (
        world["registered"],
        world["active"],
        world["awake"],
        world["hibernated"],
    ) == (500, 499, 0, 499)
    assert world["materialized"] == world["humans"] == world["anchors"] == 0
    assert world["viewers"] == 2 and world["watched_bots"] == 0
    assert world["online"] is None and world["population_state"] == "current"

    now[0] += 15
    outage_at = now[0] - 2
    with log.open("a") as out:
        out.write(
            line(outage_at, "[BotPopulation] v2 unavailable") + line(now[0], legacy)
        )
    world = monitor.overview()["world"]
    assert world["population_reason"] == "native_unavailable"
    assert world["registered"] is None and world["population_available"] is False
    assert monitor.live_status()["sources"][-1] == {
        "id": "population",
        "state": "unavailable",
        "last_at": outage_at,
    }

    now[0] += 119
    world = monitor.overview()["world"]
    assert world["population_version"] == 1 and world["population_state"] == "current"
    assert world["anchors"] == world["legacy_tracked"] == 0
    assert world["registered"] is world["humans"] is world["awake"] is None
    now[0] += 15
    world = monitor.overview()["world"]
    assert (
        world["population_state"] == "stale" and world["population_available"] is False
    )
    assert world["anchors"] is world["legacy_tracked"] is None


def test_live_status_distinguishes_observation_time_from_snapshot_mtime(
    tmp_path, monkeypatch
):
    now = 1795600000.0
    monkeypatch.setattr(analytics.time, "time", lambda: now)
    store = Store(tmp_path / "state.sqlite3")
    observed(store, 65001, "Grizzle", now - 40, [33000, 32000, 7])
    observed(store, 65002, "Future", now + 60, [33001, 32000, 7])
    os.utime(store.path, (now - 2, now - 2))

    direct = Analytics(store.path).live_status()
    assert direct["at"] == now
    assert direct["sources"] == [
        {"id": "brain", "state": "stale", "last_at": now - 40},
        {"id": "game", "state": "unavailable", "last_at": None},
        {"id": "world_map", "state": "unavailable", "last_at": None},
        {"id": "population", "state": "unavailable", "last_at": None},
    ]
    snapshot = Analytics(store.path, snapshot_max_age=30)
    assert snapshot.live_status()["sources"][0] == {
        "id": "brain",
        "state": "current",
        "last_at": now - 2,
    }
    os.utime(store.path, (now - 31, now - 31))
    assert snapshot.live_status()["sources"][0] == {
        "id": "brain",
        "state": "stale",
        "last_at": now - 31,
    }
    missing = Analytics(tmp_path / "missing.sqlite3", snapshot_max_age=30)
    assert missing.live_status()["sources"][0] == {
        "id": "brain",
        "state": "unavailable",
        "last_at": None,
    }
    assert not (tmp_path / "missing.sqlite3").exists()


def test_live_status_tracks_native_poll_success_and_stale_map_and_census(
    tmp_path, monkeypatch
):
    now = [1795600000.0]
    start = now[0]
    monkeypatch.setattr(analytics.time, "time", lambda: now[0])
    monkeypatch.setattr(analytics.time, "monotonic", lambda: now[0])
    store = Store(tmp_path / "state.sqlite3")
    observed(store, 65001, "Grizzle", start - 1, [33000, 32000, 7])
    calls = []

    def read_native(address):
        calls.append(address)
        if len(calls) > 1:
            raise TimeoutError
        return {"online": 501}

    monkeypatch.setattr(analytics, "_read_native", read_native)
    monkeypatch.setattr(
        analytics, "_read_map", lambda _url: MapFrame(start - 4, {}, False)
    )
    logs = tmp_path / "census.log"
    logs.write_text(
        json.dumps(
            {
                "log": "[BotHibernation] 500 bots: hibernated=499 awake=1, 1 real players\n",
                "time": datetime.fromtimestamp(start - 5, UTC).isoformat(),
            }
        )
        + "\n",
        encoding="utf-8",
    )
    monitor = Analytics(
        store.path,
        status_address=("game", 7173),
        world_map_url="http://web/map",
        game_logs=logs,
    )
    assert monitor.live_status()["sources"] == [
        {"id": "brain", "state": "current", "last_at": start - 1},
        {"id": "game", "state": "current", "last_at": start},
        {"id": "world_map", "state": "current", "last_at": start - 4},
        {"id": "population", "state": "current", "last_at": start - 5},
    ]
    now[0] += 7
    assert monitor.live_status()["sources"][1]["state"] == "current"
    assert calls == [("game", 7173)]

    now[0] += 4
    assert monitor.live_status()["sources"][1] == {
        "id": "game",
        "state": "stale",
        "last_at": start,
    }
    now[0] += 126
    assert monitor.live_status()["sources"][2:] == [
        {"id": "world_map", "state": "stale", "last_at": start - 4},
        {"id": "population", "state": "stale", "last_at": start - 5},
    ]
    assert monitor.overview()["world"]["awake"] is None


def test_analytics_rejects_unbounded_input_and_does_not_create_database(tmp_path):
    path = tmp_path / "should-not-be-created.sqlite3"
    monitor = Analytics(path)
    with pytest.raises(ValueError):
        monitor.overview(30 * 86400)
    with pytest.raises(ValueError):
        monitor.trajectory("brain:9999999999")
    with pytest.raises(sqlite3.OperationalError):
        monitor.overview()
    assert not path.exists()


def test_analytics_history_persists_only_samples_and_prunes_by_source(
    tmp_path, monkeypatch
):
    now = [1795600000.0]
    monkeypatch.setattr(analytics.time, "time", lambda: now[0])
    monkeypatch.setattr(analytics.time, "monotonic", lambda: now[0])
    state = Store(tmp_path / "state.sqlite3")
    history = tmp_path / "history.sqlite3"
    frame = [
        MapFrame(
            now[0] - 2, {"thorn": MapBot("Thorn", 19, 1, (33070, 32020, 6))}, False
        )
    ]
    monkeypatch.setattr(analytics, "_read_map", lambda _url: frame[0])
    monitor = Analytics(
        state.path, world_map_url="http://web/map", history_path=history
    )
    observed(state, 65001, "Grizzle", now[0] - 1, [33000, 32000, 7])
    monitor.sample()
    monitor.sample()  # Same Brain sample and map frame, same slots.
    now[0] += 120
    observed(state, 65001, "Grizzle", now[0] - 1, [33050, 32000, 7], xp=12100)
    frame[0] = MapFrame(
        now[0] - 2, {"thorn": MapBot("Thorn", 19, 1, (33075, 32020, 6))}, False
    )
    monitor.sample()

    restarted = Analytics(state.path, history_path=history)
    brain = restarted.trajectory("brain:65001")
    world = restarted.trajectory("world:Thorn")
    assert brain["storage"] == world["storage"] == "monitor_history"
    assert [point["xp"] for point in brain["points"]] == [12000, 12100]
    assert [point["position"] for point in world["points"]] == [
        (33070, 32020, 6),
        (33075, 32020, 6),
    ]
    assert "SECRET_INTERNAL_PAYLOAD" not in json.dumps((brain, world))
    assert restarted.overview()["coverage"]["brain_history_seconds"] == 4 * 3600

    now[0] += 4 * 3600 + 240
    restarted.sample()
    assert restarted.trajectory("brain:65001")["storage"] != "monitor_history"
    assert restarted.trajectory("world:Thorn")["storage"] == "monitor_history"
    now[0] += 24 * 3600
    restarted.sample()
    assert restarted.trajectory("world:Thorn")["points"] == []
    with sqlite3.connect(history) as db:
        assert db.execute("SELECT count(*) FROM points").fetchone()[0] == 0


def test_analytics_never_reuses_the_brain_database_for_history(tmp_path):
    state = Store(tmp_path / "state.sqlite3")
    alias = tmp_path / "alias.sqlite3"
    alias.hardlink_to(state.path)
    with pytest.raises(ValueError, match="must be separate"):
        Analytics(state.path, history_path=alias)
