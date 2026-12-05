"""Offline tests for benchmark sample collection and reporting."""

import contextlib
import importlib.util
import io
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch


def load_script(name):
    spec = importlib.util.spec_from_file_location(
        name.replace("-", "_"), Path(__file__).with_name(f"{name}.py")
    )
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


runner = load_script("linux-benchmark-ab")
report = load_script("linux-benchmark-report")


class CollectionTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.output = Path(directory.name) / "results.json"
        self.binary = Path(__file__).resolve()

    def test_invalid_rounds_and_names_do_not_start_measurements(self):
        for rounds, names in [
            ("0", ["base", "change"]),
            ("-1", ["base", "change"]),
            ("2", ["base", "base"]),
            ("2", ["", "change"]),
        ]:
            with (
                self.subTest(rounds=rounds, names=names),
                patch.object(runner, "measure") as measure,
                contextlib.redirect_stderr(io.StringIO()),
                self.assertRaises(SystemExit) as stopped,
            ):
                runner.main([
                    rounds, str(self.output),
                    *(f"{name}={self.binary}" for name in names),
                ])
            self.assertEqual(stopped.exception.code, 2)
            measure.assert_not_called()
            self.assertFalse(self.output.exists())

    def test_workload_change_preserves_last_complete_round(self):
        with (
            patch.object(runner, "measure", side_effect=[
                {"select": 10}, {"select": 11}, {"other": 12},
            ]),
            contextlib.redirect_stdout(io.StringIO()),
            self.assertRaisesRegex(SystemExit, "workloads changed"),
        ):
            runner.main([
                "2", str(self.output), f"base={self.binary}", f"change={self.binary}",
            ])
        self.assertEqual(json.loads(self.output.read_text()), {
            "base": [{"select": 10}], "change": [{"select": 11}],
        })

    def test_quoted_arguments_are_forwarded_without_splitting(self):
        with (
            patch.object(runner, "measure", return_value={"select": 10}) as measure,
            contextlib.redirect_stdout(io.StringIO()),
        ):
            runner.main([
                "2", str(self.output), f"base={self.binary}", f"base_aa={self.binary}",
                "--args=--only 'select with spaces'",
            ])
        self.assertEqual(measure.call_count, 4)
        for call in measure.call_args_list:
            self.assertEqual(call.args, (str(self.binary), ["--only", "select with spaces"]))


class ReportTests(unittest.TestCase):
    def test_extra_rounds_are_rejected_before_resampling(self):
        with self.assertRaisesRegex(ValueError, "3 rounds; expected 2"):
            report.validate_data({
                "base": [{"select": 10}, {"select": 20}],
                "change": [{"select": 11}, {"select": 22}, {"select": 33}],
            })

    def test_extra_workloads_are_not_silently_ignored(self):
        with self.assertRaisesRegex(ValueError, "different workloads"):
            report.validate_data({
                "base": [{"select": 10}, {"select": 20}],
                "change": [{"select": 11, "join": 12}, {"select": 22, "join": 24}],
            })

    def test_missing_and_invalid_measurements_are_rejected(self):
        invalid_samples = [[], [{}], [{}, {}], [None, None]]
        invalid_samples.extend(
            [{"select": value}] * 2
            for value in (0, -1, float("inf"), float("nan"), True, "10")
        )
        for samples in invalid_samples:
            with self.subTest(samples=samples), self.assertRaises(ValueError):
                report.validate_data({"base": samples, "change": samples})

    def test_paired_report_keeps_known_proportional_difference(self):
        data = {
            "base": [{"select": 10}, {"select": 20}],
            "change": [{"select": 11}, {"select": 22}],
            "base_aa": [{"select": 10}, {"select": 20}],
        }
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "results.json"
            path.write_text(json.dumps(data))
            output = io.StringIO()
            with (
                contextlib.redirect_stdout(output),
                patch.object(report, "BOOTSTRAP_SAMPLES", 40),
            ):
                report.main([str(path)])
        self.assertIn("2 interleaved rounds, 3 arms: base, change, base_aa", output.getvalue())
        self.assertIn("+10.00% [+10.00, +10.00]", output.getvalue())
        self.assertIn("+0.00% [+0.00, +0.00]", output.getvalue())


if __name__ == "__main__":
    unittest.main()
