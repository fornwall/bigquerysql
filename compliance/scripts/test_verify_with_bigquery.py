from pathlib import Path
import tempfile
import unittest
from unittest import mock

import verify_with_bigquery as verifier

oracle = verifier.oracle


class Answers(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.path = Path(directory.name) / "rows.tsv"
        self.cache = oracle.Cache(Path(directory.name) / "cache.jsonl")
        self.addCleanup(self.cache.close)
        self.addCleanup(oracle.use_project, oracle.PROJECT)
        oracle.use_project("smallquery-billing")
        no_network = mock.patch.object(oracle, "post", side_effect=RuntimeError("HTTP 503"))
        no_network.start()
        self.addCleanup(no_network.stop)

    def answer(self, sql, reply, probed, date="2026-08-01T12:00:00+00:00"):
        for text, answer in ((sql, reply), (sql + " @@@@", probed)):
            self.cache.put("dry", "", text, answer)
            self.cache.fetched[("dry", oracle.PROJECT, "", text)] = date
        return verifier.answers([("case", sql)], self.cache, "token")[0]

    def test_an_error_after_the_parser_is_acceptance(self):
        probed = 'Syntax error: Expected end of input but got "@@" at [1:16]'
        answer = self.answer("SELECT missing", "Unrecognized name: missing at [1:8]", probed)
        self.assertEqual(answer, ("ACCEPTS", "smallquery-billing 2026-08-01"))

    def test_a_syntax_error_is_the_answer(self):
        reply = "Syntax error: Unexpected keyword FROM at [1:8]"
        answer = self.answer("SELECT FROM", reply, reply, date=None)
        error = "ERROR: Syntax error: Unexpected keyword FROM [at 1:8]"
        self.assertEqual(answer, (error, "smallquery-billing undated"))

    def test_a_reply_that_is_not_about_the_parser_is_refused(self):
        for reply in ("Billing has not been enabled", "Service temporarily unavailable"):
            with self.assertRaisesRegex(ValueError, "shows nothing about the parser"):
                self.answer("SELECT 1", reply, reply)

    def test_a_transport_failure_is_no_answer(self):
        with self.assertRaisesRegex(RuntimeError, "HTTP 503"):
            verifier.answers([("case", "SELECT 1")], self.cache, "token")
        self.assertEqual(self.cache.entries, {})

    def test_malformed_and_repeated_rows_are_refused(self):
        self.path.write_text("# header\n\na\tSELECT 1\\n\n")
        self.assertEqual(verifier.read_rows(self.path, 2), {"a": ["SELECT 1\\n"]})
        for contents in ("one\n", "a\tb\tc\n", "\tSELECT 1\n", "a\tb\na\tc\n"):
            self.path.write_text(contents)
            with self.assertRaisesRegex(ValueError, "rows.tsv:[12]:"):
                verifier.read_rows(self.path, 2)


if __name__ == "__main__":
    unittest.main()
