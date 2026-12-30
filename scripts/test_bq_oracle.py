#!/usr/bin/env python3
"""What `bq_oracle.py` must not get wrong about the question that it asks. Nothing here uses the network.

    python3 -m unittest discover -s scripts -p 'test_*.py'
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
import time
import unittest
from concurrent.futures import ThreadPoolExecutor
from unittest import mock

import bq_oracle as oracle
import diff_signatures

V2 = "https://bigquery.googleapis.com/bigquery/v2/projects/"
PROBED = 'Syntax error: Expected end of input but got "@@" at [1:25]'


def http_error(status, body):
    if not isinstance(body, bytes):
        body = json.dumps(body).encode()
    return oracle.urllib.error.HTTPError("https://bigquery.googleapis.com", status, "", {}, io.BytesIO(body))


def refusal(message, status=400, reason="invalidQuery"):
    return http_error(status, {"error": {"message": message, "errors": [{"reason": reason}]}})


class OracleTest(unittest.TestCase):
    """Runs with a cache of its own and `self.reply` as the answer of the service to every request: a
    JSON value, bytes, an exception, or a function from the body of the request to one of them."""

    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.directory = pathlib.Path(directory.name)
        self.cache = self.directory / "replies.jsonl"
        self.reply = {"fresh": True, "jobComplete": True}
        self.requests = []
        for target, name, fake in (
            (oracle.urllib.request, "urlopen", self.urlopen),
            (oracle, "access_token", lambda: "token"),
            (oracle, "MAX_BYTES_BILLED", oracle.MAX_BYTES_BILLED),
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
            (request.get_method(), request.full_url, request.data and json.loads(request.data))
            for request in self.requests
        ]

    def oracle(self, **settings):
        opened = oracle.Oracle(self.cache, **settings)
        self.addCleanup(opened.close)
        return opened

    def seed(self, *rows):
        with open(self.cache, "a") as file:
            file.writelines(json.dumps(row) + "\n" for row in rows)

    def cases(self, *lines):
        path = self.directory / "cases.sql"
        path.write_text("\n".join(lines) + "\n")
        return str(path)

    def main(self, *argv):
        """`(exit message or None, stdout)` of one run."""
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

    def assert_prints(self, reply, *argv):
        refused, stdout = self.main(*argv)
        self.assertIsNone(refused)
        self.assertEqual(json.loads(stdout), reply)

    def assert_refused(self, *argv, named):
        """Exits with a message that names this, and sends nothing."""
        before = len(self.requests)
        refused, stdout = self.main(*argv)
        self.assertIn(named, refused or "accepted")
        self.assertEqual((stdout, len(self.requests)), ("", before))


class ATokenIsSharedForMinutes(unittest.TestCase):
    def test_many_threads_start_gcloud_once_until_the_token_is_old(self):
        now, started = [1000.0], []

        def gcloud(command, **_):
            time.sleep(0.02)
            started.append(command)
            return mock.Mock(stdout=f"token {len(started)}\n")

        def tokens():
            with ThreadPoolExecutor(8) as pool:
                return set(pool.map(lambda _: oracle.access_token(), range(32)))

        with (
            mock.patch.object(oracle, "TOKEN", (None, 0)),
            mock.patch.object(oracle.subprocess, "run", gcloud),
            mock.patch.object(oracle.time, "time", lambda: now[0]),
        ):
            self.assertEqual(tokens(), {"token 1"})
            now[0] += oracle.TOKEN_SECONDS - 1
            self.assertEqual(tokens(), {"token 1"})
            now[0] += 1
            self.assertEqual(tokens(), {"token 2"})
        self.assertEqual(len(started), 2)

    def test_a_failure_of_gcloud_is_not_kept(self):
        failure = subprocess.CalledProcessError(1, "gcloud")
        with (
            mock.patch.object(oracle, "TOKEN", (None, 0)),
            mock.patch.object(oracle.subprocess, "run", side_effect=[failure, mock.Mock(stdout="token\n")]),
        ):
            self.assertRaises(subprocess.CalledProcessError, oracle.access_token)
            self.assertEqual(oracle.access_token(), "token")


class WhatIsNoAnswer(OracleTest):
    """It is neither an error of the statement nor kept."""

    def assert_raises(self, reply, error):
        self.reply = reply
        asking = self.oracle()
        for ask in (asking.dry_verdict, asking.real_verdict):
            with self.assertRaisesRegex(RuntimeError, error):
                ask("SELECT 1")
        self.assertEqual(self.cache.read_text(), "")

    def test_a_failure_of_the_service(self):
        for status in (401, 403, 408, 429, 500, 503):
            self.assert_raises(lambda _: refusal("unavailable", status), f"HTTP {status}")
        for reason in ("jobBackendError", "jobInternalError", "jobRateLimitExceeded", "timeout"):
            self.assert_raises(lambda _: refusal("failed", reason=reason), reason)

    def test_an_error_that_cannot_be_read(self):
        for body in (
            b"gateway error", b"{}", b'{"error":{"message":null}}',
            b'{"error":{"message":"bad response","errors":["bad"]}}',
        ):
            self.assert_raises(lambda _: http_error(400, body), "HTTP 400 without")

    def test_an_incomplete_result(self):
        for reply, error in (
            ({"jobComplete": False}, "has not completed"),
            ({}, "has not completed"),
            ({"jobComplete": True, "pageToken": "next", "rows": [{"f": [{"v": "1"}]}]}, "more result pages"),
            ({"jobComplete": True, "errors": [{"reason": "invalidQuery"}]}, "errors or warnings"),
        ):
            self.reply = {**reply, "jobReference": {"jobId": "job-id"}}
            with self.assertRaisesRegex(RuntimeError, f'"job-id".*{error}'):
                self.oracle().real_verdict("SELECT 1")
        self.assertEqual(self.cache.read_text(), "")

    def test_an_answer_about_the_account(self):
        for message in ("Billing has not been enabled", "QUOTA EXCEEDED for quota metric",
                        "Query exceeded limit for bytes billed: 1000000. at [1:11]"):
            self.reply = lambda _: refusal(message)
            for argv in (["ask", "SELECT 1"], ["ask", "SELECT 1", "--no-parse-probe"], ["ask", "SELECT 1", "--real"]):
                self.assertIn(f"\tACCOUNT\t{message}", self.main(*argv)[1])
            self.assertIn(message, self.main("raw", "SELECT 1")[1])
        self.assertEqual(self.cache.read_text(), "")


class AVerdictAgreesWithItsEvidence(OracleTest):
    def verdict(self, reply, probed=PROBED):
        """The verdict on a statement with this reply, and with this one after the probe."""
        self.cache.unlink(missing_ok=True)
        replies = iter([reply, probed])
        self.reply = lambda _: {} if (error := next(replies)) is None else refusal(error)
        return self.oracle().dry_verdict("SELECT 1")[0]

    def test_only_an_accepted_statement_is_called_so(self):
        self.assertEqual(self.verdict(None), "ACCEPTS")
        self.assertEqual(self.verdict(None, probed=None), "UNCONFIRMED")

    def test_what_moves_to_the_probe_came_after_the_parser(self):
        for reply in (
            "Unrecognized name: x at [1:8]",
            "ADD ROW DELETION POLICY clause is not supported.",
            "Syntax error: Unexpected braced constructor at [1:10]",
            # The message has more lines before its position.
            "No matching signature for function TO_JSON\n  Signature: TO_JSON(T1) at [1:8]",
        ):
            self.assertEqual(self.verdict(reply), f"POST_PARSE ERROR: {reply}")

    def test_what_stays_where_it_was_came_from_the_parser(self):
        for reply, verdict in (
            ("Syntax error: Unexpected keyword FROM at [1:8]", "ERROR: "),
            ('Syntax error: Unexpected "[" at [1:15]. If this is a table identifier, escape it', "ERROR: "),
            ("Syntax error: Unexpected keyword FROM", "UNCONFIRMED"),
        ):
            self.assertEqual(self.verdict(reply, reply), verdict + reply if verdict == "ERROR: " else verdict)

    def test_what_ends_too_early_is_not_probed(self):
        for end in ("script", "statement", "input"):
            for reply in (f"Syntax error: Unexpected end of {end} at [1:9]",
                          f'Syntax error: Expected ")" but got end of {end} at [1:9]'):
                self.assertEqual(self.verdict(reply, probed="is not asked for"), f"ERROR: {reply}")
        self.assertEqual(self.verdict(PROBED), f"POST_PARSE ERROR: {PROBED}")

    def test_an_execution_has_rows_or_a_number_of_changed_ones(self):
        for reply, verdict in (
            ({"rows": [{"f": [{"v": "1"}, {"v": None}]}]}, 'VALUE [["1", null]]'),
            ({"totalRows": "0"}, "VALUE []"),
            ({"numDmlAffectedRows": "3"}, "DML 3"),
        ):
            self.reply = {"jobComplete": True, **reply}
            self.assertEqual(self.oracle(refresh=True).real_verdict("SELECT 1")[0], verdict)


class ALineIsTheStatement(OracleTest):
    LINES = [
        r"SELECT NET.IP_FROM_STRING('1.2.3.4\x00zz')", r"SELECT '\n'", r"SELECT '\\n'", r"SELECT '\\'",
        r"SELECT '\q'", r"SELECT FORMAT('%t', b'\x00')", "SELECT '\\'", "SELECT 1", "SELECT\t1", "SELECT '\x85\u2028'",
    ]

    def test_it_is_sent_kept_and_printed_as_it_stands(self):
        path = self.cases("# a comment", "", "  ", "   # another", *self.LINES)
        self.reply = lambda _: refusal("Unrecognized name at [1:8]")
        _, stdout = self.main("batch", path, "--no-parse-probe", "--workers", "1")
        self.assertEqual([(body["query"], body["dryRun"]) for _, _, body in self.sent()],
                         [(line, True) for line in self.LINES])
        self.assertEqual([sql for _, _, sql in self.oracle().rows("dry")], self.LINES)
        printed = [line.split("\t") for line in stdout.rstrip("\n").split("\n")]
        self.assertEqual([len(fields) for fields in printed], [4] * len(self.LINES))
        self.assertEqual([oracle.unescape(fields[0]) for fields in printed], self.LINES)

    def test_any_text_is_one_field(self):
        for text in ("", "\\", "\\\\", "\\n", "a\nb", "a\r\nb", "a\tb", r"SELECT '\q'", "SELECT '\\n'\nFROM\tt \\"):
            self.assertNotRegex(oracle.escape(text), "[\n\r\t]")
            self.assertEqual(oracle.unescape(oracle.escape(text)), text)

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


class AWriteIsFenced(OracleTest):
    TABLES = "projects/%s/datasets/sq_scratch/tables"
    BODY = '{"tableReference": {"projectId": "%s", "datasetId": "sq_scratch", "tableId": "zz"}}'

    def test_only_fixtures_are_written(self):
        run = "projects/smallquery-billing/datasets"
        load = {"configuration": {"load": {"destinationTable": {"datasetId": "production"}}}}
        for method, path, body, named in (
            ("PATCH", "projects/bigquerytest-503519/datasets/sq_scratch/tables/zz", {"schema": {}}, None),
            ("DELETE", "projects/bigquerytest-503519/datasets/sq_scratch/tables/zz", None, None),
            ("DELETE", f"{run}/sq_run_ab12", None, None),
            ("POST", run, {"datasetReference": {"datasetId": "sq_run_ab12"}}, None),
            ("POST", run, {"datasetReference": {"datasetId": "sq_run_"}}, "'sq_run_'"),
            ("POST", "projects/production/datasets/sq_scratch/tables", None, "'production'"),
            ("PATCH", f"{run}/production/tables/t", None, "'production'"),
            # Only the body names where a load goes.
            ("POST", "projects/bigquerytest-503519/jobs", load, "'production'"),
            ("POST", run, {"tables": [{"projectId": "production"}]}, "'production'"),
            ("DELETE", f"{run}/sq_scratch", None, "no run created it"),
            ("DELETE", f"{run}/sq_scratch/?deleteContents=true", None, "no run created it"),
            ("POST", "datasets", None, "names no project"),
        ):
            with self.subTest(method=method, path=path, body=body):
                refused = oracle.write_refusal(method, path, body)
                self.assertIn(named, refused) if named else self.assertIsNone(refused)

    def test_nothing_is_sent_without_mutate_or_past_the_fence(self):
        write = ["rest-write", self.TABLES, "--body", self.BODY]
        self.assert_refused(*write, named="--mutate")
        # The fence reads the path with the project in it.
        self.assert_refused(*write, "--mutate", "--project", "production", named="'production'")
        for flag in (["--method", "POST"], ["--body", "{}"], ["--mutate"], ["--upload-data", "rows.csv"]):
            self.assert_refused("ask", "SELECT 1", *flag, named="are for rest-write")

    def test_the_project_is_put_into_the_path_and_the_body(self):
        self.main("rest-write", self.TABLES, "--body", self.BODY, "--mutate")
        table = {"projectId": oracle.DEFAULT_PROJECT, "datasetId": "sq_scratch", "tableId": "zz"}
        url = f"{V2}{oracle.DEFAULT_PROJECT}/datasets/sq_scratch/tables"
        self.assertEqual(self.sent(), [("POST", url, {"tableReference": table})])

    def upload(self, data, *flags, body={"configuration": {"load": {"destinationTable": {
            "projectId": "%s", "datasetId": "sq_scratch", "tableId": "upload"}}}}, path="projects/%s/jobs"):
        file = self.directory / "rows.csv"
        file.write_bytes(data)
        return "rest-write", path, "--body", json.dumps(body), "--upload-data", str(file), *flags

    def test_a_load_uploads_its_job_and_the_exact_data(self):
        data = b'"POINT(1 2)"\r\n\x00\xff'
        self.assert_refused(*self.upload(data), named="--mutate")
        self.assertIsNone(self.main(*self.upload(data, "--mutate"))[0])
        request, = self.requests
        self.assertEqual(request.full_url, "https://bigquery.googleapis.com/upload/bigquery/v2/projects/"
                         + oracle.DEFAULT_PROJECT + "/jobs?uploadType=multipart")
        head = f"Content-Type: {request.get_header('Content-type')}\r\n\r\n".encode()
        job, sent = email.parser.BytesParser(policy=email.policy.default).parsebytes(head + request.data).iter_parts()
        table = json.loads(job.get_payload(decode=True))["configuration"]["load"]["destinationTable"]
        self.assertEqual(table["projectId"], oracle.DEFAULT_PROJECT)
        self.assertEqual(sent.get_payload(decode=True), data)
        # The data is a part of the question.
        self.assert_refused(*self.upload(data, "--mutate"), named="--refresh")
        self.assertIsNone(self.main(*self.upload(b"POINT(3 4)\n", "--mutate"))[0])

    def test_only_a_load_job_has_data(self):
        for argv, named in (
            (self.upload(b"", "--mutate", path=self.TABLES), "projects/PROJECT/jobs"),
            (self.upload(b"", "--mutate", "--method", "PUT"), "requires POST"),
            (self.upload(b"", "--mutate", body={"configuration": {"query": {}}}), "configuration.load"),
        ):
            self.assert_refused(*argv, named=named)


class AReplyIsKeptUnderItsQuestion(OracleTest):
    SCOPE = {"project": "smallquery-billing", "default_dataset": "smallquery-billing.sq_scratch"}
    SCOPE_FLAGS = ("--project", "smallquery-billing", "--default-dataset", "sq_scratch")

    def test_each_mode_asks_its_endpoint_in_the_project(self):
        v2 = V2 + "smallquery-billing/"
        query = {"query": "SELECT 1", "useLegacySql": False}
        executed = {**query, "dryRun": False, "timeoutMs": 120000, "maximumBytesBilled": "1073741824"}
        dataset = {"defaultDataset": {"projectId": "p", "datasetId": "d"}}
        for argv, request in (
            (["raw", "SELECT 1"], ("POST", v2 + "queries", {**query, "dryRun": True})),
            (["raw", "SELECT 1", "--real"], ("POST", v2 + "queries", executed)),
            (["job", "SELECT 1", "--default-dataset", "p.d"],
             ("POST", v2 + "jobs", {"configuration": {"dryRun": True, "query": {**query, **dataset}}})),
            (["rest", "projects/%s/jobs/j"], ("GET", v2 + "jobs/j", None)),
            (["rest-write", "projects/%s/datasets/sq_run_x", "--method", "DELETE", "--mutate"],
             ("DELETE", v2 + "datasets/sq_run_x", None)),
        ):
            with self.subTest(argv=argv):
                self.requests.clear()
                self.assert_prints(self.reply, *argv, "--project", "smallquery-billing")
                self.assertEqual(self.sent(), [request])
                self.assertEqual(self.requests[0].get_header("Authorization"), "Bearer token")

    def test_a_reply_without_json_is_named(self):
        for reply, printed in (
            (http_error(404, {"error": {"code": 404}}), {"error": {"code": 404}}),
            (http_error(404, b"gateway error"), {"httpStatus": 404, "body": "no JSON error body"}),
            (b"", {"httpStatus": 204, "body": ""}),
        ):
            self.reply = reply
            self.assert_prints(printed, "rest", "projects/%s/jobs/j", "--refresh")

    def test_the_project_and_the_default_dataset_are_a_part_of_it(self):
        self.reply = lambda body: refusal(f"in {body.get('defaultDataset')}")
        scopes = [{"default_dataset": "a"}, {"default_dataset": "b"}, {"project": "smallquery-billing"}, {}]
        for _ in range(2):
            for scope in scopes:
                dataset = scope.get("default_dataset")
                self.assertIn(str(dataset), self.oracle(**scope).dry_run("SELECT * FROM t"))
        self.assertEqual(len(self.requests), len(scopes))

    def test_whole_replies_are_found_again(self):
        # Replies were paid for, so the key of a request must not change.
        config = '{"parameterMode": "POSITIONAL", "queryParameters": []}'
        for row, argv in (
            ({"mode": "job-dry", "sql": "SELECT 1"}, ["job", "SELECT 1"]),
            ({"mode": f"job-dry+config{config}", "sql": "SELECT ?", **self.SCOPE},
             ["job", "SELECT ?", "--query-config", config, *self.SCOPE_FLAGS]),
            ({"mode": "raw-dry", "sql": "SELECT 1"}, ["raw", "SELECT 1"]),
            ({"mode": 'raw-real+config{"maxResults": 1}', "sql": "SELECT 1"},
             ["raw", "SELECT 1", "--real", "--query-config", '{"maxResults": 1}']),
            ({"mode": "rest-get", "sql": "projects/%s/jobs/j"}, ["rest", "projects/%s/jobs/j"]),
        ):
            self.seed({**row, "reply": {"cached": row["mode"]}})
            self.assert_prints({"cached": row["mode"]}, *argv)
        self.assertEqual(self.requests, [])

    def test_verdicts_are_found_again_with_their_day(self):
        fetched = {"fetched": "2026-09-01T23:59:59+00:00"}
        unknown = "Unrecognized name: x at [1:8]"
        self.seed(
            {"mode": "dry", "sql": "SELECT 1", "reply": "an older reply"},
            {"mode": "dry", "sql": "SELECT 1", "reply": None, **fetched},
            {"mode": "dry", "sql": "SELECT 1 @@@@", "reply": PROBED},
            {"mode": "dry", "sql": "SELECT x", "reply": unknown, **self.SCOPE},
            {"mode": "dry", "sql": "SELECT x @@@@", "reply": PROBED, **self.SCOPE},
            {"mode": "real", "sql": "SELECT 1", "reply": [None, [["1"]], None], **fetched},
            # A pair is from before the number of changed rows was kept.
            {"mode": "real", "sql": "SELECT 3", "reply": [None, [["3"]]]},
        )
        with open(self.cache, "a") as file:
            file.write('{"mode": "dry", "sql": "SELECT 1", "rep\n')
        for argv, expected in (
            (["ask", "SELECT 1"], [["ACCEPTS", "2026-09-01"]]),
            (["ask", "SELECT 1", "--no-parse-probe"], [["ACCEPTS", "2026-09-01"]]),
            (["ask", "SELECT x", *self.SCOPE_FLAGS], [[f"POST_PARSE ERROR: {unknown}", "undated"]]),
            (["batch", self.cases("SELECT 1", "SELECT 3"), "--real"],
             [['VALUE [["1"]]', "2026-09-01"], ['VALUE [["3"]]', "undated"]]),
        ):
            refused, stdout = self.main(*argv)
            self.assertIsNone(refused)
            self.assertEqual([line.split("\t")[1::2] for line in stdout.splitlines()], expected)
        self.assertEqual(self.requests, [])


class AnExecutionIsAskedFor(OracleTest):
    JOB = ["rest-write", "projects/%s/jobs", "--mutate", "--body"]

    def test_only_real_turns_the_dry_run_off(self):
        for value in ("false", "null", "0", '"false"'):
            self.assert_refused("raw", "SELECT 1", "--query-config", f'{{"dryRun": {value}}}', named="--real")
        self.assert_refused("job", "SELECT 1", "--real", named="a dry run only")
        self.main("raw", "SELECT 1", "--query-config", '{"dryRun": true}')
        self.main("raw", "SELECT 1", "--query-config", '{"dryRun": false}', "--real")
        self.assertEqual([body["dryRun"] for _, _, body in self.sent()], [True, False])

    def test_a_large_batch_is_confirmed(self):
        batch = ["batch", self.cases(*(f"SELECT {n}" for n in range(11))), "--real"]
        self.assert_refused(*batch, named="11 queries")
        self.assertIsNone(self.main(*batch, "--yes-really")[0])
        self.assertEqual(len(self.requests), 11)

    def limits(self, *argv):
        """The limit of each query that this sends, `None` for one without."""
        self.requests.clear()
        self.main(*argv, "--refresh")
        return [body.get("configuration", {}).get("query", body).get("maximumBytesBilled")
                for _, _, body in self.sent()]

    def test_what_is_executed_has_a_billing_limit(self):
        for argv in (
            ["ask", "SELECT 1", "--real"], ["raw", "SELECT 1", "--real"],
            ["raw", "SELECT 1", "--real", "--query-config", '{"maximumBytesBilled": null}'],
            [*self.JOB, '{"configuration": {"query": {"query": "SELECT 1"}}}'],
            ["rest-write", "projects/%s/queries", "--mutate", "--body", '{"query": "SELECT 1"}'],
        ):
            with self.subTest(argv=argv):
                self.assertEqual(self.limits(*argv, "--max-bytes-billed", "5000000000"), ["5000000000"])
                with mock.patch.object(oracle, "MAX_BYTES_BILLED", 1 << 30):
                    self.assertEqual(self.limits(*argv), ["1073741824"])
        self.assertEqual(self.limits(*self.JOB, '{"configuration": {"query": {"maximumBytesBilled": "8"}}}'), ["8"])
        for limit in ("0", "-1", "1GiB"):
            self.assertEqual(self.limits("ask", "SELECT 1", "--real", "--max-bytes-billed", limit), [])

    def test_what_executes_no_query_has_none(self):
        view = '{"tableReference": {"tableId": "v"}, "view": {"query": "SELECT 1"}}'
        for argv in (
            ["raw", "SELECT 1"], ["job", "SELECT 1"], [*self.JOB, '{"configuration": {"load": {}}}'],
            [*self.JOB, '{"configuration": {"dryRun": true, "query": {"query": "SELECT 1"}}}'],
            ["rest-write", "projects/%s/datasets/sq_scratch/tables", "--mutate", "--body", view],
        ):
            with self.subTest(argv=argv):
                self.assertEqual(self.limits(*argv), [None])
                self.assertNotIn("maximumBytesBilled", str(self.sent()))


class AnActIsNeverReplayed(OracleTest):
    """A kept reply to it would say that it was done now."""

    CREATE = "CREATE TABLE sq_scratch.t (a INT64)"

    def test_an_executed_statement_that_ran_is_refused(self):
        self.seed({"mode": "raw-real", "sql": self.CREATE, "reply": {}, "fetched": "2026-09-20T10:00:00+00:00"},
                  {"mode": "real", "sql": self.CREATE, "reply": [None, [], None]},
                  {"mode": "raw-dry", "sql": self.CREATE, "reply": {"cached": True}})
        for named in ("--refresh", "fresh name", self.CREATE, "2026-09-20T10:00:00", str(self.cache)):
            self.assert_refused("raw", self.CREATE, "--real", named=named)
        # The new statement comes first, and would be sent before the refusal.
        self.assert_refused("batch", self.cases("SELECT 2", self.CREATE), "--real", named=self.CREATE)
        self.assert_prints({"cached": True}, "raw", self.CREATE)
        self.assertEqual(self.requests, [])
        self.assert_prints(self.reply, "raw", self.CREATE, "--real", "--refresh")
        self.assertEqual(self.oracle().row("raw-real", self.CREATE)["reply"], self.reply)

    def test_a_write_that_ran_is_refused(self):
        tables = "projects/%s/datasets/sq_scratch/tables"
        write = ["rest-write", tables, "--mutate", "--body"]
        for argv in (
            [*write, '{"a": 1, "b": 2}'], [*write, '{"a": 1, "b": 3}'], [*write, "{}", "--method", "PATCH"],
            ["rest-write", tables + "/zz", "--mutate", "--body", '{"a": 1, "b": 2}'],
        ):
            self.assertIsNone(self.main(*argv)[0])
            self.assert_refused(*argv, named="--refresh")
        self.assert_refused(*write, '{"b": 2, "a": 1}', named="--refresh")

    def test_a_statement_listed_twice_is_refused(self):
        self.assert_refused("batch", self.cases(self.CREATE, self.CREATE), "--real", named="listed twice")
        self.assertIsNone(self.main("batch", self.cases("SELECT 1", "SELECT 1"), "--real")[0])
        self.assertEqual(len(self.requests), 1)

    def test_what_surely_only_reads(self):
        for sql in (
            "SELECT 1", "  -- a comment\n/* another; */ select ';' AS s", "(SELECT 1) UNION ALL (SELECT 2)",
            "WITH x AS (SELECT 1) SELECT * FROM x;", "FROM t |> WHERE a = 'DROP TABLE t; x'",
            "SELECT \"\"\"a;\nb\"\"\" # DROP\n", "SELECT `a;b` FROM t",
            "CREATE TEMP FUNCTION f() AS (1); create temporary function g() AS (2); SELECT f() + g()",
        ):
            self.assertTrue(oracle.only_reads(sql), sql)
        for sql in (
            self.CREATE, "drop table t", "INSERT INTO t VALUES (1)", "SELECT 1; DROP TABLE t", "SELECT 1; SELECT 2",
            "MERGE t USING s ON TRUE WHEN MATCHED THEN DELETE", "BEGIN SELECT 1; END", "DECLARE x INT64",
            "EXPORT DATA OPTIONS() AS SELECT 1", "CALL p()", "", "CREATE TEMP TABLE t AS SELECT 1; SELECT 1",
            "CREATE TEMP FUNCTION f() AS (1); DELETE t WHERE TRUE", "CREATE FUNCTION d.f() AS (1); SELECT 1",
        ):
            self.assertFalse(oracle.only_reads(sql), sql)


if __name__ == "__main__":
    unittest.main()
