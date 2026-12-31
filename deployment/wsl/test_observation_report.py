"""Exercise report semantics without Docker or a running server."""

import json
import sqlite3
import unittest
from pathlib import Path
from runpy import run_path

report = run_path(str(Path(__file__).with_name("observation_report.py")))["report"]


class ObservationReport(unittest.TestCase):
    def test_segment_gaps_and_failures(self):
        db = sqlite3.connect(":memory:")
        self.addCleanup(db.close)
        db.executescript("""
            CREATE TABLE window(version,start,stop,replay);
            INSERT INTO window VALUES(1,1000,1180,0);
            CREATE TABLE samples(slot,data);
            CREATE TABLE calls(spent);
        """)
        initial = report(db, 999)
        self.assertIsNone(initial["archive"])
        self.assertFalse(initial["complete"])
        brain = {
            "id": "id",
            "image": "img",
            "revision": "rev",
            "boot": "first",
            "health": "healthy",
        }
        data = {
            "errors": {},
            "services": {"brain": brain},
            "snapshot": {"matches": True, "ledger_ok": True, "old_pending": 0},
        }

        def insert(slot, row):
            db.execute("INSERT INTO samples VALUES(?,?)", (slot, json.dumps(row)))

        insert(1000, data)
        insert(1120, data)
        insert(1180, data)
        gapped = report(db, 1192)
        self.assertEqual(gapped["gaps"], [[1060, 1120]])
        self.assertFalse(gapped["complete"])
        self.assertEqual(len(gapped["segments"]), 2)
        brain["boot"] = "second"
        insert(1060, data)
        full = report(db, 1192)
        self.assertTrue(full["complete"])
        self.assertEqual(len(full["segments"]), 3)
        db.execute("UPDATE window SET replay=1")
        self.assertFalse(report(db, 1192)["complete"])
        db.execute("UPDATE window SET replay=0")
        db.execute("DELETE FROM samples WHERE slot=1180")
        insert(1180, {"errors": {"saved": "unavailable"}})
        partial = report(db, 1192)
        self.assertFalse(partial["complete"])
        self.assertEqual(partial["last_slot"], 1180)
        self.assertEqual(partial["errors"], {"saved": 1})


if __name__ == "__main__":
    unittest.main()
