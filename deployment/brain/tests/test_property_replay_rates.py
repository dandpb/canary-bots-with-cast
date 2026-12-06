"""Replay metric invariants (F-brain-benchmark-horizon rate denominators +
F-async-cleanup-drain archive consistency): gameplay rates are computed on
the recorded monotonic timeline and never move when the calendar clock is
adjusted, active time excludes gaps and cross-segment deltas, and an archive
export -> import round trip reproduces the recording exactly while failing
closed on any tampered member."""

import random
import re
import tempfile
import zipfile
from pathlib import Path

from property_generators import SeededCase

from canary_brain.recording import Manifest, RecordingStore, ReplayReader
from canary_brain.replay import export_archive, import_archive, summarize


def sample_event(index, t_ms, wall, xp, segment):
    return {
        "kind": "sample",
        "key": f"sample-{segment}-{index}",
        "segment": segment,
        "t_ms": t_ms,
        "wall": wall,
        "data": {
            "version": 1,
            "type": "observation",
            "world": "world-a",
            "sequence": index,
            "captured_ms": t_ms,
            "lease": "lease-a",
            "objective_generation": 2,
            "mode": "shadow",
            "bot": {
                "id": 7,
                "name": "Companion",
                "level": 80,
                "vocation": 1,
                "state": "PARTY",
                "position": [100, 100, 7],
                "health": 90,
                "mana": 60,
                "potions": 3,
                "xp": xp,
                "alive": True,
            },
            "actions": [
                {
                    "id": "continue",
                    "action": "continue",
                    "description": "Keep the current objective",
                    "ttl_ms": 1500,
                }
            ],
        },
    }


def generated_stream(case, seed):
    """A seeded observation stream with gaps, segments and wall-clock noise."""
    rng = random.Random(seed)
    events = []
    t_ms = 0
    wall = 50_000.0
    xp = 1_000
    segment = "a"
    for index in range(rng.randint(2, 8)):
        step = rng.choice((250, 1000, 2500, 4999, 5001, 9000))
        t_ms += step
        wall += step / 1000
        if rng.random() < 0.3:
            wall += rng.choice((-3600.0, 3600.0, 0.5))  # calendar adjustments
        if step > 5000 and rng.random() < 0.4:
            if rng.random() < 0.5:
                # Restart gaps may or may not change the segment: a same-segment
                # gap must still break active-time accumulation.
                segment = f"{segment}-restart"
            events.append(
                {
                    "kind": "gap",
                    "key": f"gap-{index}",
                    "segment": segment,
                    "t_ms": t_ms,
                    "wall": wall,
                    "data": {"reason": "worker_restart"},
                }
            )
        xp += rng.choice((0, 10, 25, 100))
        events.append(sample_event(index, t_ms, wall, xp, segment))
        if rng.random() < 0.3:
            # A restart gap straddled by two close samples of the same
            # segment: the gap must break active-time accumulation.
            t_ms += 10
            wall += 0.01
            events.append(
                {
                    "kind": "gap",
                    "key": f"gap-micro-{index}",
                    "segment": segment,
                    "t_ms": t_ms,
                    "wall": wall,
                    "data": {"reason": "worker_restart"},
                }
            )
            t_ms += rng.choice((100, 300))
            wall += 0.2
            xp += rng.choice((0, 10))
            events.append(sample_event(index, t_ms, wall, xp, f"{segment}"))
    return events


def recorded_run(path, events, run_id="run:property-1"):
    manifest = Manifest(
        run_id=run_id,
        bot_id=7,
        lineage="property",
        provider="native",
    )
    store = RecordingStore(path)
    store.begin(manifest)
    for event in events:
        store.append({"run": run_id, **event})
    store.finish(run_id, "completed")
    return manifest


def active_ms_model(events):
    """Independent model of summarize()'s active-time accumulation."""
    total = 0
    previous = None
    for event in events:
        if event["kind"] == "gap":
            previous = None
            continue
        if event["kind"] != "sample":
            continue
        if (
            previous is not None
            and previous["segment"] == event["segment"]
            and 0 <= event["t_ms"] - previous["t_ms"] <= 5000
        ):
            total += event["t_ms"] - previous["t_ms"]
        previous = event
    return total


