import pathlib
import tempfile
import unittest
from unittest import mock

import ask_googlesql_frontend as script


class Answers(unittest.TestCase):
    def test_trees_are_added_and_errors_are_not(self):
        rows = {"a": "a\told\tstatement"}
        script.add_answers(rows, ["a", "b", "c"], ["a\tnew\tscript", "b\tA\\n  B\ttype", "c\tERROR: no\ttype"])
        self.assertEqual(rows, {"a": "a\tnew\tscript", "b": "b\tA\\n  B\ttype"})

    def test_a_missing_repeated_or_unasked_answer_stops_the_script(self):
        for answers in ([], ["a\tA\ttype"] * 2, ["z\tA\ttype"]):
            with self.assertRaisesRegex(SystemExit, "unchanged"):
                script.add_answers({}, ["a"], answers)

    def test_an_error_for_a_case_with_a_tree_stops_the_script(self):
        with self.assertRaisesRegex(SystemExit, "unchanged"):
            script.add_answers({"a": "a\tA\ttype"}, ["a"], ["a\tERROR: no\ttype"])


class CommittedRows(unittest.TestCase):
    def test_rows_must_answer_the_same_request(self):
        with tempfile.TemporaryDirectory() as directory:
            ledger = pathlib.Path(directory) / "trees.txt"
            with mock.patch.object(script, "LEDGER", ledger):
                self.assertEqual(script.committed_rows("# request"), {})
                ledger.write_text("# request\na\tA\ttype\n")
                self.assertEqual(script.committed_rows("# request"), {"a": "a\tA\ttype"})
                for contents in ("# other request\na\tA\ttype\n", "a\tA\ttype\n"):
                    ledger.write_text(contents)
                    with self.assertRaisesRegex(SystemExit, "another request"):
                        script.committed_rows("# request")


if __name__ == "__main__":
    unittest.main()
