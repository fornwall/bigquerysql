#!/usr/bin/env python3
"""What `bq_oracle.py` must not get wrong about the question it is asking.

    python3 -m unittest discover -s scripts -p 'test_*.py'

Nothing here touches the network: every reply is canned, either as the dry run
a verdict asks through or as a replaced transport.
"""

import contextlib
import email.parser
import email.policy
import io
import json
import os
import pathlib
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

import bq_oracle as oracle
import diff_signatures


class TransportFailuresAreNotEvidence(unittest.TestCase):
    def http_error(self, status, message, reason=None):
        error = {"message": message}
        if reason:
            error["errors"] = [{"reason": reason, "message": message}]
        payload = json.dumps({"error": error}).encode()
        return oracle.urllib.error.HTTPError("https://bigquery.googleapis.com", status, "", {}, io.BytesIO(payload))

    def test_infrastructure_failures_are_neither_semantic_errors_nor_cache_entries(self):
        for status in (401, 403, 408, 429, 500, 503):
            with self.subTest(status=status), tempfile.TemporaryDirectory() as directory:
                cache = oracle.Cache(os.path.join(directory, "cache.jsonl"))
                self.addCleanup(cache.close)
                error = self.http_error(status, "service unavailable")
                with mock.patch.object(oracle.urllib.request, "urlopen", side_effect=error):
                    with self.assertRaisesRegex(RuntimeError, f"HTTP {status}"):
                        oracle.make_cached_dry_run("token", cache, "")("SELECT 1")
                self.assertEqual(cache.entries, {})

    def test_query_and_missing_table_errors_remain_available(self):
        for status, message in ((400, "Syntax error at [1:8]"), (404, "Table not found")):
            with self.subTest(status=status):
                error = self.http_error(status, message)
                with mock.patch.object(oracle.urllib.request, "urlopen", side_effect=error):
                    self.assertEqual(oracle.post("token", "SELECT 1", True, ""), (message, None, None))

    def test_unreadable_error_response_cannot_become_an_expected_error(self):
        for payload in (
            b"gateway error", b"{}", b'{"error":{"message":null}}',
            b'{"error":{"message":"bad response","errors":["bad"]}}',
        ):
            error = oracle.urllib.error.HTTPError("https://bigquery.googleapis.com", 400, "", {}, io.BytesIO(payload))
            with mock.patch.object(oracle.urllib.request, "urlopen", side_effect=error):
                with self.assertRaisesRegex(RuntimeError, "HTTP 400 without"):
                    oracle.post("token", "SELECT 1", True, "")

    def test_http_400_job_infrastructure_errors_are_not_cached_as_semantic_failures(self):
        for reason in ("jobBackendError", "jobInternalError", "jobRateLimitExceeded", "timeout"):
            with self.subTest(reason=reason), tempfile.TemporaryDirectory() as directory:
                cache = oracle.Cache(os.path.join(directory, "cache.jsonl"))
                self.addCleanup(cache.close)
                error = self.http_error(400, "request failed", reason)
                with mock.patch.object(oracle.urllib.request, "urlopen", side_effect=error):
                    with self.assertRaisesRegex(RuntimeError, reason):
                        oracle.make_real_verdict(cache, "")("token", "SELECT 1")
                self.assertEqual(cache.entries, {})


class ExecutedResultsMustBeComplete(unittest.TestCase):
    JOB = {"projectId": "project", "jobId": "job-id", "location": "EU"}

    def test_incomplete_pages_and_error_arrays_never_enter_the_result_cache(self):
        cases = [
            ({"jobComplete": False}, "has not completed"),
            ({}, "has not completed"),
            ({"jobComplete": True, "pageToken": "next", "rows": [{"f": [{"v": "1"}]}]}, "more result pages"),
            ({"jobComplete": True, "errors": [{"reason": "backendError", "message": "retry"}]}, "errors or warnings"),
            ({"jobComplete": True, "errors": [{"reason": "invalidQuery", "message": "warning"}]}, "errors or warnings"),
        ]
        for payload, message in cases:
            with self.subTest(payload=payload), tempfile.TemporaryDirectory() as directory:
                cache = oracle.Cache(os.path.join(directory, "cache.jsonl"))
                self.addCleanup(cache.close)
                response = io.BytesIO(json.dumps({**payload, "jobReference": self.JOB}).encode())
                with mock.patch.object(oracle.urllib.request, "urlopen", return_value=response):
                    with self.assertRaisesRegex(RuntimeError, message) as raised:
                        oracle.make_real_verdict(cache, "")("token", "SELECT 1")
                self.assertIn('"jobId": "job-id"', str(raised.exception))
                self.assertIn('"location": "EU"', str(raised.exception))
                self.assertEqual(cache.entries, {})

    def test_completed_rows_empty_results_and_dml_are_preserved(self):
        for payload, expected in [
            ({"rows": [{"f": [{"v": "1"}, {"v": None}]}]}, (None, [["1", None]], None)),
            ({"totalRows": "0"}, (None, [], None)),
            ({"numDmlAffectedRows": "3"}, (None, [], "3")),
        ]:
            with self.subTest(payload=payload):
                response = io.BytesIO(json.dumps({"jobComplete": True, **payload}).encode())
                with mock.patch.object(oracle.urllib.request, "urlopen", return_value=response):
                    self.assertEqual(oracle.post("token", "SELECT 1", False, ""), expected)


class CaseFileIsTheStatement(unittest.TestCase):
    """The bytes on the line are the bytes asked about."""

    def cases(self, text):
        with tempfile.TemporaryDirectory() as directory:
            path = os.path.join(directory, "cases.txt")
            with open(path, "w") as f:
                f.write(text)
            return oracle.read_cases(path)

    def test_a_backslash_in_a_string_literal_reaches_the_service_unchanged(self):
        lines = [
            r"SELECT NET.IP_FROM_STRING('1.2.3.4\x00zz')",
            r"SELECT '\n'",
            r"SELECT '\\'",
            r"SELECT '\q'",
            r"SELECT FORMAT('%t', b'\x00')",
        ]
        self.assertEqual(self.cases("\n".join(lines) + "\n"), lines)

    def test_comments_and_blank_lines_are_skipped_and_tabs_survive(self):
        self.assertEqual(
            self.cases("# a comment\n\n  \nSELECT\t1\n   # indented comment\n"),
            ["SELECT\t1"],
        )

    def test_every_line_read_verbatim_round_trips_through_the_output_column(self):
        lines = [
            r"SELECT '\n'",
            r"SELECT '\\n'",
            r"SELECT '\q'",
            "SELECT '\\'",
            "SELECT 1",
            "SELECT\t1",
        ]
        for sql in self.cases("\n".join(lines) + "\n"):
            column = oracle.escape(sql)
            self.assertNotIn("\n", column)
            self.assertNotIn("\t", column)
            self.assertEqual(oracle.unescape(column), sql)

    def test_the_bytes_posted_and_the_cache_key_are_the_bytes_of_the_line(self):
        line = r"SELECT NET.IP_FROM_STRING('1.2.3.4\x00zz')"
        posted = []

        def post(_token, sql, _dry, _scope):
            posted.append(sql)
            return "Unrecognized name at [1:8]", None, None

        with tempfile.TemporaryDirectory() as directory:
            cache = oracle.Cache(os.path.join(directory, "replies.jsonl"))
            with replaced(oracle, "post", post):
                (sql,) = self.cases(line + "\n")
                oracle.make_cached_dry_run("token", cache, "")(sql)
            cache.close()
        self.assertEqual(posted, [line])
        self.assertEqual([key[3] for key in cache.entries], [line])


