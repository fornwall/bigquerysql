#!/usr/bin/env python3
"""What `bq_oracle.py` must not get wrong about the question it is asking.

    python3 -m unittest discover -s scripts -p 'test_*.py'

Nothing here touches the network: `OracleTest` replaces the transport.
"""

import contextlib
import email.parser
import email.policy
import io
import json
import pathlib
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

import bq_oracle as oracle
import diff_signatures

V2 = "https://bigquery.googleapis.com/bigquery/v2/projects/"


def http_error(status, body):
    if not isinstance(body, bytes):
        body = json.dumps(body).encode()
    return oracle.urllib.error.HTTPError("https://bigquery.googleapis.com", status, "", {}, io.BytesIO(body))


class OracleTest(unittest.TestCase):
    """Runs over a scratch cache with `self.reply` as the service's answer to
    every request: a JSON value, bytes, an exception, or a function from the
    request's body to one. `self.requests` are the ones that were sent."""

    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.directory = pathlib.Path(directory.name)
        self.cache = self.directory / "replies.jsonl"
        self.addCleanup(oracle.use_project, oracle.PROJECT)
        self.addCleanup(oracle.use_max_bytes_billed, oracle.MAX_BYTES_BILLED)
        self.reply = {"fresh": True, "jobComplete": True}
        self.requests = []
        for target, name, fake in (
            (oracle.urllib.request, "urlopen", self.urlopen),
            (oracle, "access_token", lambda: "token"),
        ):
            patch = mock.patch.object(target, name, fake)
            patch.start()
            self.addCleanup(patch.stop)

    def urlopen(self, request, timeout):
        self.requests.append(request)
        reply = self.reply(self.sent()[-1][2]) if callable(self.reply) else self.reply
        if isinstance(reply, Exception):
            raise reply
        response = io.BytesIO(reply if isinstance(reply, bytes) else json.dumps(reply).encode())
        response.status = 200 if reply else 204
        return response

    def sent(self):
        """`(method, URL, JSON body)` of each request."""
        return [
            (request.get_method(), request.full_url,
             None if request.data is None else json.loads(request.data))
            for request in self.requests
        ]

    def open_cache(self):
        cache = oracle.Cache(self.cache)
        self.addCleanup(cache.close)
        return cache

    def seed(self, *rows):
        with open(self.cache, "a") as f:
            for row in rows:
                f.write(json.dumps(row) + "\n")

    def cases(self, text):
        path = self.directory / "cases.sql"
        path.write_text(text)
        return str(path)

    def main(self, *argv):
        """`(exit message or None, stdout)` of one invocation."""
        stdout = io.StringIO()
        with (
            mock.patch.object(sys, "argv", ["bq_oracle.py", *argv, "--cache", str(self.cache)]),
            contextlib.redirect_stdout(stdout),
            contextlib.redirect_stderr(io.StringIO()),
        ):
            try:
                oracle.main()
            except SystemExit as exit:
                self.assertTrue(exit.code, "a refusal exits non-zero")
                return str(exit.code), stdout.getvalue()
        return None, stdout.getvalue()

    def assert_served(self, reply, *argv):
        """The reply comes from the cache."""
        refusal, stdout = self.main(*argv)
        self.assertIsNone(refusal)
        self.assertEqual(json.loads(stdout), reply)
        self.assertEqual(self.requests, [])


