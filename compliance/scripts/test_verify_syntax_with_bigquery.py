import os
import stat
import tempfile
import unittest
from unittest import mock

import verify_syntax_with_bigquery as verifier


class LedgerWriteTests(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory()
        self.addCleanup(self.directory.cleanup)
        self.path = os.path.join(self.directory.name, "ledger.txt")
        self.golden = verifier.parser_verifier

    def write_ledger(self, rows):
        self.golden.write_ledger(
            rows,
            path=self.path,
            header=verifier.HEADER,
            temporary_prefix=".test-ledger.",
        )

    def test_success_preserves_format_order_mode_and_readback(self):
        with open(self.path, "w") as f:
            f.write("old contents\n")
        os.chmod(self.path, 0o640)
        rows = {
            "z": "z\tACCEPTS\tz evidence",
            "a": "a\tERROR: a\ta evidence",
        }

        self.write_ledger(rows)

        with open(self.path) as f:
            self.assertEqual(
                f.read(),
                verifier.HEADER
                + "a\tERROR: a\ta evidence\n"
                + "z\tACCEPTS\tz evidence\n",
            )
        self.assertEqual(stat.S_IMODE(os.stat(self.path).st_mode), 0o640)
        self.assertEqual(self.golden.read_ledger(self.path), rows)

    def test_replace_failure_preserves_the_ledger_and_removes_the_temporary(self):
        original = b"settled evidence\n"
        with open(self.path, "wb") as f:
            f.write(original)
        os.chmod(self.path, 0o640)

        with mock.patch.object(self.golden.os, "replace", side_effect=OSError("injected")):
            with self.assertRaisesRegex(OSError, "injected"):
                self.write_ledger({"new": "new\tACCEPTS\tevidence"})

        with open(self.path, "rb") as f:
            self.assertEqual(f.read(), original)
        self.assertEqual(stat.S_IMODE(os.stat(self.path).st_mode), 0o640)
        self.assertEqual(os.listdir(self.directory.name), ["ledger.txt"])


if __name__ == "__main__":
    unittest.main()