@contextlib.contextmanager
def replaced(module, name, value):
    original = getattr(module, name)
    setattr(module, name, value)
    try:
        yield
    finally:
        setattr(module, name, original)


@contextlib.contextmanager
def invoked(argv):
    """`sys.argv` set for `oracle.main`, and the project it selects put back."""
    project = oracle.PROJECT
    try:
        with replaced(sys, "argv", argv):
            yield
    finally:
        oracle.use_project(project)


def answering(answers):
    """A dry run answering from `answers`, and refusing anything else."""

    def dry_run(sql):
        if sql not in answers:
            raise AssertionError(f"unexpected request: {sql!r}")
        return answers[sql]

    return dry_run


class VerdictAgreesWithItsEvidence(unittest.TestCase):
    """No row may say the service took a statement it rejected."""

    def verdict(self, sql, answers):
        return oracle.dry_verdict(answering(answers), sql)

    def probe(self, sql):
        return sql.rstrip() + " " + oracle.PROBE

    SYNTAX_AT_PROBE = 'Syntax error: Expected end of input but got "@@" at [1:25]'

    def test_a_no_matching_signature_is_not_an_acceptance(self):
        # Measured 2026-08-13 against bigquerytest-503519.
        sql = "SELECT TO_JSON(1, TRUE)"
        reply = (
            "No matching signature for function TO_JSON\n"
            "  Argument types: INT64, BOOL\n"
            "  Signature: TO_JSON(T1, [stringify_wide_numbers => BOOL])\n"
            "    Positional argument at 2 is invalid because argument "
            "`stringify_wide_numbers` can only be referred to by name at [1:8]"
        )
        answer, evidence = self.verdict(
            sql, {sql: reply, self.probe(sql): self.SYNTAX_AT_PROBE}
        )
        self.assertTrue(answer.startswith("POST_PARSE ERROR: "), answer)
        self.assertIn("No matching signature for function TO_JSON", answer)
        self.assertIn("[at 1:8]", answer)
        self.assertNotIn("ACCEPTS", answer)
        self.assertIn("No matching signature", evidence)

    def test_every_post_parse_stage_is_labelled_the_same_way(self):
        for reply in (
            "Unrecognized name: x at [1:8]",
            "Not found: Table bigquerytest-503519:sq_scratch.nope was not found at [1:15]",
            'Invalid value: PropertyGraph "graph1" not found at [1:1]',
            "Invalid cast from MEASURE<INT64> to INT64 at [1:8]",
            "ADD ROW DELETION POLICY clause is not supported.",
            "Syntax error: Unexpected braced constructor at [1:10]",
        ):
            sql = "SELECT 1"
            answer, _ = self.verdict(
                sql, {sql: reply, self.probe(sql): self.SYNTAX_AT_PROBE}
            )
            self.assertTrue(answer.startswith("POST_PARSE ERROR: "), f"{reply}: {answer}")

    def test_an_accepted_statement_is_the_only_thing_called_accepts(self):
        sql = "SELECT 1"
        answer, evidence = self.verdict(
            sql, {sql: None, self.probe(sql): self.SYNTAX_AT_PROBE}
        )
        self.assertEqual(answer, "ACCEPTS")
        self.assertIn("accepted outright", evidence)

    def test_a_parser_rejection_stays_a_bare_error(self):
        sql = "SELECT FROM"
        reply = 'Syntax error: Unexpected keyword FROM at [1:8]'
        answer, _ = self.verdict(sql, {sql: reply, self.probe(sql): reply})
        self.assertEqual(answer, "ERROR: Syntax error: Unexpected keyword FROM [at 1:8]")

    def test_an_account_reply_is_never_a_language_answer(self):
        sql = "INSERT INTO sq_scratch.t (a) VALUES (1)"
        reply = "Billing has not been enabled for this project."
        for probed in (reply, self.SYNTAX_AT_PROBE):
            answer, _ = self.verdict(sql, {sql: reply, self.probe(sql): probed})
            self.assertEqual(answer, "ACCOUNT")

    def test_the_unprobed_mode_spells_acceptance_the_same_way(self):
        self.assertEqual(oracle.raw_verdict(answering({"SELECT 1": None}), "SELECT 1")[0], "ACCEPTS")

    def test_the_statement_and_its_probe_are_each_asked_once(self):
        # Under --refresh or --no-cache every ask is a request.
        asked = []
        answers = answering({"SELECT 1": None, self.probe("SELECT 1"): self.SYNTAX_AT_PROBE})

        def dry_run(sql):
            asked.append(sql)
            return answers(sql)

        oracle.dry_verdict(dry_run, "SELECT 1")
        self.assertEqual(asked, ["SELECT 1", self.probe("SELECT 1")])


