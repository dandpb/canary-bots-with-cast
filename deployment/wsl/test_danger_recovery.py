"""The offline importer accepts only reviewed, typed cumulative snapshots."""

import pytest

from danger_recovery import TTL, render

ROW = dict(
    script_id=12,
    pos_x=40,
    pos_y=50,
    pos_z=3,
    radius=14,
    min_party=3,
    score=45,
    deaths=1,
    near_deaths=0,
    last_seen=1700000000,
)


def test_only_snapshots_count_and_age_is_preserved():
    sql = render({"latest": [ROW, dict(ROW, pos_z=5)], "raw": ["not SQL"]})
    assert sql.count("INSERT INTO") == 2
    assert "not SQL" not in sql
    assert str(ROW["last_seen"] + TTL) in sql
    assert "REPLACE" not in sql and "ON DUPLICATE" not in sql


@pytest.mark.parametrize(
    "rows",
    [
        None,
        [],
        [ROW, ROW],
        [dict(ROW, script_id=True)],
        [dict(ROW, pos_x="0); COMMIT;")],
        [dict(ROW, deaths=0)],
        [dict(ROW, score=101)],
        [dict(ROW, pos_z=16)],
        [dict(ROW, last_seen=2**63 - TTL)],
        [dict(ROW, expires_at=0)],
        [{"script_id": 3}],
    ],
)
def test_invalid_snapshots_are_rejected_before_any_output(rows):
    with pytest.raises(ValueError):
        render({"latest": rows})