def test_property_rates_depend_only_on_the_recorded_timeline():
    for seed in range(12):
        case = SeededCase(seed)
        events = generated_stream(case, seed)
        metrics = summarize(events, {"provider": "native"})
        samples = [event for event in events if event["kind"] == "sample"]
        first, last = samples[0], samples[-1]
        expected_wall_ms = last["t_ms"] - first["t_ms"]
        expected_calendar_ms = int((last["wall"] - first["wall"]) * 1000)
        expected_active = active_ms_model(events)
        expected_xp = last["data"]["bot"]["xp"] - first["data"]["bot"]["xp"]
        if metrics["wall_ms"] != expected_wall_ms:
            case.fail(
                f"wall_ms {metrics['wall_ms']} != recorded timeline "
                f"{expected_wall_ms}: the rate denominator moved with the "
                "calendar clock"
            )
        if metrics["calendar_elapsed_ms"] != expected_calendar_ms:
            case.fail(
                f"calendar_elapsed_ms {metrics['calendar_elapsed_ms']} != "
                f"{expected_calendar_ms}"
            )
        if metrics["active_ms"] != expected_active:
            case.fail(
                f"active_ms {metrics['active_ms']} != model {expected_active}: "
                "gaps and cross-segment deltas must not accumulate"
            )
        if metrics["xp_delta"] != expected_xp:
            case.fail(f"xp_delta {metrics['xp_delta']} != {expected_xp}")
        expected_rate = expected_xp * 3600000 / expected_wall_ms
        if metrics["xp_per_wall_hour"] != expected_rate:
            case.fail(
                f"xp_per_wall_hour {metrics['xp_per_wall_hour']} != {expected_rate}"
            )


def test_property_archive_round_trip_reproduces_the_recording(tmp_path):
    for seed in range(3):
        case = SeededCase(seed)
        events = generated_stream(case, seed)
        source = tmp_path / f"source-{seed}.sqlite3"
        manifest = recorded_run(source, events, run_id=f"run:roundtrip-{seed}")
        tmp_path / f"archive-{seed}.zip"
        with tempfile.TemporaryDirectory() as destination:
            reader = ReplayReader(source)
            export_archive(reader, manifest.run_id, Path(destination) / "out.zip")
            imported_id = import_archive(
                Path(destination) / "out.zip", tmp_path / f"imported-{seed}.sqlite3"
            )
            case.check(
                imported_id == manifest.run_id,
                "import lost the run identity",
            )
            original = ReplayReader(source)
            imported = ReplayReader(tmp_path / f"imported-{seed}.sqlite3")
            original_meta = original.run(manifest.run_id)
            imported_meta = imported.run(manifest.run_id)
            for field in ("status", "incomplete", "event_count", "duration_ms"):
                case.check(
                    original_meta[field] == imported_meta[field],
                    f"round trip changed {field}: "
                    f"{original_meta[field]} != {imported_meta[field]}",
                )
            original_metrics = summarize(
                list(original.all_events(manifest.run_id)),
                original_meta["manifest"],
            )
            imported_metrics = summarize(
                list(imported.all_events(manifest.run_id)),
                imported_meta["manifest"],
            )
            case.check(
                original_metrics == imported_metrics,
                f"round trip changed the replay metrics: "
                f"{original_metrics} != {imported_metrics}",
            )


def test_property_tampered_archive_members_fail_closed(tmp_path):
    for seed in range(3):
        events = generated_stream(SeededCase(seed), seed)
        source = tmp_path / f"source-{seed}.sqlite3"
        manifest = recorded_run(source, events)
        with tempfile.TemporaryDirectory() as destination:
            reader = ReplayReader(source)
            exported = Path(destination) / "out.zip"
            export_archive(reader, manifest.run_id, exported)
            # Rewrite the archive with one event byte changed, keeping the
            # original integrity.json, so the hash manifest must reject it.
            with zipfile.ZipFile(exported) as original:
                members = {name: original.read(name) for name in original.namelist()}
            target = next(name for name in members if name.startswith("events-"))
            # Bump the first (earliest, non-maximum) t_ms value by 1000 ms: the
            # member stays schema-valid and duration-consistent, so only the
            # integrity manifest can reject it.
            shifted, count = re.subn(
                rb'"t_ms": ?\d+',
                lambda match: (
                    b'"t_ms":' + str(int(match.group(0).split(b":")[1]) + 1000).encode()
                ),
                members[target],
                count=1,
            )
            if count != 1 or shifted == members[target]:
                assert False, f"tamper did not modify the member [seed={seed}]"
            members[target] = shifted
            tampered = Path(destination) / "tampered.zip"
            with zipfile.ZipFile(tampered, "w", zipfile.ZIP_DEFLATED) as archive:
                for name, content in members.items():
                    archive.writestr(name, content)
            rejected = False
            try:
                import_archive(tampered, tmp_path / f"imported-{seed}.sqlite3")
            except Exception as error:  # noqa: BLE001 - any refusal is fail closed
                rejected = True
                assert isinstance(error, ValueError), (
                    f"tampered archive was refused with a non-ValueError: {error}"
                )
            if not rejected:
                assert False, (
                    "an archive whose member bytes were tampered with must "
                    "fail closed on its integrity manifest "
                    f"[seed={seed}, member={target}]"
                )