class ATruncationIsReadWithoutAProbe(unittest.TestCase):
    """`rejected_at_end_of_input` answers without a probe, so its position
    arithmetic must land where the service's parser ran out of input."""

    # Measured against bigquerytest-503519; both replies are evidence rows in
    # compliance/data/parser/bigquery_verified.txt.
    MEASURED = (
        ("update T\n", "Syntax error: Unexpected end of script at [1:9]"),
        (
            "GRAPH my.graph.name\nMATCH (n:Person) -[e1]-> (m:Person)\nWHERE n.id = 1\n"
            "LET score = e.val\nRETURN m, score\nNEXT\nMATCH (m) -[e2]-> (k:Person)\n"
            "LET score2 = score + e2.val\nFILTER score2 > 100\n",
            "Syntax error: Expected keyword INSERT or keyword REMOVE or keyword RETURN or "
            "keyword SET but got end of script at [9:20]",
        ),
    )

    def test_measured_truncations_end_where_the_service_reported_them(self):
        for sql, reply in self.MEASURED:
            with self.subTest(reply=reply):
                self.assertEqual(oracle.end_position(sql), oracle.reported_position(reply))
                self.assertEqual(oracle.rejected_at_end_of_input(sql, reply), "yes")

    def test_end_position_follows_upstreams_column_arithmetic(self):
        for sql, position in (
            ("", (1, 1)),
            ("SELECT 1", (1, 9)),
            ("SELECT 1 \t\r\n \n", (1, 9)),
            ("SELECT\n1", (2, 2)),
            ("SELECT\r\n1", (2, 2)),
            ("SELECT\r1", (2, 2)),
            ("\tx", (1, 10)),
            ("1234567\tx", (1, 10)),
            ("12345678\tx", (1, 18)),
            # A column per code point, not per UTF-8 byte or UTF-16 unit.
            ("SELECT '\u00e9\U00010348'", (1, 12)),
        ):
            self.assertEqual(oracle.end_position(sql), position, repr(sql))

    def test_only_a_parser_error_naming_end_of_input_at_the_end_is_a_truncation(self):
        sql = "SELECT 1 +"
        for eoi in oracle.END_OF_INPUT:
            for reply in (f"Syntax error: Unexpected {eoi} at [1:11]",
                          f'Syntax error: Expected ")" but got {eoi} at [1:11]'):
                self.assertEqual(oracle.rejected_at_end_of_input(sql, reply), "yes", reply)
        for reply, answer in (
            (None, "no"),
            ("Syntax error: Unexpected keyword FROM at [1:11]", "no"),
            # The probe's own reply names end of input as what was expected.
            ('Syntax error: Expected end of input but got "@@" at [1:11]', "no"),
            # Not the parser's error reporting, though it reads like it.
            ("Invalid query: Unexpected end of script at [1:11]", "no"),
            ("Syntax error: Unexpected end of script at [1:3]", "unconfirmed"),
            ("Syntax error: Unexpected end of script", "unconfirmed"),
        ):
            self.assertEqual(oracle.rejected_at_end_of_input(sql, reply), answer, reply)


class LedgerHeaderNamesEveryVerdictItWrites(unittest.TestCase):
    def test_no_verdict_is_written_that_the_header_does_not_explain(self):
        for label in ("ACCEPTS", "ERROR: ", "POST_PARSE ERROR:", "ACCOUNT", "VALUE ", "DML "):
            self.assertIn(label, oracle.LEDGER_HEADER, label)
        self.assertNotIn("ACCEPTED", oracle.LEDGER_HEADER)


class OutputRowsAreOneLine(unittest.TestCase):
    def test_a_ledger_row_survives_a_statement_and_a_reply_full_of_separators(self):
        sql = "SELECT '\\n'\nFROM\tt"
        evidence = "No matching signature\n  Argument types: INT64\tx"
        with tempfile.TemporaryDirectory() as directory:
            path = os.path.join(directory, "ledger.txt")
            oracle.write_ledger(path, [(sql, "POST_PARSE ERROR: x", evidence, "2026-08-24")])
            with open(path) as f:
                rows = [line for line in f if not line.startswith("#") and line.strip()]
        self.assertEqual(len(rows), 1)
        fields = rows[0].rstrip("\n").split("\t")
        self.assertEqual(len(fields), 4)
        self.assertEqual(oracle.unescape(fields[0]), sql)
        self.assertEqual(oracle.unescape(fields[2]), evidence)


class TheEscapeCodecIsOneFunction(unittest.TestCase):
    NASTY = [
        "",
        "plain",
        "\\",
        "\\\\",
        "\\n",
        "a\nb",
        "a\r\nb",
        "a\tb",
        r"SELECT '\q'",
        "trailing backslash \\",
    ]

    def test_escape_round_trips_through_unescape(self):
        for s in self.NASTY:
            self.assertEqual(oracle.unescape(oracle.escape(s)), s, repr(s))

    def test_diff_signatures_reads_the_same_codec_the_oracle_writes(self):
        for s in self.NASTY:
            self.assertEqual(diff_signatures.unescape(oracle.escape(s)), s, repr(s))

    def test_diff_signatures_finds_the_oracle_when_run_isolated(self):
        # `-I` leaves the script's own directory off `sys.path`.
        sql = "SELECT ABS('a')"
        with tempfile.TemporaryDirectory() as directory:
            port, service = pathlib.Path(directory, "port.tsv"), pathlib.Path(directory, "bq.tsv")
            for path, overloads in ((port, ["INT64"]), (service, ["INT64", "FLOAT64"])):
                listing = "No matching signature for function ABS\n  Argument types: STRING" + "".join(
                    f"\n  Signature: ABS({overload})" for overload in overloads
                )
                path.write_text(f"{sql}\tERROR\t{oracle.escape(listing)}\n")
            script = pathlib.Path(__file__).resolve().parent / "diff_signatures.py"
            run = subprocess.run(
                [sys.executable, "-I", str(script), str(port), str(service)],
                capture_output=True, text=True, cwd=directory,
            )
        self.assertEqual(run.returncode, 0, run.stderr)
        self.assertEqual(run.stdout, f"DIFFER   {sql}\n  ONLY BQ   ABS(FLOAT64)\n")


