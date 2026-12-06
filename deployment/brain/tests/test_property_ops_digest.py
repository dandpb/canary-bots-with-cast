"""Ops-digest log contracts (F-ops-digest-contract): Canary timestamps are
parsed as year-day-month with the reference tie-break picking the nearest
interpretation, impossible dates degrade to None instead of crashing, and
save-completion pairing takes count and duration from the completion line,
never from a capture alone and never from a later capture."""

import calendar
from datetime import datetime

from property_generators import SeededCase
from test_ops_digest import DIGEST


def canary_stamp(year, day, month, hour, minute, second):
    return (
        f"[{year:04d}-{day:02d}-{month:02d} {hour:02d}:{minute:02d}:{second:02d}.000]"
    )


def test_property_canary_dates_parse_as_year_day_month_for_every_valid_date():
    for seed in range(30):
        case = SeededCase(seed)
        year = case.rng.randint(2000, 2099)
        month = case.rng.randint(1, 12)
        day = case.rng.randint(1, calendar.monthrange(year, month)[1])
        hour, minute, second = (
            case.rng.randint(0, 23),
            case.rng.randint(0, 59),
            case.rng.randint(0, 59),
        )
        line = f"{canary_stamp(year, day, month, hour, minute, second)} [info] players online"
        parsed = DIGEST.app_time(line)
        expected = datetime(year, month, day, hour, minute, second)
        if parsed != expected:
            case.fail(
                f"app_time({line!r}) returned {parsed}, expected {expected} "
                "(the Canary logger writes year-day-month)"
            )


def test_property_impossible_dates_degrade_to_none_without_raising():
    for year, day, month in (
        (2026, 31, 2),
        (2026, 30, 2),
        (2026, 32, 12),
        (2026, 31, 4),
        (2025, 29, 2),
    ):
        line = f"{canary_stamp(year, day, month, 3, 4, 5)} [info] x"
        assert DIGEST.app_time(line) is None, (
            f"an impossible date {line!r} must degrade to None, not parse"
        )
    assert DIGEST.app_time("no timestamp at all") is None


def test_property_reference_tie_break_picks_the_nearest_interpretation():
    for seed in range(24):
        case = SeededCase(seed)
        year, month, day = 2026, case.rng.randint(1, 12), case.rng.randint(1, 12)
        hour = case.rng.randint(10, 12)
        line = f"{canary_stamp(year, day, month, hour, 0, 0)} [info] x"
        swapped = datetime(year, month, day, hour)
        direct = datetime(year, day, month, hour)
        gap_hours = case.rng.choice((0, 1, 6, 48))
        reference = swapped.timestamp() + gap_hours * 3600
        reference_dt = datetime.fromtimestamp(reference)
        parsed = DIGEST.app_time(line, reference=reference_dt)
        expected = min((swapped, direct), key=lambda stamp: abs(stamp - reference_dt))
        if parsed != expected:
            case.fail(
                f"app_time with reference picked {parsed}, nearest is {expected} "
                f"[seed={seed}, line={line!r}]"
            )


def test_property_save_completion_pairs_count_and_duration_with_the_capture():
    for seed in range(24):
        case = SeededCase(seed)
        count = case.rng.choice((0, 1, 2, 999))
        duration = case.rng.choice((0.0, 1.0, 847.417, 12345.6))
        capture_count = case.rng.choice((1, 50, 999))
        lines = case.shuffled(
            [
                f"Captured {capture_count} players for server save in 4 milliseconds",
                f"Server saved {count} players in {duration} milliseconds",
                "14:23:01 [info] Bot 65001 reached waypoint",
            ]
        )
        report = DIGEST.completed_save_health(lines)
        if (
            report["last_save_count"] != count
            or report["last_save_milliseconds"] != duration
        ):
            case.fail(
                f"completed save paired {report} but the completion line said "
                f"{count} players in {duration} ms [seed={seed}]"
            )
        if report["last_capture_count"] != capture_count:
            case.fail(
                f"last capture count {report['last_capture_count']} != "
                f"{capture_count} [seed={seed}]"
            )


def test_property_legacy_save_pairs_only_with_a_preceding_capture():
    for seed in range(16):
        case = SeededCase(seed)
        capture_count = case.rng.choice((1, 80, 1200))
        duration = case.rng.choice((5.5, 320.0))
        capture = f"Captured {capture_count} players for server save in 2 milliseconds"
        legacy = f"Players saved in {duration} milliseconds"
        noise = "game loop heartbeat"
        forward = DIGEST.completed_save_health([capture, legacy, noise])
        case.check(
            forward["last_save_count"] == capture_count
            and forward["last_save_milliseconds"] == duration,
            f"a legacy completion must pair with the preceding capture "
            f"[seed={seed}]: {forward}",
        )
        backward = DIGEST.completed_save_health([legacy, noise, capture])
        case.check(
            backward["last_save_count"] is None
            and backward["last_capture_count"] == capture_count,
            f"a later capture must never be paired into an older legacy "
            f"completion [seed={seed}]: {backward}",
        )
        orphan = DIGEST.completed_save_health([legacy])
        case.check(
            orphan["last_save_count"] is None
            and orphan["last_save_milliseconds"] == duration,
            f"a legacy completion without any capture degrades to count None "
            f"[seed={seed}]: {orphan}",
        )
