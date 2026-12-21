import sqlite3
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager

import pytest

from canary_brain.store import BudgetExceeded, Store


def test_concurrent_requests_cannot_spend_the_same_remaining_budget(tmp_path):
    store = Store(tmp_path / "brain.db", cap=1000)

    def reserve(index):
        try:
            store.reserve(str(index), 600, "2026-11")
            return True
        except BudgetExceeded:
            return False

    with ThreadPoolExecutor(max_workers=2) as pool:
        assert sorted(pool.map(reserve, [1, 2])) == [False, True]
    reopened = Store(tmp_path / "brain.db", cap=1000)
    assert reopened.budget("2026-11")["reserved"] == 600
    with pytest.raises(BudgetExceeded):
        reopened.reserve("retry", 500, "2026-11")


def test_month_rollover_retains_unknown_charges_and_settlement_is_idempotent(tmp_path):
    store = Store(tmp_path / "brain.db", cap=1000)
    store.reserve("last-month-unknown", 600, "2026-10")
    store.reserve("last-month-settled", 400, "2026-10")
    store.settle("last-month-settled", 100)
    assert store.budget("2026-11")["available"] == 400
    store.reserve("new-month", 400, "2026-11")
    with pytest.raises(BudgetExceeded):
        store.reserve("retry", 1, "2026-11")
    store.settle("new-month", 200)
    store.settle("new-month", 200)
    assert store.budget("2026-11")["available"] == 200
    with pytest.raises(ValueError):
        store.settle("new-month", 0)


def test_reservation_work_is_bounded_after_migrating_large_legacy_ledger(tmp_path):
    path = tmp_path / "legacy.db"
    with sqlite3.connect(path) as db:
        db.execute(
            "CREATE TABLE requests (id TEXT PRIMARY KEY, month TEXT NOT NULL, reserved INTEGER NOT NULL, spent INTEGER, endpoint TEXT DEFAULT '', created REAL)"
        )
        db.executemany(
            "INSERT INTO requests VALUES (?, '2026-11', 9, 1, '', 0)",
            ((str(i),) for i in range(10000)),
        )
        db.execute("INSERT INTO requests VALUES ('open','2026-10',7,NULL,'',0)")
    db.close()

    class BoundedStore(Store):
        # Abort if one admission or balance query takes 10k VM instructions.
        @contextmanager
        def connection(self, *, stage="store.connection"):
            with super().connection(stage=stage) as conn:
                if stage != "store.initialize":
                    conn.set_progress_handler(lambda: 1, 10000)
                yield conn

    store = BoundedStore(path, cap=10010)
    assert store.budget("2026-11")["available"] == 3
    store.reserve("last", 3, "2026-11")
    with pytest.raises(BudgetExceeded):
        store.reserve("extra", 1, "2026-11")
    store.settle("open", 5)
    assert Store(path, cap=10010).budget("2026-11")["available"] == 7


def test_old_writer_settlements_move_months_and_rollback_atomically(tmp_path):
    store = Store(tmp_path / "shared.db", cap=100)
    store.reserve("pending", 60, "2026-10")
    with store.connection() as db:
        db.execute("UPDATE requests SET spent=45 WHERE id='pending'")
        db.execute(
            "INSERT INTO requests(id, month, reserved) VALUES ('other', '2026-11', 30)"
        )
    assert store.budget("2026-10")["available"] == 25
    assert store.budget("2026-11")["available"] == 70
    with pytest.raises(RuntimeError), store.atomic():
        store.settle("other", 1)
        raise RuntimeError("abort")
    assert store.budget("2026-11")["available"] == 70
    with store.connection() as db:
        db.execute("UPDATE requests SET month='2026-11' WHERE id='pending'")
        db.execute("DELETE FROM requests WHERE id='other'")
    assert store.budget("2026-10")["available"] == 100
    assert store.budget("2026-11")["available"] == 55


def test_invalid_legacy_money_cannot_hide_in_a_monthly_sum(tmp_path):
    path = tmp_path / "legacy.db"
    with sqlite3.connect(path) as db:
        db.execute(
            "CREATE TABLE requests (id TEXT PRIMARY KEY, month TEXT NOT NULL, reserved INTEGER NOT NULL, spent INTEGER)"
        )
        db.executemany(
            "INSERT INTO requests VALUES (?, '2026-11', 10, ?)",
            [("valid", 9), ("invalid", -1)],
        )
    db.close()
    with pytest.raises(sqlite3.IntegrityError):
        Store(path)


def test_invalid_charge_cannot_reduce_outstanding_balance(tmp_path):
    store = Store(tmp_path / "shared.db", cap=100)
    store.reserve("pending", 40, "2026-11")
    with pytest.raises(sqlite3.IntegrityError), store.connection() as db:
        db.execute("UPDATE requests SET spent=-1 WHERE id='pending'")
    assert store.budget("2026-11")["available"] == 60