class AWriteIsFencedBeforeItIsSent(unittest.TestCase):
    """`rest-write` mutates, so what it may touch is checked and not trusted."""

    TABLES = "projects/bigquerytest-503519/datasets/sq_scratch/tables"

    def test_a_write_inside_the_fence_is_permitted(self):
        for method, path, body in (
            ("POST", self.TABLES, {"tableReference": {"tableId": "zz"}}),
            ("PATCH", f"{self.TABLES}/zz", {"schema": {"fields": []}}),
            ("DELETE", f"{self.TABLES}/zz", None),
            ("DELETE", "projects/smallquery-billing/datasets/sq_run_ab12", None),
            ("POST", "projects/smallquery-billing/datasets",
             {"datasetReference": {"datasetId": "sq_run_ab12"}}),
        ):
            self.assertIsNone(oracle.write_refusal(method, path, body), (method, path))

    def test_a_project_or_dataset_outside_the_fence_is_refused(self):
        # In the path, and in the body: a load job names its destination in
        # `configuration.load`, which the path never mentions.
        load = {
            "configuration": {
                "load": {
                    "destinationTable": {
                        "projectId": "bigquerytest-503519",
                        "datasetId": "production",
                        "tableId": "t",
                    }
                }
            }
        }
        for method, path, body, named in (
            ("POST", "projects/someone-elses-prod/datasets/sq_scratch/tables", None,
             "someone-elses-prod"),
            ("PATCH", "projects/bigquerytest-503519/datasets/production/tables/t", None,
             "'production'"),
            ("POST", "projects/bigquerytest-503519/jobs", load, "'production'"),
            ("POST", self.TABLES,
             {"tableReference": {"projectId": "someone-elses-prod", "datasetId": "sq_scratch"}},
             "someone-elses-prod"),
        ):
            self.assertIn(named, oracle.write_refusal(method, path, body), (method, path))

    def test_the_shared_scratch_dataset_is_never_deleted(self):
        refusal = oracle.write_refusal(
            "DELETE", "projects/bigquerytest-503519/datasets/sq_scratch", None
        )
        self.assertIn("no run created it", refusal)
        self.assertIsNone(oracle.write_refusal("DELETE", f"{self.TABLES}/zz", None))
        self.assertIsNone(
            oracle.write_refusal(
                "DELETE", "projects/bigquerytest-503519/datasets/sq_run_ab12", None
            )
        )

    def test_a_path_naming_no_project_is_refused(self):
        self.assertIn("names no project", oracle.write_refusal("POST", "datasets", None))

    def test_a_get_belongs_to_the_read_only_mode(self):
        self.assertIn("`rest`", oracle.write_refusal("GET", self.TABLES, None))


class AWriteIsAnExplicitAct(unittest.TestCase):
    """It sends nothing without `--mutate`, and asks each question once."""

    PATH = "projects/%s/datasets/sq_scratch/tables"
    BODY = '{"tableReference": {"projectId": "%s", "datasetId": "sq_scratch", "tableId": "zz"}}'

    def run_main(self, argv, sent):
        def rest_write(_token, method, path, body):
            sent.append((method, path, body))
            return {"kind": "bigquery#table"}

        stdout, stderr = io.StringIO(), io.StringIO()
        with tempfile.TemporaryDirectory() as directory:
            argv = ["bq_oracle.py", *argv, "--cache", os.path.join(directory, "replies.jsonl")]
            with invoked(argv), replaced(oracle, "rest_write", rest_write):
                with replaced(oracle, "access_token", lambda: "token"):
                    with contextlib.redirect_stdout(stdout), contextlib.redirect_stderr(stderr):
                        try:
                            oracle.main()
                        except SystemExit as exit:
                            return str(exit), stdout.getvalue()
        return None, stdout.getvalue()

    def test_nothing_is_sent_without_mutate(self):
        sent = []
        refusal, _ = self.run_main(
            ["rest-write", self.PATH, "--method", "POST", "--body", self.BODY], sent
        )
        self.assertIn("--mutate", refusal)
        self.assertEqual(sent, [])

    def test_the_fence_refuses_before_anything_is_sent(self):
        sent = []
        refusal, _ = self.run_main(
            ["rest-write", "projects/%s/datasets/production/tables", "--mutate"], sent
        )
        self.assertIn("'production'", refusal)
        self.assertEqual(sent, [])

    def test_the_project_substitution_reaches_the_path_and_the_body(self):
        sent = []
        self.run_main(
            ["rest-write", self.PATH, "--body", self.BODY, "--mutate"], sent
        )
        (method, path, body), = sent
        self.assertEqual(method, "POST")
        self.assertEqual(path, self.PATH)  # substituted inside `rest_write`
        self.assertEqual(body["tableReference"]["projectId"], oracle.DEFAULT_PROJECT)

    def test_the_fence_reads_the_path_with_the_project_substituted_in(self):
        sent = []
        refusal, _ = self.run_main(
            ["rest-write", self.PATH, "--mutate", "--project", "someone-elses-prod"], sent
        )
        self.assertIn("someone-elses-prod", refusal)
        self.assertEqual(sent, [])

    def test_the_mutating_flags_are_refused_outside_the_mode(self):
        for flag in (
            ["--method", "POST"], ["--body", "{}"], ["--mutate"], ["--upload-data", "rows.csv"]
        ):
            argv = ["bq_oracle.py", "ask", "SELECT 1", *flag]
            stderr = io.StringIO()
            with invoked(argv), contextlib.redirect_stderr(stderr):
                with self.assertRaises(SystemExit) as raised:
                    oracle.main()
            self.assertIn("rest-write and nothing else", str(raised.exception))


class AWriteIsCachedByMethodPathAndBody(unittest.TestCase):
    """Three questions, three entries; one question typed twice, one entry."""

    def key(self, method, path, body):
        with tempfile.TemporaryDirectory() as directory:
            cache = oracle.Cache(os.path.join(directory, "replies.jsonl"))
            entry = f"{path}\n{json.dumps(body, sort_keys=True)}"
            cache.put(f"rest-{method.lower()}", "", entry, {"ok": True})
            cache.close()
            return next(iter(cache.entries))

    def test_the_method_the_path_and_the_body_all_separate_two_questions(self):
        path = "projects/%s/datasets/sq_scratch/tables"
        body = {"tableReference": {"tableId": "zz"}}
        base = self.key("POST", path, body)
        self.assertNotEqual(base, self.key("PATCH", path, body))
        self.assertNotEqual(base, self.key("POST", path + "/zz", body))
        self.assertNotEqual(base, self.key("POST", path, {"tableReference": {"tableId": "yy"}}))

    def test_one_body_typed_two_ways_is_one_question(self):
        path = "projects/%s/datasets/sq_scratch/tables"
        self.assertEqual(
            self.key("POST", path, {"a": 1, "b": 2}),
            self.key("POST", path, {"b": 2, "a": 1}),
        )