class TransportFailuresAreNotEvidence(OracleTest):
    def failure(self, status, message, reason=None):
        error = {"message": message}
        if reason:
            error["errors"] = [{"reason": reason, "message": message}]
        return http_error(status, {"error": error})

    def test_infrastructure_failures_are_neither_semantic_errors_nor_cache_entries(self):
        cache = self.open_cache()
        for status in (401, 403, 408, 429, 500, 503):
            self.reply = self.failure(status, "service unavailable")
            with self.assertRaisesRegex(RuntimeError, f"HTTP {status}"):
                oracle.make_cached_dry_run("token", cache, "")("SELECT 1")
        for reason in ("jobBackendError", "jobInternalError", "jobRateLimitExceeded", "timeout"):
            self.reply = self.failure(400, "request failed", reason)
            with self.assertRaisesRegex(RuntimeError, reason):
                oracle.make_real_verdict(cache, "")("token", "SELECT 1")
        self.assertEqual(cache.entries, {})

    def test_query_and_missing_table_errors_remain_available(self):
        for status, message in ((400, "Syntax error at [1:8]"), (404, "Table not found")):
            self.reply = self.failure(status, message)
            self.assertEqual(oracle.post("token", "SELECT 1", True, ""), (message, None, None))

    def test_unreadable_error_response_cannot_become_an_expected_error(self):
        for body in (
            b"gateway error", b"{}", b'{"error":{"message":null}}',
            b'{"error":{"message":"bad response","errors":["bad"]}}',
        ):
            self.reply = http_error(400, body)
            with self.assertRaisesRegex(RuntimeError, "HTTP 400 without"):
                oracle.post("token", "SELECT 1", True, "")


class ExecutedResultsMustBeComplete(OracleTest):
    JOB = {"projectId": "project", "jobId": "job-id", "location": "EU"}

    def test_incomplete_pages_and_error_arrays_never_enter_the_result_cache(self):
        cache = self.open_cache()
        for payload, message in (
            ({"jobComplete": False}, "has not completed"),
            ({}, "has not completed"),
            ({"jobComplete": True, "pageToken": "next", "rows": [{"f": [{"v": "1"}]}]}, "more result pages"),
            ({"jobComplete": True, "errors": [{"reason": "backendError", "message": "retry"}]}, "errors or warnings"),
            ({"jobComplete": True, "errors": [{"reason": "invalidQuery", "message": "warning"}]}, "errors or warnings"),
        ):
            self.reply = {**payload, "jobReference": self.JOB}
            with self.assertRaisesRegex(RuntimeError, message) as raised:
                oracle.make_real_verdict(cache, "")("token", "SELECT 1")
            self.assertIn('"jobId": "job-id"', str(raised.exception))
            self.assertIn('"location": "EU"', str(raised.exception))
        self.assertEqual(cache.entries, {})

    def test_completed_rows_empty_results_and_dml_are_preserved(self):
        for payload, expected in (
            ({"rows": [{"f": [{"v": "1"}, {"v": None}]}]}, (None, [["1", None]], None)),
            ({"totalRows": "0"}, (None, [], None)),
            ({"numDmlAffectedRows": "3"}, (None, [], "3")),
        ):
            self.reply = {"jobComplete": True, **payload}
            self.assertEqual(oracle.post("token", "SELECT 1", False, ""), expected)


class CaseFileIsTheStatement(OracleTest):
    """The bytes on the line are the bytes asked about."""

    LINES = [
        r"SELECT NET.IP_FROM_STRING('1.2.3.4\x00zz')",
        r"SELECT '\n'",
        r"SELECT '\\n'",
        r"SELECT '\\'",
        r"SELECT '\q'",
        r"SELECT FORMAT('%t', b'\x00')",
        "SELECT '\\'",
        "SELECT 1",
        "SELECT\t1",
    ]

    def test_a_line_is_read_sent_cached_and_printed_verbatim(self):
        path = self.cases("\n".join(self.LINES) + "\n")
        self.assertEqual(oracle.read_cases(path), self.LINES)
        self.reply = lambda _: http_error(400, {"error": {"message": "Unrecognized name at [1:8]"}})
        _, stdout = self.main("batch", path, "--no-parse-probe", "--workers", "1")
        self.assertEqual([(body["query"], body["dryRun"]) for _, _, body in self.sent()],
                         [(line, True) for line in self.LINES])
        self.assertEqual([key[3] for key in self.open_cache().entries], self.LINES)
        printed = [line.split("\t") for line in stdout.splitlines()]
        self.assertEqual([len(fields) for fields in printed], [4] * len(self.LINES))
        self.assertEqual([oracle.unescape(fields[0]) for fields in printed], self.LINES)

    def test_comments_and_blank_lines_are_skipped_and_tabs_survive(self):
        path = self.cases("# a comment\n\n  \nSELECT\t1\n   # indented comment\n")
        self.assertEqual(oracle.read_cases(path), ["SELECT\t1"])


