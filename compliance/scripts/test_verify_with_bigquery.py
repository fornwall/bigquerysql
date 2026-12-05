import contextlib
import io
from pathlib import Path
import sys
import tempfile
import unittest
from unittest import mock

import verify_with_bigquery as verifier


class CachedParserEvidence(unittest.TestCase):
    def setUp(self):
        self.oracle = verifier.load_oracle()
        self.directory = tempfile.TemporaryDirectory()
        self.addCleanup(self.directory.cleanup)
        self.cache = self.oracle.Cache(Path(self.directory.name) / "cache.jsonl")
        self.addCleanup(self.cache.close)
        self.oracle.use_project("smallquery-billing")

    def cache_reply(self, sql, reply):
        self.cache.put("dry", "", sql, reply)
        self.cache.fetched[("dry", self.oracle.PROJECT, "", sql)] = "2026-08-01T12:00:00+00:00"

    def test_cached_analyzer_error_proves_parser_acceptance_and_keeps_observation_date(self):
        sql = "SELECT missing"
        self.cache_reply(sql, "Unrecognized name: missing at [1:8]")
        self.cache_reply(sql + " @@@@", 'Syntax error: Expected end of input but got "@@" at [1:16]')
        original = self.oracle.vq.dry_run
        with mock.patch.object(self.oracle, "post", side_effect=AssertionError("network request")):
            result = verifier.probe_rows([("case", sql)], self.oracle, self.cache, "token")
        self.assertEqual(result[0][0], "ACCEPTS")
        self.assertIn("[project=smallquery-billing; dry_run=true; observed=2026-08-01]", result[0][1])
        self.assertIs(self.oracle.vq.dry_run, original)

    def test_cached_syntax_error_remains_a_rejection(self):
        sql = "SELECT FROM"
        reply = "Syntax error: Unexpected keyword FROM at [1:8]"
        self.cache_reply(sql, reply)
        self.cache_reply(sql + " @@@@", reply)
        result = verifier.probe_rows([("case", sql)], self.oracle, self.cache, "token")
        self.assertEqual(result[0][0], "ERROR: Syntax error: Unexpected keyword FROM [at 1:8]")

    def test_cached_account_failures_cannot_be_parser_evidence(self):
        self.cache_reply("SELECT 1", "Billing has not been enabled")
        self.cache_reply("SELECT 1 @@@@", "Billing has not been enabled")
        with self.assertRaisesRegex(ValueError, "no parser evidence"):
            verifier.probe_rows([("case", "SELECT 1")], self.oracle, self.cache, "token")

    def test_unpositioned_replies_are_inconclusive_and_undated_cache_rows_remain_undated(self):
        for sql in ("SELECT 1", "SELECT 1 @@@@"):
            self.cache_reply(sql, "Service temporarily unavailable")
            self.cache.fetched[("dry", self.oracle.PROJECT, "", sql)] = None
        result = verifier.probe_rows([("case", "SELECT 1")], self.oracle, self.cache, "token")
        self.assertEqual(result[0][0], "UNCONFIRMED")
        self.assertIn("observed=undated]", result[0][1])

    def test_failed_probe_restores_the_oracle_transport(self):
        original = self.oracle.vq.dry_run
        with mock.patch.object(self.oracle, "post", side_effect=RuntimeError("HTTP 503")):
            with self.assertRaisesRegex(RuntimeError, "HTTP 503"):
                verifier.probe_rows([("case", "SELECT 1")], self.oracle, self.cache, "token")
        self.assertIs(self.oracle.vq.dry_run, original)


class LedgerInputs(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory()
        self.addCleanup(self.directory.cleanup)
        self.path = Path(self.directory.name) / "input.tsv"

    def test_unreadable_and_duplicate_input_rows_are_refused(self):
        for contents in ("missing columns\n", "case\tSELECT 1\ncase\tSELECT 2\n", "\tSELECT 1\n"):
            with self.subTest(contents=contents):
                self.path.write_text(contents)
                with self.assertRaisesRegex(ValueError, "input.tsv:[12]:"):
                    verifier.read_input(self.path)

    def test_parser_export_and_manual_rows_decode_sql_without_changing_it(self):
        self.path.write_text("a\tTODO(unverified):\told output\tSELECT 1\\n\nb\tSELECT 'é'\n")
        self.assertEqual(verifier.read_input(self.path), [("a", "SELECT 1\n"), ("b", "SELECT 'é'")])

    def test_malformed_or_duplicate_ledger_rows_are_not_silently_overwritten(self):
        for contents in ("a\tACCEPTS\n", "a\tACCEPTS\tx\na\tACCEPTS\ty\n"):
            self.path.write_text(contents)
            with self.assertRaises(ValueError):
                verifier.read_ledger(self.path)

    def run_cli(self, contents, ledger, results=None):
        self.path.write_text(contents)
        argv = ["verify_with_bigquery.py", str(self.path)]
        with mock.patch.object(sys, "argv", argv), contextlib.redirect_stderr(io.StringIO()):
            with mock.patch.object(verifier, "load_oracle") as load:
                if results is None:
                    load.side_effect = AssertionError("oracle must not be loaded")
                with mock.patch.object(verifier, "probe_rows", return_value=results):
                    verifier.verify_ledger(ledger, "# ledger\n")

    def test_empty_export_needs_no_credentials_and_does_not_create_a_ledger(self):
        ledger = Path(self.directory.name) / "ledger.tsv"
        self.run_cli("# no pending cases\n", ledger)
        self.assertFalse(ledger.exists())

    def test_inconclusive_reprobe_keeps_committed_evidence(self):
        ledger = Path(self.directory.name) / "ledger.tsv"
        original = "a\tACCEPTS\tmeasured evidence\n"
        ledger.write_text(original)
        with self.assertRaises(SystemExit):
            self.run_cli("a\tSELECT 1\n", ledger, [("UNCONFIRMED", "inconclusive")])
        self.assertEqual(ledger.read_text(), original)


if __name__ == "__main__":
    unittest.main()