class AReplyIsKeyedByWhereItWasAsked(unittest.TestCase):
    """The project and the default dataset decide what a statement names, so
    an answer from one is never served for another, in this run or the next."""

    def test_the_default_dataset_separates_two_dry_runs(self):
        sent = []

        def post(_token, sql, _dry, scope):
            sent.append(scope)
            return f"answered in {scope}", None, None

        with tempfile.TemporaryDirectory() as directory:
            path = os.path.join(directory, "replies.jsonl")
            with oracle.Cache(path) as cache, replaced(oracle, "post", post):
                for scope in ("p.a", "p.b", "p.a"):
                    dry_run = oracle.make_cached_dry_run("token", cache, scope)
                    self.assertEqual(dry_run("SELECT * FROM t"), f"answered in {scope}")
            with oracle.Cache(path) as reloaded:
                pass
        self.assertEqual(sent, ["p.a", "p.b"])
        self.assertEqual(reloaded.entries, {
            ("dry", oracle.DEFAULT_PROJECT, scope, "SELECT * FROM t"): f"answered in {scope}"
            for scope in ("p.a", "p.b")
        })

    def test_a_reply_reloads_under_the_project_that_answered_it(self):
        self.addCleanup(oracle.use_project, oracle.PROJECT)
        sql = "DELETE sq_scratch.t WHERE TRUE"
        with tempfile.TemporaryDirectory() as directory:
            path = os.path.join(directory, "replies.jsonl")
            oracle.use_project("smallquery-billing")
            with oracle.Cache(path) as cache:
                cache.put("dry", "", sql, "answered in smallquery-billing")
            oracle.use_project(oracle.DEFAULT_PROJECT)
            with oracle.Cache(path) as reloaded:
                self.assertFalse(reloaded.holds("dry", "", sql))
                oracle.use_project("smallquery-billing")
                self.assertEqual(
                    reloaded.get("dry", "", sql), ("answered in smallquery-billing", True)
                )


class WholeRepliesAreTheServiceBodies(unittest.TestCase):
    """`raw`, `job`, `rest` and `rest-write` print what the service sent."""

    def send(self, reply):
        sent = []

        def urlopen(request, timeout):
            sent.append(request)
            if isinstance(reply, Exception):
                raise reply
            return io.BytesIO(reply)

        return sent, replaced(oracle.urllib.request, "urlopen", urlopen)

    def test_each_mode_reaches_its_endpoint_in_the_runs_project(self):
        self.addCleanup(oracle.use_project, oracle.PROJECT)
        oracle.use_project("smallquery-billing")
        v2 = "https://bigquery.googleapis.com/bigquery/v2/projects/smallquery-billing/"
        for call, method, url, body in (
            (lambda: oracle.raw_reply("token", "SELECT 1", True, "", None, None, None),
             "POST", v2 + "queries", {"query": "SELECT 1", "dryRun": True, "useLegacySql": False}),
            (lambda: oracle.jobs_insert_dry_run("token", "SELECT 1", "p.d"), "POST", v2 + "jobs",
             {"configuration": {"dryRun": True, "query": {
                 "query": "SELECT 1", "useLegacySql": False,
                 "defaultDataset": {"projectId": "p", "datasetId": "d"}}}}),
            (lambda: oracle.rest_get("token", "projects/%s/jobs/j"), "GET", v2 + "jobs/j", None),
            (lambda: oracle.rest_write("token", "DELETE", "projects/%s/datasets/sq_run_x", None),
             "DELETE", v2 + "datasets/sq_run_x", None),
        ):
            with self.subTest(url=url):
                sent, patch = self.send(b'{"kind": "reply"}')
                with patch:
                    self.assertEqual(call(), {"kind": "reply"})
                (request,) = sent
                self.assertEqual((request.get_method(), request.full_url), (method, url))
                self.assertEqual(request.get_header("Authorization"), "Bearer token")
                self.assertEqual(None if request.data is None else json.loads(request.data), body)

    def test_an_error_body_is_the_reply_and_an_unreadable_one_is_named(self):
        for payload, reply in (
            (b'{"error": {"code": 404}}', {"error": {"code": 404}}),
            (b"gateway error", {"httpStatus": 404, "body": "no JSON error body"}),
        ):
            error = oracle.urllib.error.HTTPError("https://x", 404, "", {}, io.BytesIO(payload))
            _, patch = self.send(error)
            with patch:
                self.assertEqual(oracle.rest_get("token", "projects/%s/jobs/j"), reply)

    def test_an_empty_success_body_is_named_for_a_write(self):
        response = io.BytesIO(b"")
        response.status = 204
        with replaced(oracle.urllib.request, "urlopen", lambda request, timeout: response):
            self.assertEqual(
                oracle.rest_write("token", "DELETE", "projects/%s/datasets/sq_run_x", None),
                {"httpStatus": 204, "body": ""},
            )

    def test_an_empty_success_body_is_never_cached_as_a_replayable_reply(self):
        # These modes serve a cached reply again, so a stand-in for the missing
        # body would later be printed as what the service said.
        for argv in (["rest", "projects/%s/jobs/j"], ["raw", "SELECT 1"], ["job", "SELECT 1"]):
            with self.subTest(mode=argv[0]), tempfile.TemporaryDirectory() as directory:
                cache = pathlib.Path(directory) / "replies.jsonl"
                response = io.BytesIO(b"")
                response.status = 200
                stdout = io.StringIO()
                with contextlib.ExitStack() as stack:
                    stack.enter_context(invoked(["bq_oracle.py", *argv, "--cache", str(cache)]))
                    stack.enter_context(
                        replaced(oracle.urllib.request, "urlopen", lambda request, timeout: response)
                    )
                    stack.enter_context(replaced(oracle, "access_token", lambda: "token"))
                    stack.enter_context(contextlib.redirect_stdout(stdout))
                    with self.assertRaisesRegex(RuntimeError, "HTTP 200 and an empty body"):
                        oracle.main()
                self.assertEqual(stdout.getvalue(), "")
                self.assertEqual(cache.read_text(), "")


