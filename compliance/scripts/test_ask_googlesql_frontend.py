import time
import unittest
from unittest.mock import mock_open, patch

import ask_googlesql_frontend as sweep


class ReadLedgerTests(unittest.TestCase):
    def test_duplicate_case_keys_are_rejected_even_with_identical_trees(self):
        for tree in ["first", "second"]:
            ledger = f"a\tfirst\tstatement\na\t{tree}\tstatement\n"
            with self.subTest(tree=tree), patch("builtins.open", mock_open(read_data=ledger)):
                with self.assertRaisesRegex(SystemExit, "duplicate case key"):
                    sweep.read_ledger()

    def test_duplicate_request_headers_are_rejected_even_with_identical_shapes(self):
        for shape in ["first", "second"]:
            ledger = f"{sweep.REQUEST_HEADER}first\n{sweep.REQUEST_HEADER}{shape}\n"
            with self.subTest(shape=shape), patch("builtins.open", mock_open(read_data=ledger)):
                with self.assertRaisesRegex(SystemExit, "duplicate request header"):
                    sweep.read_ledger()


class StaleMergeTests(unittest.TestCase):
    def test_the_same_question_merges(self):
        self.assertIsNone(sweep.refuse_stale_merge({"a": ("t", "r")}, "shape", "shape"))

    def test_no_committed_rows_merges_whatever_the_shape(self):
        self.assertIsNone(sweep.refuse_stale_merge({}, "older shape", "shape"))

    def test_a_different_question_refuses_naming_both_shapes(self):
        with self.assertRaises(SystemExit) as raised:
            sweep.refuse_stale_merge({"a": ("t", "r")}, "older shape", "newer shape")
        message = str(raised.exception)
        self.assertIn("recorded under a different question", message)
        self.assertIn("older shape", message)
        self.assertIn("newer shape", message)

    def test_rows_with_no_header_line_refuse(self):
        with self.assertRaises(SystemExit) as raised:
            sweep.refuse_stale_merge({"a": ("t", "r")}, None, "shape")
        self.assertIn("carry no", str(raised.exception))
        self.assertIn(sweep.REQUEST_HEADER.strip(), str(raised.exception))


class UnsettledCommittedRowTests(unittest.TestCase):
    def test_a_re_answered_row_is_settled(self):
        self.assertEqual(
            sweep.unsettled_committed_rows({"a": 1}, {"a": ("tree", "root")}, {}),
            [],
        )

    def test_a_row_the_input_does_not_mention_is_unsettled(self):
        self.assertEqual(
            sweep.unsettled_committed_rows({"a": 1}, {}, {}),
            [("a", "this input does not mention it")],
        )

    def test_a_newly_refused_row_is_unsettled_and_carries_the_refusal(self):
        unsettled = sweep.unsettled_committed_rows(
            {"a": 1}, {"a": ("tree", "root")}, {"a": "no tree for that"}
        )
        self.assertEqual(len(unsettled), 1)
        key, why = unsettled[0]
        self.assertEqual(key, "a")
        self.assertIn("no tree for that", why)
        self.assertIn(sweep.EXE, why)

    def test_refusal_wins_over_not_being_mentioned(self):
        self.assertEqual(
            sweep.unsettled_committed_rows({"a": 1}, {}, {"a": "refused"}),
            [("a", f"{sweep.EXE} now refuses it: refused")],
        )


class RefuseToWriteTests(unittest.TestCase):
    def test_it_names_each_unsettled_row_and_leaves_the_ledger_alone(self):
        with self.assertRaises(SystemExit) as raised:
            sweep.refuse_to_write([("a", "why a"), ("b", "why b")])
        message = str(raised.exception)
        self.assertIn("refusing to write: 2 committed row(s)", message)
        self.assertIn("why a", message)
        self.assertIn("why b", message)
        self.assertIn("is untouched", message)
        self.assertNotIn("and 0 more", message)

    def test_it_lists_ten_rows_and_counts_the_rest(self):
        with self.assertRaises(SystemExit) as raised:
            sweep.refuse_to_write([(f"k{i}", f"why {i}") for i in range(13)])
        message = str(raised.exception)
        self.assertIn("k9", message)
        self.assertNotIn("k10", message)
        self.assertIn("... and 3 more", message)


class ReadAnswersTests(unittest.TestCase):
    def test_trees_and_refusals_are_read_by_key(self):
        trees, refused = sweep.read_answers(
            ["a\tstatement\tTREE\tQueryStmt\\n  +-x", "b\tscript\tREFUSED\tERROR: no"],
            ["a", "b"],
        )
        self.assertEqual(trees, {"a": ("QueryStmt\\n  +-x", "statement")})
        self.assertEqual(refused, {"b": "ERROR: no"})

    def test_an_unasked_key_stops_the_sweep(self):
        with self.assertRaises(SystemExit) as raised:
            sweep.read_answers(["z\tstatement\tTREE\tt"], ["a"])
        self.assertIn("never asked", str(raised.exception))

    def test_a_key_answered_twice_stops_the_sweep(self):
        with self.assertRaises(SystemExit) as raised:
            sweep.read_answers(["a\tstatement\tTREE\tt", "a\tstatement\tREFUSED\te"], ["a"])
        self.assertIn("twice", str(raised.exception))

    def test_an_unanswered_key_is_named_and_the_ledger_left_alone(self):
        with self.assertRaises(SystemExit) as raised:
            sweep.read_answers(["a\tstatement\tTREE\tt"], ["a", "b"])
        message = str(raised.exception)
        self.assertIn("1 of the 2", message)
        self.assertIn("  b\n", message)
        self.assertIn("is untouched", message)

    def test_a_line_that_is_not_an_answer_stops_the_sweep(self):
        for line in ["a\tstatement\tTREE", "a\tstatement\tPARSES\tt"]:
            with self.assertRaises(SystemExit) as raised:
                sweep.read_answers([line], ["a"])
            self.assertIn("not an answer", str(raised.exception))


class BoundedStdoutTests(unittest.TestCase):
    def test_a_finished_command_answers_its_stdout(self):
        self.assertEqual(sweep.bounded_stdout(["sh", "-c", "echo answered"], 10), "answered\n")

    def test_a_failed_command_answers_none(self):
        self.assertIsNone(sweep.bounded_stdout(["sh", "-c", "exit 3"], 10))

    def test_a_stalled_command_is_killed_with_its_children(self):
        started = time.monotonic()
        with self.assertRaises(SystemExit) as raised:
            sweep.bounded_stdout(["sh", "-c", "sleep 60 & sleep 60; wait"], 0.5)
        self.assertLess(time.monotonic() - started, 30)
        self.assertIn("was killed", str(raised.exception))
        self.assertIn("is untouched", str(raised.exception))


if __name__ == "__main__":
    unittest.main()
