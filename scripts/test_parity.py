"""Unit tests for scripts/parity.py. Run: python3 -I scripts/test_parity.py"""

import importlib.util
import os
import tempfile
import unittest

_here = os.path.dirname(os.path.abspath(__file__))
_spec = importlib.util.spec_from_file_location("parity", os.path.join(_here, "parity.py"))
parity = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(parity)


def go(pkg, test, tag_only="0", constraint="-", file="engine/x/x_test.go", line="3", kind="Test"):
    return dict(package=pkg, test=test, kind=kind, file=file, line=line, tag_only=tag_only, constraint=constraint)


def row(pkg="p", test="TestA", status="open", rust="", behaviour="", reason="", file="engine/x/x_test.go:3", kind="Test"):
    return dict(package=pkg, test=test, kind=kind, file=file, behaviour=behaviour,
                status=status, rust_tests=rust, reason=reason)


class CheckTests(unittest.TestCase):
    def v(self, rows, gos=None, cargo=None):
        gos = gos if gos is not None else [go(r["package"], r["test"]) for r in rows]
        return parity.check(rows, gos, cargo)

    def test_all_open_passes(self):
        self.assertEqual(self.v([row(), row(test="TestB")]), [])

    def test_missing_row(self):
        out = parity.check([row()], [go("p", "TestA"), go("p", "TestB")])
        self.assertEqual(len(out), 1)
        self.assertIn("TestB", out[0])

    def test_removed_row(self):
        out = self.v([row(file=parity.REMOVED)], [])
        self.assertTrue(any("no longer exists" in x for x in out))

    def test_duplicate_row(self):
        self.assertTrue(any("duplicate" in x for x in self.v([row(), row()], [go("p", "TestA")])))

    def test_bad_status(self):
        self.assertTrue(any("status" in x for x in self.v([row(status="done")])))

    def test_ported_needs_ids(self):
        self.assertTrue(any("rust_tests" in x for x in self.v([row(status="ported")])))

    def test_ported_ids_must_exist(self):
        r = row(status="ported", rust="a::b, c::d")
        self.assertEqual(self.v([r], cargo={"a::b", "c::d"}), [])
        out = self.v([r], cargo={"a::b"})
        self.assertEqual(len(out), 1)
        self.assertIn("c::d", out[0])

    def test_ids_not_checked_without_cargo(self):
        self.assertEqual(self.v([row(status="ported", rust="nope")], cargo=None), [])

    def test_covered_needs_ids_and_behaviour(self):
        out = self.v([row(status="covered-by-another-test")])
        self.assertEqual(len(out), 2)
        ok = row(status="covered-by-another-test", rust="a::b", behaviour="rejects a bad Host")
        self.assertEqual(self.v([ok], cargo={"a::b"}), [])
        out = self.v([row(status="covered-by-another-test", rust="a::b")], cargo={"a::b"})
        self.assertTrue(any("behaviour" in x for x in out))

    def test_inapplicable_reason(self):
        self.assertTrue(any("reason" in x for x in self.v([row(status="inapplicable")])))
        self.assertTrue(any("reason" in x for x in self.v([row(status="inapplicable", reason="because")])))
        self.assertTrue(any("reason" in x for x in self.v([row(status="inapplicable", reason="hint: tag-only")])))
        for reason in parity.REASONS:
            self.assertEqual(self.v([row(status="inapplicable", reason=reason)]), [])

    def test_inapplicable_no_ids(self):
        out = self.v([row(status="inapplicable", reason="benchmark", rust="a::b")])
        self.assertTrue(any("must not list" in x for x in out))

    def test_malformed(self):
        self.assertEqual(len(parity.check([], [], None, ["| a | b |"])), 1)


class SummaryTests(unittest.TestCase):
    def test_counts(self):
        rows = [row(), row(test="B", status="ported"), row(test="C", status="covered-by-another-test"),
                row(test="D", status="inapplicable"), row(pkg="q", test="E")]
        s = parity.summarize(rows)
        self.assertEqual(s["p"], dict(total=4, open=1, ported=1, covered=1, inapplicable=1))
        self.assertEqual(parity.totals(s)["total"], 5)


class SyncTests(unittest.TestCase):
    def test_merge_preserves_and_flags(self):
        with tempfile.TemporaryDirectory() as d:
            os.makedirs(os.path.join(d, "engine/x"))
            with open(os.path.join(d, "engine/x/x_test.go"), "w") as f:
                f.write("package x\n\n// TestA checks things.\n// More.\nfunc TestA(t *testing.T) {}\n")
            old = [row(test="TestA", status="ported", rust="a::b", behaviour="mine"),
                   row(test="TestGone", status="inapplicable", reason="benchmark")]
            gos = [go("p", "TestA", line="5"), go("p", "TestNew", line="5", tag_only="1", constraint="cgo")]
            rows = parity.merge(gos, old, d)
            by = {r["test"]: r for r in rows}
            self.assertEqual(by["TestA"]["status"], "ported")
            self.assertEqual(by["TestA"]["behaviour"], "mine")
            self.assertEqual(by["TestA"]["file"], "engine/x/x_test.go:5")
            self.assertEqual(by["TestNew"]["status"], "open")
            self.assertEqual(by["TestNew"]["behaviour"], "TestA checks things.")
            self.assertEqual(by["TestNew"]["reason"], "hint: tag-only; build: cgo")
            self.assertEqual(by["TestGone"]["file"], parity.REMOVED)
            self.assertEqual(by["TestGone"]["status"], "inapplicable")

    def test_render_parse_roundtrip(self):
        rows = [row(behaviour="a", reason="hint: tag-only"), row(test="TestB", status="ported", rust="x::y")]
        parsed, bad = parity.parse_ledger(parity.render(rows))
        self.assertEqual(bad, [])
        self.assertEqual(parsed, rows)

    def test_pipe_in_text_is_sanitised(self):
        self.assertNotIn("|", parity.clean("a | b"))


if __name__ == "__main__":
    unittest.main()