class LoadUploadsPreserveTheQuestion(unittest.TestCase):
    def metadata(self, dataset="sq_scratch"):
        return {"configuration": {"load": {"destinationTable": {
            "projectId": oracle.DEFAULT_PROJECT, "datasetId": dataset, "tableId": "upload",
        }}}}

    def test_multipart_has_exact_metadata_and_binary_payload(self):
        sent = []

        def send(request, timeout):
            sent.append(request)
            return io.BytesIO(b'{"kind":"bigquery#job"}')

        metadata = self.metadata()
        data = b'"POINT(1 2)"\r\n\x00\xff'
        with replaced(oracle.urllib.request, "urlopen", send):
            reply = oracle.upload_load("token", "projects/%s/jobs", metadata, data)
        self.assertEqual(reply["kind"], "bigquery#job")
        request, = sent
        self.assertEqual(request.full_url,
                         "https://bigquery.googleapis.com/upload/bigquery/v2/projects/"
                         + oracle.DEFAULT_PROJECT + "/jobs?uploadType=multipart")
        message = email.parser.BytesParser(policy=email.policy.default).parsebytes(
            ("Content-Type: " + request.get_header("Content-type") + "\r\n\r\n").encode()
            + request.data
        )
        metadata_part, data_part = message.iter_parts()
        self.assertEqual(json.loads(metadata_part.get_payload(decode=True)), metadata)
        self.assertEqual(data_part.get_payload(decode=True), data)

    def test_upload_cache_uses_contents_and_fence_precedes_upload(self):
        sent = []

        def upload(_token, path, metadata, data):
            sent.append((path, metadata, data))
            return {"kind": "bigquery#job"}

        with tempfile.TemporaryDirectory() as directory:
            data_path = pathlib.Path(directory) / "rows.csv"
            data_path.write_bytes(b"POINT(1 2)\n")

            def run(metadata, mutate=True):
                argv = ["bq_oracle.py", "rest-write", "projects/%s/jobs", "--body",
                        json.dumps(metadata), "--upload-data", str(data_path), "--cache",
                        str(pathlib.Path(directory) / "cache.jsonl")]
                if mutate:
                    argv.append("--mutate")
                with invoked(argv), contextlib.redirect_stdout(io.StringIO()):
                    with contextlib.redirect_stderr(io.StringIO()):
                        oracle.main()

            with replaced(oracle, "upload_load", upload):
                with replaced(oracle, "access_token", lambda: "token"):
                    with self.assertRaisesRegex(SystemExit, "--mutate"):
                        run(self.metadata(), mutate=False)
                    with self.assertRaisesRegex(SystemExit, "production"):
                        run(self.metadata("production"))
                    self.assertEqual(sent, [])
                    run(self.metadata())
                    # The same load again is a second load, never the first's
                    # reply: it is refused until asked for with --refresh.
                    with self.assertRaisesRegex(SystemExit, "--refresh"):
                        run(self.metadata())
                    data_path.write_bytes(b"POINT(3 4)\n")
                    run(self.metadata())
        self.assertEqual([entry[2] for entry in sent], [b"POINT(1 2)\n", b"POINT(3 4)\n"])


class RecordedRun(unittest.TestCase):
    """Runs of `oracle.main` over a scratch cache, every transport a recorder."""

    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.cache = pathlib.Path(directory.name) / "replies.jsonl"
        self.sent = []

    def seed(self, *rows):
        with open(self.cache, "a") as f:
            for row in rows:
                f.write(json.dumps(row) + "\n")

    def main(self, *argv):
        """`(exit message or None, stdout)`, every transport a recorder."""

        def raw_reply(_token, sql, dry, *_rest):
            self.sent.append(("raw", sql, dry))
            return {"kind": "bigquery#queryResponse", "fresh": True}

        def post(_token, sql, dry, _scope):
            self.sent.append(("post", sql, dry))
            return None, [["fresh"]], None

        def rest_get(_token, path):
            self.sent.append(("GET", path))
            return {"fresh": True}

        def rest_write(_token, method, path, _body):
            self.sent.append((method, path))
            return {"fresh": True}

        def jobs_insert_dry_run(_token, sql, *_rest):
            self.sent.append(("job", sql))
            return {"fresh": True}

        stdout = io.StringIO()
        argv = ["bq_oracle.py", *argv, "--cache", str(self.cache)]
        with contextlib.ExitStack() as stack:
            stack.enter_context(invoked(argv))
            for name, fake in (("raw_reply", raw_reply), ("post", post),
                               ("rest_get", rest_get), ("rest_write", rest_write),
                               ("jobs_insert_dry_run", jobs_insert_dry_run)):
                stack.enter_context(replaced(oracle, name, fake))
            stack.enter_context(replaced(oracle, "access_token", lambda: "token"))
            stack.enter_context(contextlib.redirect_stdout(stdout))
            stack.enter_context(contextlib.redirect_stderr(io.StringIO()))
            try:
                oracle.main()
            except SystemExit as exit:
                self.assertTrue(exit.code, "a refusal exits non-zero")
                return str(exit.code), stdout.getvalue()
        return None, stdout.getvalue()


class CachedRepliesStayHits(RecordedRun):
    """The cache already holds paid-for replies, so the key each mode and flag
    files a request under must not move."""

    def assert_served(self, row, *argv):
        self.seed({**row, "reply": {"cached": row["mode"]}})
        refusal, stdout = self.main(*argv)
        self.assertIsNone(refusal)
        self.assertEqual(json.loads(stdout), {"cached": row["mode"]})
        self.assertEqual(self.sent, [])

    def test_job_keys(self):
        self.assert_served({"mode": "job-dry", "sql": "SELECT 1"}, "job", "SELECT 1")
        self.assert_served(
            {"mode": 'job-dry+legacyabsent+paramPOSITIONAL+params[]+config{"a": 2, "b": 1}',
             "sql": "SELECT ?", "project": "smallquery-billing",
             "default_dataset": "smallquery-billing.sq_scratch"},
            "job", "SELECT ?", "--use-legacy-sql", "absent", "--parameter-mode", "POSITIONAL",
            "--query-parameters", "[]", "--query-config", '{"b": 1, "a": 2}',
            "--project", "smallquery-billing", "--default-dataset", "sq_scratch",
        )

    def test_raw_keys(self):
        self.assert_served({"mode": "raw-dry", "sql": "SELECT 1"}, "raw", "SELECT 1")
        self.assert_served(
            {"mode": 'raw-real+JOB_CREATION_OPTIONAL+timeout0+fmt{"useInt64Timestamp": true}'
                     '+legacytrue+config{"maxResults": 1}',
             "sql": "SELECT 1"},
            "raw", "SELECT 1", "--real", "--job-creation-mode", "JOB_CREATION_OPTIONAL",
            "--timeout-ms", "0", "--format-options", '{"useInt64Timestamp": true}',
            "--use-legacy-sql", "true", "--query-config", '{"maxResults": 1}',
        )

    def test_rest_key(self):
        self.assert_served({"mode": "rest-get", "sql": "projects/%s/jobs/j"},
                           "rest", "projects/%s/jobs/j")

    SCOPE = {"project": "smallquery-billing", "default_dataset": "smallquery-billing.sq_scratch"}
    SCOPE_FLAGS = ("--project", "smallquery-billing", "--default-dataset", "sq_scratch")

    def assert_rows(self, argv, expected):
        """`ask` and `batch` print TSV: `(verdict, date)` per row is compared."""
        refusal, stdout = self.main(*argv)
        self.assertIsNone(refusal)
        self.assertEqual([tuple(line.split("\t")[1::2]) for line in stdout.splitlines()], expected)
        self.assertEqual(self.sent, [])

    def test_dry_keys(self):
        fetched = "2026-09-01T12:00:00+00:00"
        self.seed(
            {"mode": "dry", "sql": "SELECT 1", "reply": None, "fetched": fetched},
            {"mode": "dry", "sql": "SELECT 1 @@@@", "fetched": fetched,
             "reply": 'Syntax error: Expected end of input but got "@@" at [1:10]'},
            {"mode": "dry", "sql": "SELECT x", "reply": "Unrecognized name: x at [1:8]",
             **self.SCOPE},
            {"mode": "dry", "sql": "SELECT x @@@@", **self.SCOPE,
             "reply": 'Syntax error: Expected end of input but got "@@" at [1:10]'},
        )
        self.assert_rows(["ask", "SELECT 1"], [("ACCEPTS", "2026-09-01")])
        self.assert_rows(["ask", "SELECT 1", "--no-parse-probe"], [("ACCEPTS", "2026-09-01")])
        self.assert_rows(["ask", "SELECT x", *self.SCOPE_FLAGS],
                         [("POST_PARSE ERROR: Unrecognized name: x [at 1:8]", "undated")])

    def test_real_keys(self):
        self.seed(
            {"mode": "real", "sql": "SELECT 1", "reply": [None, [["1"]], None]},
            {"mode": "real", "sql": "SELECT 2", "reply": [None, [["2"]], None], **self.SCOPE},
            # A pair predates the affected-row count.
            {"mode": "real", "sql": "SELECT 3", "reply": [None, [["3"]]]},
        )
        cases = self.cache.parent / "cases.txt"
        cases.write_text("SELECT 1\nSELECT 3\n")
        self.assert_rows(["batch", str(cases), "--real"],
                         [('VALUE [["1"]]', "undated"), ('VALUE [["3"]]', "undated")])
        self.assert_rows(["ask", "SELECT 2", "--real", *self.SCOPE_FLAGS],
                         [('VALUE [["2"]]', "undated")])


