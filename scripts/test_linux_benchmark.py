"""Offline tests of `linux-benchmark-ab.py`."""

import contextlib
import importlib.util
import io
from pathlib import Path
from types import SimpleNamespace
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_file_location("ab", Path(__file__).with_name("linux-benchmark-ab.py"))
ab = importlib.util.module_from_spec(spec)
spec.loader.exec_module(ab)


class Comparison(unittest.TestCase):
    def compare(self, *argv, ns=None, migrations="0"):
        """The binaries as they ran, and what is printed. A run takes the ns of its binary and round."""
        ran = []

        def run(command, **_):
            ran.append(command[1:])
            time = ns[command[1]][sum(before[0] == command[1] for before in ran) - 1]
            return SimpleNamespace(stdout=f"workload p5 p25 median\nselect 1 2 {time} 4\n",
                                   stderr=f"  {migrations}  cpu-migrations\n")

        out = io.StringIO()
        with (patch.object(ab.subprocess, "run", run), patch.object(ab, "RESAMPLES", 80),
              contextlib.redirect_stdout(out), contextlib.redirect_stderr(io.StringIO())):
            ab.main(argv)
        return ran, out.getvalue()

    def test_reports_a_proportional_change_of_paired_rounds_exactly(self):
        ran, out = self.compare("2", "base=b", "change=c", "--args=--only 'a b'", ns={"b": [10, 20], "c": [11, 22]})
        self.assertEqual(ran, [[binary, "--only", "a b"] for binary in ("b", "c", "c", "b")])
        self.assertRegex(out, r"select +15\.0 +\+10\.00% \[\+10\.00, \+10\.00\]")

    def test_a_run_that_moved_between_cpus_ends_the_comparison(self):
        with self.assertRaisesRegex(SystemExit, "void run"):
            self.compare("2", "base=b", "change=c", ns={"b": [10], "c": [11]}, migrations="1")

    def test_each_arm_takes_each_position(self):
        for count in (2, 3):
            orders = [ab.order(list(range(count)), index) for index in range(2 * count)]
            for position in zip(*orders):
                self.assertEqual(sorted(position), sorted(list(range(count)) * 2))

    def test_refuses_arms_of_one_name_and_uneven_rounds(self):
        for argv in (["2", "a=b", "a=c"], ["3", "a=b", "c=d"], ["0", "a=b", "c=d"], ["1", "a=b"]):
            with self.subTest(argv), self.assertRaises(SystemExit) as stopped:
                self.compare(*argv)
            self.assertEqual(stopped.exception.code, 2)


if __name__ == "__main__":
    unittest.main()
