"""Offline tests for the embedded network data helper."""
import runpy
import unittest
from pathlib import Path

helper = runpy.run_path(str(Path(__file__).resolve().parents[1] / "src/apps/remote.py"))
statement = helper["statement"]


class Statements(unittest.TestCase):
    def test_simple_select(self):
        for kind in ("postgres", "mysql"):
            for sql in ("DELETE FROM demo", "SELECT 1; UPDATE demo SET id=2", "SELECT 1;;"):
                with self.assertRaises(ValueError):
                    statement(kind, dict(action="query", value=sql))
            self.assertEqual(statement(kind, dict(action="query", value=" Select 42; ")),
                             ("Select 42", None))

    def test_identifiers(self):
        for kind, quote in (("postgres", '"'), ("mysql", chr(96))):
            request = dict(action="preview", schema="a b", value="a" + quote + "b")
            query, params = statement(kind, request)
            self.assertEqual(query, f"SELECT * FROM {quote}a b{quote}.{quote}a{quote*2}b{quote} LIMIT 1000")
            self.assertIsNone(params)
            request["action"] = "columns"
            query, params = statement(kind, request)
            self.assertNotIn(request["value"], query)
            self.assertEqual(params, (request["schema"], request["value"]))

    def test_catalog_scope(self):
        self.assertIn("pg_catalog", statement("postgres", dict(action="tables"))[0])
        self.assertIn("DATABASE()", statement("mysql", dict(action="tables"))[0])


if __name__ == "__main__":
    unittest.main()