class QueryFlagsBindOnlyTheModesThatSendThem(RecordedRun):
    def test_a_malformed_value_does_not_stop_a_mode_that_ignores_it(self):
        for flag in (["--use-legacy-sql", "nope"], ["--query-config", "{bad"]):
            for argv in (["ask", "SELECT 1"], ["rest", "projects/%s/jobs/j"], ["fixture-ddl"]):
                with self.subTest(flag=flag[0], mode=argv[0]):
                    refusal, stdout = self.main(*argv, *flag)
                    self.assertIsNone(refusal)
                    self.assertTrue(stdout)


class AStateChangeIsNeverReplayed(RecordedRun):
    """A cached answer to a question is served again; a cached record of an
    executed CREATE, DROP, DML or write is refused, since serving it would
    report an act that did not happen this time."""

    CREATE = "CREATE TABLE sq_scratch.t (a INT64)"
    SELECT = "SELECT a FROM sq_scratch.t"
    TABLES = "projects/%s/datasets/sq_scratch/tables"
    BODY = '{"tableReference": {"projectId": "%s", "datasetId": "sq_scratch", "tableId": "zz"}}'
    # What `raw --real` cached for a CREATE TABLE, measured: no statementType,
    # nothing that says DDL.
    CREATE_REPLY = {"kind": "bigquery#queryResponse", "jobComplete": True,
                    "totalBytesProcessed": "0"}

    def assert_refused(self, refusal, named):
        self.assertIsNotNone(refusal)
        self.assertIn("refusing to replay", refusal)
        self.assertIn(named, refusal)
        self.assertIn("--refresh", refusal)
        self.assertIn("fresh name", refusal)
        self.assertIn(str(self.cache), refusal)
        self.assertEqual(self.sent, [])

    def test_a_cached_create_executed_by_raw_is_refused(self):
        self.seed({"mode": "raw-real", "sql": self.CREATE, "reply": self.CREATE_REPLY,
                   "fetched": "2026-09-20T10:00:00+00:00"})
        refusal, stdout = self.main("raw", self.CREATE, "--real")
        self.assert_refused(refusal, self.CREATE)
        self.assertIn("fetched 2026-09-20T10:00:00+00:00", refusal)
        self.assertIn("first keyword is CREATE", refusal)
        self.assertEqual(stdout, "")

    def test_a_cached_executed_read_only_query_is_served(self):
        self.seed({"mode": "raw-real", "sql": self.SELECT, "reply": {"cached": True}})
        refusal, stdout = self.main("raw", self.SELECT, "--real")
        self.assertIsNone(refusal)
        self.assertEqual(json.loads(stdout), {"cached": True})
        self.assertEqual(self.sent, [])

    def test_a_cached_dry_run_of_a_create_is_served(self):
        self.seed({"mode": "raw-dry", "sql": self.CREATE, "reply": {"cached": True}})
        refusal, stdout = self.main("raw", self.CREATE)
        self.assertIsNone(refusal)
        self.assertEqual(json.loads(stdout), {"cached": True})
        self.seed({"mode": "dry", "sql": self.CREATE, "reply": None},
                  {"mode": "dry", "sql": self.CREATE + " " + oracle.PROBE,
                   "reply": 'Syntax error: Expected end of input but got "@@" at [1:37]'})
        refusal, stdout = self.main("ask", self.CREATE)
        self.assertIsNone(refusal)
        self.assertIn("ACCEPTS", stdout)
        self.assertEqual(self.sent, [])

    def test_refresh_executes_the_cached_create_and_its_reply_wins(self):
        self.seed({"mode": "raw-real", "sql": self.CREATE, "reply": self.CREATE_REPLY})
        refusal, stdout = self.main("raw", self.CREATE, "--real", "--refresh")
        self.assertIsNone(refusal)
        self.assertEqual(self.sent, [("raw", self.CREATE, False)])
        self.assertEqual(json.loads(stdout)["fresh"], True)
        cache = oracle.Cache(self.cache)
        cache.close()
        key = ("raw-real", oracle.DEFAULT_PROJECT, "", self.CREATE)
        self.assertEqual(cache.entries[key]["fresh"], True)
        self.assertIsNotNone(cache.fetched[key])

    def test_a_cached_rest_write_is_refused(self):
        body = json.loads(self.BODY.replace("%s", oracle.DEFAULT_PROJECT))
        self.seed({"mode": "rest-post", "sql": f"{self.TABLES}\n{json.dumps(body, sort_keys=True)}",
                   "reply": {"kind": "bigquery#table"}})
        refusal, _ = self.main("rest-write", self.TABLES, "--body", self.BODY, "--mutate")
        self.assert_refused(refusal, "rest-post")
        self.assertIn("fetch time unrecorded", refusal)

    def test_a_cached_rest_get_is_served(self):
        self.seed({"mode": "rest-get", "sql": f"{self.TABLES}/zz", "reply": {"cached": True}})
        refusal, stdout = self.main("rest", f"{self.TABLES}/zz")
        self.assertIsNone(refusal)
        self.assertEqual(json.loads(stdout), {"cached": True})
        self.assertEqual(self.sent, [])

    def test_a_real_batch_refuses_before_sending_anything(self):
        # The new statement comes first and would be sent before the cached
        # INSERT was reached, were the batch not checked as a whole.
        insert = "INSERT INTO sq_scratch.t (a) VALUES (1)"
        self.seed({"mode": "real", "sql": insert, "reply": [None, None, "1"]},
                  {"mode": "real", "sql": self.SELECT, "reply": [None, [["1"]], None]})
        cases = self.cache.parent / "cases.txt"
        cases.write_text(f"SELECT 2\n{self.SELECT}\n{insert}\n")
        refusal, _ = self.main("batch", str(cases), "--real")
        self.assert_refused(refusal, insert)
        self.assertIn("affected 1 row(s) as DML", refusal)
        self.assertNotIn(self.SELECT, refusal)

    def test_a_state_change_listed_twice_in_a_real_batch_is_refused(self):
        cases = self.cache.parent / "cases.txt"
        drop = "DROP TABLE sq_scratch.t"
        cases.write_text(f"{drop}\n{self.CREATE}\n{drop}\n")
        refusal, _ = self.main("batch", str(cases), "--real")
        self.assert_refused(refusal, "listed twice")
        cases.write_text(f"{self.SELECT}\n{self.SELECT}\n")
        refusal, _ = self.main("batch", str(cases), "--real")
        self.assertIsNone(refusal)
        self.assertEqual(self.sent, [("post", self.SELECT, False)])

    def test_the_date_column_is_when_the_reply_was_fetched(self):
        self.seed({"mode": "real", "sql": self.SELECT, "reply": [None, [["1"]], None],
                   "fetched": "2026-09-01T23:59:59+00:00"},
                  {"mode": "real", "sql": "SELECT 1", "reply": [None, [["1"]], None]})
        cases = self.cache.parent / "cases.txt"
        cases.write_text(f"{self.SELECT}\nSELECT 1\n")
        _, stdout = self.main("batch", str(cases), "--real")
        dates = [line.split("\t")[3] for line in stdout.splitlines()]
        self.assertEqual(dates, ["2026-09-01", "undated"])
        self.assertEqual(self.sent, [])