class VerdictAgreesWithItsEvidence(unittest.TestCase):
    """No row may say the service took a statement it rejected."""

    SYNTAX_AT_PROBE = 'Syntax error: Expected end of input but got "@@" at [1:25]'

    def verdict(self, sql, reply, probed=SYNTAX_AT_PROBE):
        """The verdict on `sql`; the statement and its probe are each asked
        once, since every ask is a request under `--refresh`."""
        answers = {sql: reply, sql.rstrip() + " " + oracle.PROBE: probed}
        verdict = oracle.dry_verdict(answers.pop, sql)
        self.assertEqual(answers, {})
        return verdict

    def test_a_no_matching_signature_is_not_an_acceptance(self):
        # Measured 2026-08-13 against bigquerytest-503519.
        reply = (
            "No matching signature for function TO_JSON\n"
            "  Argument types: INT64, BOOL\n"
            "  Signature: TO_JSON(T1, [stringify_wide_numbers => BOOL])\n"
            "    Positional argument at 2 is invalid because argument "
            "`stringify_wide_numbers` can only be referred to by name at [1:8]"
        )
        answer, evidence = self.verdict("SELECT TO_JSON(1, TRUE)", reply)
        self.assertTrue(answer.startswith("POST_PARSE ERROR: No matching signature for function TO_JSON"), answer)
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
            answer, _ = self.verdict("SELECT 1", reply)
            self.assertTrue(answer.startswith("POST_PARSE ERROR: "), f"{reply}: {answer}")

    def test_an_accepted_statement_is_the_only_thing_called_accepts(self):
        answer, evidence = self.verdict("SELECT 1", None)
        self.assertEqual(answer, "ACCEPTS")
        self.assertIn("accepted outright", evidence)
        self.assertEqual(oracle.raw_verdict({"SELECT 1": None}.pop, "SELECT 1")[0], "ACCEPTS")

    def test_a_parser_rejection_stays_a_bare_error(self):
        reply = "Syntax error: Unexpected keyword FROM at [1:8]"
        answer, _ = self.verdict("SELECT FROM", reply, probed=reply)
        self.assertEqual(answer, "ERROR: Syntax error: Unexpected keyword FROM [at 1:8]")

    def test_an_account_reply_is_never_a_language_answer(self):
        reply = "Billing has not been enabled for this project."
        for probed in (reply, self.SYNTAX_AT_PROBE):
            answer, _ = self.verdict("INSERT INTO sq_scratch.t (a) VALUES (1)", reply, probed)
            self.assertEqual(answer, "ACCOUNT")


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
            "Syntax error: Unexpected end of script at [9:20]",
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


