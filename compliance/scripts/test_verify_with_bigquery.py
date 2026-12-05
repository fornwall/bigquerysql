import contextlib
import io
from pathlib import Path
import sys
import tempfile
import unittest
from unittest import mock

import verify_with_bigquery as verifier

oracle = verifier.oracle


class CachedParserEvidence(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory()
        self.addCleanup(self.directory.cleanup)
        self.cache = oracle.Cache(Path(self.directory.name) / "cache.jsonl")
        self.addCleanup(self.cache.close)
        self.addCleanup(oracle.use_project, oracle.PROJECT)
        oracle.use_project("smallquery-billing")
        no_network = mock.patch.object(oracle, "post", side_effect=AssertionError("network request"))
        self.post = no_network.start()
        self.addCleanup(no_network.stop)

    def cache_reply(self, sql, reply):
        self.cache.put("dry", "", sql, reply)
        self.cache.fetched[("dry", oracle.PROJECT, "", sql)] = "2026-08-01T12:00:00+00:00"

    def test_cached_analyzer_error_proves_parser_acceptance_and_keeps_observation_date(self):
        sql = "SELECT missing"
        self.cache_reply(sql, "Unrecognized name: missing at [1:8]")
        self.cache_reply(sql + " @@@@", 'Syntax error: Expected end of input but got "@@" at [1:16]')
        result = verifier.probe_rows([("case", sql)], self.cache, "token")
        self.assertEqual(result[0][0], "ACCEPTS")
        self.assertIn("[project=smallquery-billing; dry_run=true; observed=2026-08-01]", result[0][1])

    def test_cached_syntax_error_remains_a_rejection(self):
        sql = "SELECT FROM"
        reply = "Syntax error: Unexpected keyword FROM at [1:8]"
        self.cache_reply(sql, reply)
        self.cache_reply(sql + " @@@@", reply)
        result = verifier.probe_rows([("case", sql)], self.cache, "token")
        self.assertEqual(result[0][0], "ERROR: Syntax error: Unexpected keyword FROM [at 1:8]")

    def test_cached_account_failures_cannot_be_parser_evidence(self):
        self.cache_reply("SELECT 1", "Billing has not been enabled")
        self.cache_reply("SELECT 1 @@@@", "Billing has not been enabled")
        with self.assertRaisesRegex(ValueError, "no parser evidence"):
            verifier.probe_rows([("case", "SELECT 1")], self.cache, "token")

    def test_unpositioned_replies_are_inconclusive_and_undated_cache_rows_remain_undated(self):
        for sql in ("SELECT 1", "SELECT 1 @@@@"):
            self.cache_reply(sql, "Service temporarily unavailable")
            self.cache.fetched[("dry", oracle.PROJECT, "", sql)] = None
        result = verifier.probe_rows([("case", "SELECT 1")], self.cache, "token")
        self.assertEqual(result[0][0], "UNCONFIRMED")
        self.assertIn("observed=undated]", result[0][1])

    def test_a_transport_failure_stops_the_probe_and_caches_nothing(self):
        self.post.side_effect = RuntimeError("HTTP 503")
        with self.assertRaisesRegex(RuntimeError, "HTTP 503"):
            verifier.probe_rows([("case", "SELECT 1")], self.cache, "token")
        self.assertEqual(self.cache.entries, {})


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
        cache = Path(self.directory.name) / "cache.jsonl"
        argv = ["verify_with_bigquery.py", str(self.path), "--cache", str(cache)]
        self.addCleanup(oracle.use_project, oracle.PROJECT)
        with mock.patch.object(sys, "argv", argv), contextlib.redirect_stderr(io.StringIO()):
            with mock.patch.object(oracle, "access_token") as token:
                if results is None:
                    token.side_effect = AssertionError("no credentials may be asked for")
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