class WhatChangesState(unittest.TestCase):
    """The reply decides when it says; the statement's text only when not."""

    def test_the_text_decides_when_the_reply_is_silent(self):
        for sql in (
            "SELECT 1",
            "  -- a comment\n/* another; */ select ';' AS s",
            "WITH x AS (SELECT 1) SELECT * FROM x;",
            "(SELECT 1) UNION ALL (SELECT 2)",
            "FROM t |> WHERE a = 'DROP TABLE t; x'",
            "SELECT \"\"\"a;\nb\"\"\" # DROP\n",
            "SELECT `a;b` FROM t",
        ):
            self.assertIsNone(oracle.query_mutation(sql, {}), sql)
        for sql in (
            "CREATE TABLE t (a INT64)",
            "drop table t",
            "INSERT INTO t VALUES (1)",
            "MERGE t USING s ON TRUE WHEN MATCHED THEN DELETE",
            "SELECT 1; DROP TABLE t",
            "BEGIN SELECT 1; END",
            "DECLARE x INT64",
            "EXPORT DATA OPTIONS() AS SELECT 1",
            "CALL p()",
            "",
        ):
            self.assertIsNotNone(oracle.query_mutation(sql, {}), sql)

    def test_the_reply_overrides_the_text(self):
        self.assertIsNone(oracle.query_mutation("DECLARE x INT64", {"statementType": "SELECT"}))
        self.assertIn(
            "statementType CREATE_TABLE",
            oracle.query_mutation(
                "SELECT 1", {"statistics": {"query": {"statementType": "CREATE_TABLE"}}}
            ),
        )
        self.assertIn(
            "numDmlAffectedRows", oracle.query_mutation("SELECT 1", {"numDmlAffectedRows": "0"})
        )
        self.assertIn("as DML", oracle.query_mutation("SELECT 1", [None, None, "0"]))
        self.assertIsNone(oracle.query_mutation("SELECT 1", [None, [["1"]], None]))

    def test_only_executed_modes_are_guarded(self):
        create = "CREATE TABLE t (a INT64)"
        for mode in ("dry", "raw-dry", "raw-dry+timeout0", "job-dry+paramNAMED", "rest-get"):
            self.assertIsNone(oracle.replay_hazard(mode, create, {}), mode)
        for mode in ("real", "raw-real", "raw-real+JOB_CREATION_OPTIONAL"):
            self.assertIsNotNone(oracle.replay_hazard(mode, create, {}), mode)
            self.assertIsNone(oracle.replay_hazard(mode, "SELECT 1", {}), mode)
        for mode in ("rest-post", "rest-put", "rest-patch", "rest-delete", "rest-upload-load",
                     "some-future-mode"):
            self.assertIsNotNone(oracle.replay_hazard(mode, "projects/p/x\nnull", {}), mode)


class TheLedgerKeepsAKnownDate(unittest.TestCase):
    def test_an_undated_replay_of_the_same_answer_keeps_the_filed_date(self):
        with tempfile.TemporaryDirectory() as directory:
            path = os.path.join(directory, "ledger.txt")
            oracle.write_ledger(path, [("SELECT 1", "ACCEPTS", "accepted outright", "2026-08-01")])
            oracle.write_ledger(path, [("SELECT 1", "ACCEPTS", "accepted outright", "undated")])
            with open(path) as f:
                self.assertIn("\t2026-08-01\n", f.read())
            oracle.write_ledger(path, [("SELECT 1", "ERROR: x", "x", "undated")])
            with open(path) as f:
                self.assertIn("\tundated\n", f.read())


class AccountReplies(unittest.TestCase):
    def test_a_marker_matches_whatever_its_capitalization(self):
        self.assertTrue(oracle.is_account_reply("QUOTA EXCEEDED for quota metric"))
        self.assertTrue(oracle.is_account_reply("access denied: table t"))

    def test_the_graph_edition_refusal_is_an_account_reply(self):
        self.assertTrue(oracle.is_account_reply(
            "BigQuery Graph queries require a reservation with Enterprise or Enterprise Plus "
            "edition."
        ))

    def test_a_semantic_reply_and_no_reply_are_not_account_replies(self):
        self.assertFalse(oracle.is_account_reply("Syntax error at [1:1]"))
        self.assertFalse(oracle.is_account_reply(None))


if __name__ == "__main__":
    unittest.main()