class TheEscapeCodec(OracleTest):
    def test_escape_round_trips_through_unescape_on_one_line(self):
        for text in (
            "", "plain", "\\", "\\\\", "\\n", "a\nb", "a\r\nb", "a\tb", r"SELECT '\q'",
            "trailing backslash \\", "SELECT '\\n'\nFROM\tt",
            "No matching signature\n  Argument types: INT64\tx",
        ):
            field = oracle.escape(text)
            self.assertNotRegex(field, "[\n\r\t]")
            self.assertEqual(oracle.unescape(field), text)

    def test_diff_signatures_reads_it_and_finds_the_oracle_when_run_isolated(self):
        # `-I` leaves the script's own directory off `sys.path`.
        sql = "SELECT ABS('a')"
        paths = [str(self.directory / name) for name in ("ours.tsv", "bq.tsv")]
        for path, overloads in zip(paths, (["INT64"], ["INT64", "FLOAT64"])):
            listing = "No matching signature for function ABS\n  Argument types: STRING" + "".join(
                f"\n  Signature: ABS({overload})" for overload in overloads
            )
            pathlib.Path(path).write_text(f"{sql}\tERROR\t{oracle.escape(listing)}\n")
        run = subprocess.run(
            [sys.executable, "-I", diff_signatures.__file__, *paths],
            capture_output=True, text=True, cwd=self.directory,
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


class AWriteIsAnExplicitAct(OracleTest):
    """It sends nothing without `--mutate`, and asks each question once."""

    PATH = "projects/%s/datasets/sq_scratch/tables"
    BODY = '{"tableReference": {"projectId": "%s", "datasetId": "sq_scratch", "tableId": "zz"}}'

    def test_nothing_is_sent_without_mutate_or_outside_the_fence(self):
        for argv, named in (
            ([self.PATH, "--method", "POST", "--body", self.BODY], "--mutate"),
            (["projects/%s/datasets/production/tables", "--mutate"], "'production'"),
            # The fence reads the path with the project substituted in.
            ([self.PATH, "--mutate", "--project", "someone-elses-prod"], "someone-elses-prod"),
        ):
            refusal, _ = self.main("rest-write", *argv)
            self.assertIn(named, refusal)
        self.assertEqual(self.requests, [])

    def test_the_project_substitution_reaches_the_path_and_the_body(self):
        self.main("rest-write", self.PATH, "--body", self.BODY, "--mutate")
        table = {"projectId": oracle.DEFAULT_PROJECT, "datasetId": "sq_scratch", "tableId": "zz"}
        self.assertEqual(self.sent(), [
            ("POST", f"{V2}{oracle.DEFAULT_PROJECT}/datasets/sq_scratch/tables", {"tableReference": table})
        ])

    def test_the_mutating_flags_are_refused_outside_the_mode(self):
        for flag in (
            ["--method", "POST"], ["--body", "{}"], ["--mutate"], ["--upload-data", "rows.csv"]
        ):
            refusal, _ = self.main("ask", "SELECT 1", *flag)
            self.assertIn("rest-write and nothing else", refusal)

    def test_the_method_the_path_and_the_body_all_separate_two_questions(self):
        table = {"tableId": "zz", "datasetId": "sq_scratch"}
        for method, path, body in (
            ("POST", self.PATH, table),
            ("PATCH", self.PATH, table),
            ("POST", self.PATH + "/zz", table),
            ("POST", self.PATH, {**table, "tableId": "yy"}),
        ):
            write = ("rest-write", path, "--method", method, "--mutate", "--body")
            refusal, _ = self.main(*write, json.dumps(body))
            self.assertIsNone(refusal)
            # One body typed two ways is one question.
            refusal, _ = self.main(*write, json.dumps(dict(reversed(body.items()))))
            self.assertIn("--refresh", refusal)
        self.assertEqual(len(self.requests), 4)


class AReplyIsKeyedByWhereItWasAsked(OracleTest):
    """The project and the default dataset decide what a statement names, so
    an answer from one is never served for another, in this run or the next."""

    def test_the_default_dataset_separates_two_dry_runs(self):
        self.reply = lambda body: http_error(
            400, {"error": {"message": f"answered in {body['defaultDataset']['datasetId']}"}}
        )
        cache = self.open_cache()
        for scope in ("a", "b", "a"):
            dry_run = oracle.make_cached_dry_run("token", cache, f"p.{scope}")
            self.assertEqual(dry_run("SELECT * FROM t"), f"answered in {scope}")
        self.assertEqual(len(self.requests), 2)
        self.assertEqual(self.open_cache().entries, {
            ("dry", oracle.DEFAULT_PROJECT, f"p.{scope}", "SELECT * FROM t"): f"answered in {scope}"
            for scope in ("a", "b")
        })

    def test_a_reply_reloads_under_the_project_that_answered_it(self):
        sql = "DELETE sq_scratch.t WHERE TRUE"
        oracle.use_project("smallquery-billing")
        self.open_cache().put("dry", "", sql, "answered in smallquery-billing")
        oracle.use_project(oracle.DEFAULT_PROJECT)
        reloaded = self.open_cache()
        self.assertFalse(reloaded.holds("dry", "", sql))
        oracle.use_project("smallquery-billing")
        self.assertEqual(reloaded.get("dry", "", sql), ("answered in smallquery-billing", True))


class WholeRepliesAreTheServiceBodies(OracleTest):
    """`raw`, `job`, `rest` and `rest-write` print what the service sent."""

    def test_each_mode_reaches_its_endpoint_in_the_runs_project(self):
        v2 = V2 + "smallquery-billing/"
        query = {"query": "SELECT 1", "useLegacySql": False}
        for argv, request in (
            (["raw", "SELECT 1"], ("POST", v2 + "queries", {**query, "dryRun": True})),
            (["raw", "SELECT 1", "--real"],
             ("POST", v2 + "queries", {**query, "dryRun": False, "timeoutMs": 120000,
                                       "maximumBytesBilled": "1073741824"})),
            (["job", "SELECT 1", "--default-dataset", "p.d"], ("POST", v2 + "jobs", {"configuration": {
                "dryRun": True,
                "query": {**query, "defaultDataset": {"projectId": "p", "datasetId": "d"}}}})),
            (["rest", "projects/%s/jobs/j"], ("GET", v2 + "jobs/j", None)),
            (["rest-write", "projects/%s/datasets/sq_run_x", "--method", "DELETE", "--mutate"],
             ("DELETE", v2 + "datasets/sq_run_x", None)),
        ):
            with self.subTest(argv=argv):
                self.requests.clear()
                refusal, stdout = self.main(*argv, "--project", "smallquery-billing")
                self.assertIsNone(refusal)
                self.assertEqual(json.loads(stdout), self.reply)
                self.assertEqual(self.sent(), [request])
                self.assertEqual(self.requests[0].get_header("Authorization"), "Bearer token")

    def test_an_error_body_is_the_reply_and_an_unreadable_one_is_named(self):
        for body, reply in (
            ({"error": {"code": 404}}, {"error": {"code": 404}}),
            (b"gateway error", {"httpStatus": 404, "body": "no JSON error body"}),
        ):
            self.reply = http_error(404, body)
            _, stdout = self.main("rest", "projects/%s/jobs/j", "--refresh")
            self.assertEqual(json.loads(stdout), reply)

    def test_an_empty_success_body_is_named_for_a_write_and_otherwise_never_cached(self):
        # The other modes serve a cached reply again, so a stand-in for the
        # missing body would later be printed as what the service said.
        self.reply = b""
        for argv in (["rest", "projects/%s/jobs/j"], ["raw", "SELECT 1"], ["job", "SELECT 1"]):
            with self.assertRaisesRegex(RuntimeError, "HTTP 204 and an empty body"):
                self.main(*argv)
        self.assertEqual(self.cache.read_text(), "")
        _, stdout = self.main(
            "rest-write", "projects/%s/datasets/sq_run_x", "--method", "DELETE", "--mutate"
        )
        self.assertEqual(json.loads(stdout), {"httpStatus": 204, "body": ""})


class LoadUploadsPreserveTheQuestion(OracleTest):
    def upload(self, data, *flags, dataset="sq_scratch"):
        """`(refusal, metadata)` of a load of `data`."""
        path = self.directory / "rows.csv"
        path.write_bytes(data)
        metadata = {"configuration": {"load": {"destinationTable": {
            "projectId": oracle.DEFAULT_PROJECT, "datasetId": dataset, "tableId": "upload",
        }}}}
        refusal, _ = self.main("rest-write", "projects/%s/jobs", "--body", json.dumps(metadata),
                               "--upload-data", str(path), *flags)
        return refusal, metadata

    def test_multipart_has_exact_metadata_and_binary_payload(self):
        data = b'"POINT(1 2)"\r\n\x00\xff'
        refusal, metadata = self.upload(data, "--mutate")
        self.assertIsNone(refusal)
        request, = self.requests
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

    def test_only_a_load_job_has_data(self):
        tables, jobs = "projects/%s/datasets/sq_scratch/tables", "projects/%s/jobs"
        load = '{"configuration": {"load": {}}}'
        for path, method, body, named in (
            (tables, "POST", load, "projects/PROJECT/jobs"),
            (jobs, "PUT", load, "requires POST"),
            (jobs, "POST", '{"configuration": {"query": {}}}', "configuration.load"),
        ):
            refusal, _ = self.main("rest-write", path, "--method", method, "--body", body,
                                   "--mutate", "--upload-data", "rows.csv")
            self.assertIn(named, refusal)
        self.assertEqual(self.requests, [])

    def test_the_cache_uses_contents_and_the_fence_precedes_the_upload(self):
        self.assertIn("--mutate", self.upload(b"POINT(1 2)\n")[0])
        self.assertIn("production", self.upload(b"POINT(1 2)\n", "--mutate", dataset="production")[0])
        self.assertEqual(self.requests, [])
        self.assertIsNone(self.upload(b"POINT(1 2)\n", "--mutate")[0])
        # The same load again is a second load, never the first's reply: it is
        # refused until asked for with --refresh.
        self.assertIn("--refresh", self.upload(b"POINT(1 2)\n", "--mutate")[0])
        self.assertIsNone(self.upload(b"POINT(3 4)\n", "--mutate")[0])
        self.assertEqual(len(self.requests), 2)


class CachedRepliesStayHits(OracleTest):
    """The cache already holds paid-for replies, so the key each mode and flag
    files a request under must not move."""

    SCOPE = {"project": "smallquery-billing", "default_dataset": "smallquery-billing.sq_scratch"}
    SCOPE_FLAGS = ("--project", "smallquery-billing", "--default-dataset", "sq_scratch")

    def test_keys_of_whole_replies(self):
        for row, argv in (
            ({"mode": "job-dry", "sql": "SELECT 1"}, ["job", "SELECT 1"]),
            ({"mode": 'job-dry+legacyabsent+paramPOSITIONAL+params[]+config{"a": 2, "b": 1}',
              "sql": "SELECT ?", **self.SCOPE},
             ["job", "SELECT ?", "--use-legacy-sql", "absent", "--parameter-mode", "POSITIONAL",
              "--query-parameters", "[]", "--query-config", '{"b": 1, "a": 2}', *self.SCOPE_FLAGS]),
            ({"mode": "raw-dry", "sql": "SELECT 1"}, ["raw", "SELECT 1"]),
            ({"mode": 'raw-real+JOB_CREATION_OPTIONAL+timeout0+fmt{"useInt64Timestamp": true}'
                      '+legacytrue+config{"maxResults": 1}', "sql": "SELECT 1"},
             ["raw", "SELECT 1", "--real", "--job-creation-mode", "JOB_CREATION_OPTIONAL",
              "--timeout-ms", "0", "--format-options", '{"useInt64Timestamp": true}',
              "--use-legacy-sql", "true", "--query-config", '{"maxResults": 1}']),
            ({"mode": "rest-get", "sql": "projects/%s/jobs/j"}, ["rest", "projects/%s/jobs/j"]),
        ):
            self.seed({**row, "reply": {"cached": row["mode"]}})
            self.assert_served({"cached": row["mode"]}, *argv)

    def assert_rows(self, argv, expected):
        """`ask` and `batch` print TSV: `(verdict, date)` per row is compared."""
        refusal, stdout = self.main(*argv)
        self.assertIsNone(refusal)
        self.assertEqual([tuple(line.split("\t")[1::2]) for line in stdout.splitlines()], expected)
        self.assertEqual(self.requests, [])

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
        self.assert_rows(["batch", self.cases("SELECT 1\nSELECT 3\n"), "--real"],
                         [('VALUE [["1"]]', "undated"), ('VALUE [["3"]]', "undated")])
        self.assert_rows(["ask", "SELECT 2", "--real", *self.SCOPE_FLAGS],
                         [('VALUE [["2"]]', "undated")])


class AQueryConfigCannotExecuteAQueryUnasked(OracleTest):
    def test_only_real_turns_the_dry_run_off(self):
        for value in ("false", "null", "0", '"false"'):
            refusal, _ = self.main("raw", "SELECT 1", "--query-config", f'{{"dryRun": {value}}}')
            self.assertIn("--real", refusal)
        self.assertEqual(self.requests, [])
        for config, flags in (('{"dryRun": true}', []), ('{"dryRun": false}', ["--real"])):
            self.assertIsNone(self.main("raw", "SELECT 1", "--query-config", config, *flags)[0])
        self.assertEqual([body["dryRun"] for _, _, body in self.sent()], [True, False])


class AnExecutedQueryHasABillingLimit(OracleTest):
    JOB = ["rest-write", "projects/%s/jobs", "--mutate", "--body"]

    def limits(self):
        """The limit of each request that was sent, `None` for one without."""
        queries = [body.get("configuration", {}).get("query", body) for _, _, body in self.sent()]
        self.requests.clear()
        return [query.get("maximumBytesBilled") for query in queries]

    def test_each_mode_that_executes_sends_the_limit(self):
        job = '{"configuration": {"query": {"query": "SELECT 1", "useLegacySql": false}}}'
        for argv in (
            ["ask", "SELECT 1", "--real"], ["batch", self.cases("SELECT 1\n"), "--real"],
            ["raw", "SELECT 1", "--real"], [*self.JOB, job],
            ["rest-write", "projects/%s/queries", "--mutate", "--body", '{"query": "SELECT 1"}'],
        ):
            with self.subTest(argv=argv):
                self.assertIsNone(self.main(*argv, "--refresh")[0])
                self.assertEqual(self.limits(), ["1073741824"])
                self.main(*argv, "--refresh", "--max-bytes-billed", "5000000000")
                self.assertEqual(self.limits(), ["5000000000"])

    def test_a_limit_in_the_request_is_the_one_that_holds(self):
        self.main("raw", "SELECT 1", "--real", "--query-config", '{"maximumBytesBilled": "7"}')
        self.main(*self.JOB, '{"configuration": {"query": {"maximumBytesBilled": "8"}}}')
        self.assertEqual(self.limits(), ["7", "8"])

    def test_a_request_that_executes_no_query_is_sent_as_it_is(self):
        view = '{"tableReference": {"tableId": "v"}, "view": {"query": "SELECT 1"}}'
        dry = '{"configuration": {"dryRun": true, "query": {"query": "SELECT 1"}}}'
        for argv in (
            ["ask", "SELECT 1"], ["raw", "SELECT 1"], ["job", "SELECT 1"], [*self.JOB, dry],
            [*self.JOB, '{"configuration": {"load": {}}}'],
            ["rest-write", "projects/%s/datasets/sq_scratch/tables", "--mutate", "--body", view],
        ):
            with self.subTest(argv=argv):
                self.main(*argv)
                self.assertNotIn("maximumBytesBilled", str(self.sent()))
                self.requests.clear()

    def test_the_limit_is_positive(self):
        for limit in ("0", "-1", "1GiB"):
            with self.subTest(limit=limit):
                self.main("ask", "SELECT 1", "--real", "--max-bytes-billed", limit)
                self.assertEqual(self.requests, [])

    def test_a_query_past_the_limit_is_no_answer_about_its_sql(self):
        message = "Query exceeded limit for bytes billed: 1000000. 10485760 or higher required."
        for error in (
            {"message": message, "errors": [{"reason": "bytesBilledLimitExceeded"}]},
            {"message": message + " at [1:11]", "errors": [{"reason": "invalidQuery"}]},
        ):
            self.reply = lambda _: http_error(400, {"error": error})
            self.assertIn("\tACCOUNT\t" + message, self.main("ask", "SELECT 1", "--real")[1])
            self.assertIn(message, self.main("raw", "SELECT 1", "--real")[1])
        self.assertEqual(self.cache.read_text(), "")


class QueryFlagsBindOnlyTheModesThatSendThem(OracleTest):
    def test_a_malformed_value_does_not_stop_a_mode_that_ignores_it(self):
        for flag in (["--use-legacy-sql", "nope"], ["--query-config", "{bad"]):
            for argv in (["ask", "SELECT 1"], ["rest", "projects/%s/jobs/j"]):
                refusal, stdout = self.main(*argv, *flag)
                self.assertIsNone(refusal)
                self.assertTrue(stdout)


class AStateChangeIsNeverReplayed(OracleTest):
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
        self.assertEqual(self.requests, [])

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
        self.assert_served({"cached": True}, "raw", self.SELECT, "--real")

    def test_a_cached_dry_run_of_a_create_is_served(self):
        self.seed({"mode": "raw-dry", "sql": self.CREATE, "reply": {"cached": True}})
        self.assert_served({"cached": True}, "raw", self.CREATE)
        self.seed({"mode": "dry", "sql": self.CREATE, "reply": None},
                  {"mode": "dry", "sql": self.CREATE + " " + oracle.PROBE,
                   "reply": 'Syntax error: Expected end of input but got "@@" at [1:37]'})
        refusal, stdout = self.main("ask", self.CREATE)
        self.assertIsNone(refusal)
        self.assertIn("ACCEPTS", stdout)
        self.assertEqual(self.requests, [])

    def test_refresh_executes_the_cached_create_and_its_reply_wins(self):
        self.seed({"mode": "raw-real", "sql": self.CREATE, "reply": self.CREATE_REPLY})
        refusal, stdout = self.main("raw", self.CREATE, "--real", "--refresh")
        self.assertIsNone(refusal)
        self.assertEqual([(body["query"], body["dryRun"]) for _, _, body in self.sent()],
                         [(self.CREATE, False)])
        self.assertEqual(json.loads(stdout)["fresh"], True)
        cache = self.open_cache()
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
        self.assert_served({"cached": True}, "rest", f"{self.TABLES}/zz")

    def test_a_real_batch_refuses_before_sending_anything(self):
        # The new statement comes first and would be sent before the cached
        # INSERT was reached, were the batch not checked as a whole.
        insert = "INSERT INTO sq_scratch.t (a) VALUES (1)"
        self.seed({"mode": "real", "sql": insert, "reply": [None, None, "1"]},
                  {"mode": "real", "sql": self.SELECT, "reply": [None, [["1"]], None]})
        cases = self.cases(f"SELECT 2\n{self.SELECT}\n{insert}\n")
        refusal, _ = self.main("batch", cases, "--real")
        self.assert_refused(refusal, insert)
        self.assertIn("affected 1 row(s) as DML", refusal)
        self.assertNotIn(self.SELECT, refusal)

    def test_a_state_change_listed_twice_in_a_real_batch_is_refused(self):
        drop = "DROP TABLE sq_scratch.t"
        cases = self.cases(f"{drop}\n{self.CREATE}\n{drop}\n")
        refusal, _ = self.main("batch", cases, "--real")
        self.assert_refused(refusal, "listed twice")
        cases = self.cases(f"{self.SELECT}\n{self.SELECT}\n")
        refusal, _ = self.main("batch", cases, "--real")
        self.assertIsNone(refusal)
        self.assertEqual([(body["query"], body["dryRun"]) for _, _, body in self.sent()],
                         [(self.SELECT, False)])

    def test_a_large_real_batch_needs_yes_really(self):
        cases = self.cases("".join(f"SELECT {n}\n" for n in range(11)))
        refusal, _ = self.main("batch", cases, "--real")
        self.assertIn("refusing to execute 11 real queries", refusal)
        self.assertEqual(self.requests, [])
        refusal, _ = self.main("batch", cases, "--real", "--yes-really")
        self.assertIsNone(refusal)
        self.assertEqual(len(self.requests), 11)

    def test_a_job_is_never_executed(self):
        refusal, _ = self.main("job", self.SELECT, "--real")
        self.assertIn("dry run only", refusal)
        self.assertEqual(self.requests, [])

    def test_the_date_column_is_when_the_reply_was_fetched(self):
        self.seed({"mode": "real", "sql": self.SELECT, "reply": [None, [["1"]], None],
                   "fetched": "2026-09-01T23:59:59+00:00"},
                  {"mode": "real", "sql": "SELECT 1", "reply": [None, [["1"]], None]})
        _, stdout = self.main("batch", self.cases(f"{self.SELECT}\nSELECT 1\n"), "--real")
        dates = [line.split("\t")[3] for line in stdout.splitlines()]
        self.assertEqual(dates, ["2026-09-01", "undated"])
        self.assertEqual(self.requests, [])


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


class AccountReplies(OracleTest):
    def test_one_is_never_cached(self):
        self.reply = lambda _: http_error(400, {"error": {"message": "Billing has not been enabled"}})
        for argv in (["ask", "SELECT 1"], ["ask", "SELECT 1", "--real"], ["raw", "SELECT 1"]):
            refusal, stdout = self.main(*argv)
            self.assertIsNone(refusal)
            self.assertIn("Billing has not been enabled", stdout)
        self.assertEqual(self.cache.read_text(), "")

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
