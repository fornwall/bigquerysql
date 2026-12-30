#!/usr/bin/env python3
"""Ask live BigQuery how it answers SQL, and keep every reply.

    python3 scripts/bq_oracle.py ask "SELECT 1"
    python3 scripts/bq_oracle.py batch cases.sql > replies.tsv

Needs the application-default credentials of Google Cloud. `batch` asks about each line of a file as
it stands, except comments (`#`). `ask` and `batch` print `<sql>\t<verdict>\t<evidence>\t<date>`, the
date being that of the reply; `raw`, `job` and `rest` print what the service sent. A request without
`--real` is a dry run.

BigQuery refuses a query that would bill more than `--max-bytes-billed`, which says nothing about its
SQL: like each answer about the account, that is an `ACCOUNT` reply, and is not kept.

What changes state is executed once: the kept reply is no answer to doing it again, so asking again
needs `--refresh` or a fresh name. `rest-write` also needs `--mutate`, and writes only to
`WRITE_PROJECTS`, there only to `sq_scratch` and to datasets that a run created as `sq_run_*`.
"""

import argparse
import collections
import contextlib
import datetime
import hashlib
import json
import pathlib
import re
import subprocess
import sys
import threading
import time
import urllib.error
import urllib.request
import uuid
from concurrent.futures import ThreadPoolExecutor

# smallquery's scripts share the file.
DEFAULT_CACHE = pathlib.Path.home() / ".cache/smallquery-bq-oracle/replies.jsonl"
DEFAULT_PROJECT = "bigquerytest-503519"
# What `send` puts on each query that is executed.
MAX_BYTES_BILLED = 1 << 30

# What BigQuery says about the account and not about the SQL.
ACCOUNT_MARKERS = (
    "Billing has not been enabled",
    "not allowed in the free tier",
    "Quota exceeded",
    "Exceeded rate limits",
    "User does not have permission",
    "Access Denied",
    "does not have bigquery.",
    "Permission denied",
    "billing account",
    "has not enabled BigQuery",
    "BigQuery Graph queries require a reservation",
    # In a script it has a position and the reason `invalidQuery`, like an error in the SQL.
    "Query exceeded limit for bytes billed",
)
# https://cloud.google.com/bigquery/docs/error-messages: failures of the service, even under HTTP 400.
INFRASTRUCTURE_REASONS = {
    "accessDenied", "backendError", "billingNotEnabled", "blocked", "internalError",
    "invalidUser", "jobBackendError", "jobInternalError", "jobRateLimitExceeded",
    "quotaExceeded", "rateLimitExceeded", "stopped", "tableUnavailable", "timeout",
}

WRITE_PROJECTS = (
    "bigquerytest-503519",
    "smallquery-billing",
    "smallquery-primary-free",
    "smallquery-secondary-free",
    "smallquery-primary-ondemand",
    "smallquery-secondary-ondemand",
)
WRITE_DATASET = re.compile(r"sq_scratch|sq_run_[a-z0-9_]+")

# Appended to a statement to see whether the parser reads all of it. `@@` begins a system variable.
PROBE = "@@@@"
# BigQuery adds a hint after the position of an `Unexpected "["`.
REPORTED_POSITION = re.compile(r" at \[(\d+):(\d+)\](?:\. If this is a table identifier, .*)?\Z")
ENDS_EARLY = re.compile(r"Syntax error: (?:.* but got|Unexpected) end of (?:script|statement|input)\b")

COMMENT_OR_QUOTED = re.compile(
    r"""(?P<comment>(?:--|\#)[^\n]*|/\*.*?(?:\*/|\Z))"""
    r"""|(?P<quote>\'\'\'|\"\"\"|['"`])(?:\\.|(?!(?P=quote)).)*(?:(?P=quote)|\Z)""",
    re.DOTALL,
)

# Tokens live an hour.
TOKEN_SECONDS = 600
TOKEN_LOCK = threading.Lock()
TOKEN = None, 0


def access_token():
    """A token that all threads share for some minutes, since `gcloud` takes a second of CPU time."""
    global TOKEN
    with TOKEN_LOCK:
        token, fetched = TOKEN
        # Not the monotonic clock, which stands still while the machine sleeps.
        if token is None or not 0 <= time.time() - fetched < TOKEN_SECONDS:
            fetched = time.time()
            token = subprocess.run(
                ["gcloud", "auth", "application-default", "print-access-token"],
                capture_output=True, text=True, check=True,
            ).stdout.strip()
            TOKEN = token, fetched
        return token


def escape(text):
    """`text` as one field of a line; `unescape` reverses it."""
    return text.replace("\\", "\\\\").replace("\n", "\\n").replace("\r", "\\r").replace("\t", "\\t")


def unescape(field):
    plain = {"\\n": "\n", "\\r": "\r", "\\t": "\t", "\\\\": "\\"}
    return re.sub(r"\\[nrt\\]", lambda match: plain[match[0]], field)


def sorted_json(value):
    return json.dumps(value, sort_keys=True)


def now():
    return datetime.datetime.now(datetime.timezone.utc).isoformat(timespec="seconds")


def reported_position(reply):
    """The `(line, column)` at which a reply ends, or `None`."""
    position = REPORTED_POSITION.search(reply or "")
    return position and (int(position[1]), int(position[2]))


def is_account_reply(reply):
    """Whether an error message, or the whole reply that holds one, is about the account."""
    if isinstance(reply, dict):
        reply = (reply.get("error") or {}).get("message")
    elif isinstance(reply, (list, tuple)):
        reply = reply[0]
    return any(marker.lower() in (reply or "").lower() for marker in ACCOUNT_MARKERS)


def only_reads(sql):
    """Whether `sql` surely is a query, with the temporary functions that it defines, and no DDL, DML,
    EXPORT, CALL or script."""
    plain = COMMENT_OR_QUOTED.sub(lambda match: " " if match["comment"] else " '' ", sql)
    *definitions, query = [part for part in plain.split(";") if part.strip()] or [""]
    return bool(re.match(r"(?i)\s*(\(|(SELECT|WITH|FROM|GRAPH)\b)", query)) and all(
        re.match(r"(?i)\s*CREATE\s+TEMP(ORARY)?\s+(AGGREGATE\s+)?FUNCTION\b", part) for part in definitions
    )


def with_billing_limit(body):
    """`body` with a limit on the query that it executes, if it sets none itself."""
    if isinstance(body, dict):
        job = body.get("configuration") or body
        query = job.get("query")
        query = body if isinstance(query, str) else query
        if query and job.get("dryRun") is not True and query.get("maximumBytesBilled") is None:
            query["maximumBytesBilled"] = str(MAX_BYTES_BILLED)
    return body


def send(token, method, url, body=None, content_type="application/json"):
    """The open response to a request, whose `body` is JSON or the bytes to send."""
    headers = {"Authorization": f"Bearer {token}"}
    if body is not None:
        headers["Content-Type"] = content_type
        if not isinstance(body, bytes):
            body = json.dumps(with_billing_limit(body)).encode()
    request = urllib.request.Request(url, data=body, method=method, headers=headers)
    return urllib.request.urlopen(request, timeout=180)


def whole_reply(method, url, body=None, content_type="application/json"):
    """What the service sent, also if that is an error."""
    try:
        with send(access_token(), method, url, body, content_type) as response:
            text = response.read()
            return json.loads(text) if text else {"httpStatus": response.status, "body": ""}
    except urllib.error.HTTPError as error:
        with error, contextlib.suppress(ValueError):
            return json.load(error)
        return {"httpStatus": error.code, "body": "no JSON error body"}


class Oracle:
    """Asks in one project, with one default dataset, and keeps the replies in a file with a line of
    JSON for each, of which the last one about a request counts."""

    def __init__(self, cache=DEFAULT_CACHE, project=DEFAULT_PROJECT, default_dataset="", refresh=False):
        parts = default_dataset.split(".") if default_dataset else []
        if len(parts) > 2 or not all(parts):
            sys.exit(f"--default-dataset: expected DATASET or PROJECT.DATASET, not {default_dataset!r}")
        self.project = project
        self.default_dataset = f"{project}.{default_dataset}" if len(parts) == 1 else default_dataset
        self.refresh = refresh
        self.sent = 0
        self.lock = threading.Lock()
        self.modes = {}
        self.path = pathlib.Path(cache)
        self.path.parent.mkdir(parents=True, exist_ok=True)
        # Without a buffer, since the lines of several runs must not mix.
        self.file = open(self.path, "ab", buffering=0)

    def close(self):
        self.file.close()

    def url(self, path, upload=False):
        """The URL of a path of the API, in which `%s` is the project."""
        service = "https://bigquery.googleapis.com/" + ("upload/" if upload else "")
        return service + "bigquery/v2/" + path.replace("%s", self.project)

    def rows(self, mode):
        """The rows of `mode`, read when they are first needed: those of all modes are over a GB."""
        with self.lock:
            if mode not in self.modes:
                rows = self.modes[mode] = {}
                start = b'{"mode": %s, ' % json.dumps(mode).encode()
                with open(self.path, "rb") as file:
                    for line in file:
                        if line.startswith(start):
                            # A run that was interrupted leaves a part of a line.
                            with contextlib.suppress(json.JSONDecodeError):
                                row = json.loads(line)
                                place = row.get("project", DEFAULT_PROJECT), row.get("default_dataset", "")
                                rows[*place, row["sql"]] = row
            return self.modes[mode]

    def row(self, mode, sql):
        return self.rows(mode).get((self.project, self.default_dataset, sql))

    def date(self, mode, sql):
        """The day of the reply: today for one that is not kept."""
        row = self.row(mode, sql)
        return (row.get("fetched") or "undated" if row else now())[:10]

    def kept(self, mode, sql):
        """The row that answers a request. Exits if it is of an act, since that did not happen now."""
        row = None if self.refresh else self.row(mode, sql)
        kind = mode.split("+")[0]
        if row and kind not in ("dry", "raw-dry", "job-dry", "rest-get"):
            if kind not in ("real", "raw-real") or not only_reads(sql):
                sys.exit(
                    f"bq_oracle: this request changes state, and ran before: {escape(sql)[:300]}\n"
                    f"({mode}, project {self.project}, {row.get('fetched') or 'undated'}, in {self.path})\n"
                    "Nothing was sent. Pass --refresh to execute it again, or use a fresh name."
                )
        return row

    def ask(self, mode, sql, fetch):
        """The reply to a request, which is kept unless it is about the account."""
        if row := self.kept(mode, sql):
            return row["reply"]
        reply = fetch()
        with self.lock:
            self.sent += 1
        if not is_account_reply(reply):
            row = {"mode": mode, "sql": sql, "reply": reply, "fetched": now()}
            if self.project != DEFAULT_PROJECT:
                row["project"] = self.project
            if self.default_dataset:
                row["default_dataset"] = self.default_dataset
            rows = self.rows(mode)
            with self.lock:
                rows[self.project, self.default_dataset, sql] = row
                self.file.write(json.dumps(row).encode() + b"\n")
        return reply

    def query(self, sql, **config):
        """The body of a `jobs.query`, or the query of a job."""
        body = {"query": sql, "useLegacySql": False}
        if self.default_dataset:
            project, dataset = self.default_dataset.split(".")
            body["defaultDataset"] = {"projectId": project, "datasetId": dataset}
        return body | config

    def post(self, sql, dry):
        """`(error, rows, rows that DML changed)`; raises for what is no complete answer."""
        body = self.query(sql, dryRun=dry, **({} if dry else {"timeoutMs": 120000}))
        try:
            with send(access_token(), "POST", self.url("projects/%s/queries"), body) as response:
                reply = json.load(response)
        except urllib.error.HTTPError as failure:
            code = f"HTTP {failure.code}"
            try:
                with failure:
                    error = json.load(failure)["error"]
                message = error["message"]
                reasons = {item.get("reason") for item in error.get("errors", [])} & INFRASTRUCTURE_REASONS
                if not message:
                    raise ValueError
            except (ValueError, KeyError, TypeError, AttributeError) as malformed:
                raise RuntimeError(f"{code} without an error message") from malformed
            if reasons or failure.code in (401, 403, 408, 429) or failure.code >= 500:
                raise RuntimeError(f"the request failed: {code} {sorted(reasons)}: {message}") from failure
            return message, None, None
        if dry:
            return None, None, None
        # `errors` may hold warnings, so it says neither that the query failed nor that it did not.
        for is_wrong, why in (
            (reply.get("jobComplete") is not True, "it has not completed"),
            (reply.get("pageToken"), "it has more result pages"),
            (reply.get("errors"), f"it has errors or warnings: {json.dumps(reply.get('errors'))}"),
        ):
            if is_wrong:
                raise RuntimeError(f"no answer from {sorted_json(reply.get('jobReference'))}: {why}")
        rows = [[cell.get("v") for cell in row.get("f", [])] for row in reply.get("rows", [])]
        return None, rows, reply.get("numDmlAffectedRows")

    def dry_run(self, sql):
        """The error of a dry run, or `None`."""
        return self.ask("dry", sql, lambda: self.post(sql, True)[0])

    def dry_verdict(self, sql):
        """`(verdict, evidence)` of a dry run: `ACCEPTS`, `ERROR: …` from the parser, `POST_PARSE
        ERROR: …` from what comes after it, `ACCOUNT` or `UNCONFIRMED`.

        No text says whether an error is the parser's, so `PROBE` is appended. If the answer becomes a
        syntax error there, the parser had read all of the statement. If the error stays where it was,
        it is the parser's own. Only what ends too early is not asked again: its error is at the end.
        """
        reply = self.dry_run(sql)
        if is_account_reply(reply):
            return "ACCOUNT", reply
        if reply and ENDS_EARLY.match(reply):
            return f"ERROR: {reply}", reply
        probed = self.dry_run(f"{sql.rstrip()} {PROBE}")
        evidence = f"{reply or 'accepted outright'}; with `{PROBE}` appended: {probed}"
        if (probed or "").startswith("Syntax error:") and PROBE[:2] in probed:
            return f"POST_PARSE ERROR: {reply}" if reply else "ACCEPTS", evidence
        if probed == reply and reported_position(reply):
            return f"ERROR: {reply}", evidence
        return "UNCONFIRMED", evidence

    def raw_verdict(self, sql):
        """`(verdict, evidence)` of a dry run without the probe: half of the requests, for statements
        of which it is known that they parse."""
        reply = self.dry_run(sql)
        verdict = "ACCEPTS" if reply is None else "ACCOUNT" if is_account_reply(reply) else f"ERROR: {reply}"
        return verdict, reply or "accepted outright"

    def real_verdict(self, sql):
        """`(verdict, evidence)` of an execution: `VALUE <rows>`, `DML <rows changed>`, or as above."""
        reply = self.ask("real", sql, lambda: self.post(sql, False))
        # Old rows lack the third value.
        error, rows, changed = (*reply, None)[:3]
        if error is not None:
            return "ACCOUNT" if is_account_reply(error) else f"ERROR: {error}", error
        return f"VALUE {json.dumps(rows)}" if changed is None else f"DML {changed}", "executed"


def fields(value):
    """The `(key, value)` of each field of a JSON value, at any depth."""
    if isinstance(value, dict):
        for item in value.items():
            yield item
            yield from fields(item[1])
    elif isinstance(value, list):
        for item in value:
            yield from fields(item)


def write_refusal(method, path, body):
    """Why this write must not be sent, or `None`. The body counts too: a load job names its
    destination only there."""
    path = path.split("?")[0].strip("/")
    named = re.findall(r"(?:^|/)(project|dataset)s/([^/]+)", path)
    named += [(key[:-2], value) for key, value in fields(body) if key in ("projectId", "datasetId")]
    if "project" not in dict(named):
        return f"rest-write: {path!r} names no project"
    for kind, name in named:
        if kind == "project" and name not in WRITE_PROJECTS:
            return f"rest-write: project {name!r} is not one for fixtures: {', '.join(WRITE_PROJECTS)}"
        if kind == "dataset" and not WRITE_DATASET.fullmatch(str(name)):
            return f"rest-write: dataset {name!r} is neither sq_scratch nor a run's own sq_run_*"
    if method == "DELETE" and path.endswith("/datasets/sq_scratch"):
        return "rest-write: sq_scratch is shared, and no run created it; delete the table"
    return None


def write_request(oracle, args):
    """`(cache mode, cache key, request)` of a write that is allowed."""
    method = args.method or "POST"
    body = None if args.body is None else json.loads(args.body.replace("%s", oracle.project))
    if refusal := write_refusal(method, args.target.replace("%s", oracle.project), body):
        sys.exit(refusal)
    if not args.mutate:
        sys.exit(f"rest-write: {method} {args.target} changes the service; pass --mutate if you mean it")
    key = f"{args.target}\n{sorted_json(body)}"
    if args.upload_data is None:
        return f"rest-{method.lower()}", key, (method, oracle.url(args.target), body)
    if method != "POST" or not re.fullmatch(r"projects/[^/?]+/jobs", args.target):
        sys.exit("--upload-data requires POST to projects/PROJECT/jobs")
    if not isinstance(((body or {}).get("configuration") or {}).get("load"), dict):
        sys.exit("--upload-data requires configuration.load in --body")
    data = pathlib.Path(args.upload_data).read_bytes()
    boundary = uuid.uuid4().hex
    parts = (
        f"--{boundary}\r\nContent-Type: application/json; charset=UTF-8\r\n\r\n{json.dumps(body)}"
        f"\r\n--{boundary}\r\nContent-Type: application/octet-stream\r\n\r\n".encode()
        + data + f"\r\n--{boundary}--\r\n".encode()
    )
    url = oracle.url(args.target, upload=True) + "?uploadType=multipart"
    key += f"\n{hashlib.sha256(data).hexdigest()}"
    return "rest-upload-load", key, (method, url, parts, f"multipart/related; boundary={boundary}")


def query_request(oracle, args):
    """`(cache mode, cache key, request)` of the `jobs.query` of `raw`, or of the `jobs.insert` of
    `job`, whose reply has `statistics.query`."""
    config = json.loads(args.query_config or "{}")
    if args.real and args.mode == "job":
        sys.exit("job: a dry run only, since what is executed leaves a job")
    if not args.real and config.get("dryRun", True) is not True:
        sys.exit("--query-config: a dryRun other than true executes the query; pass --real")
    mode = f"{args.mode}-real" if args.real else f"{args.mode}-dry"
    mode += f"+config{sorted_json(config)}" if config else ""
    if args.mode == "job":
        body = {"configuration": {"query": oracle.query(args.target, **config), "dryRun": True}}
        return mode, args.target, ("POST", oracle.url("projects/%s/jobs"), body)
    run = {"dryRun": False, "timeoutMs": 120000} if args.real else {"dryRun": True}
    body = oracle.query(args.target, **run | config)
    return mode, args.target, ("POST", oracle.url("projects/%s/queries"), body)


def print_whole_reply(oracle, args):
    if args.mode == "rest":
        mode, key, request = "rest-get", args.target, ("GET", oracle.url(args.target))
    else:
        request_of = write_request if args.mode == "rest-write" else query_request
        mode, key, request = request_of(oracle, args)
    print(json.dumps(oracle.ask(mode, key, lambda: whole_reply(*request)), indent=2, sort_keys=True))


def read_cases(path):
    """Each line that is neither blank nor a comment, as it stands."""
    lines = pathlib.Path(path).read_text().split("\n")
    return [line for line in lines if line.strip() and not line.lstrip().startswith("#")]


def print_verdicts(oracle, args):
    cases = [args.target] if args.mode == "ask" else read_cases(args.target)
    if args.real:
        if len(cases) > 10 and not args.yes_really:
            sys.exit(f"{len(cases)} queries, billed for 10 MB each or more; pass --yes-really if you mean it")
        # A refusal comes before anything is sent.
        for sql, count in collections.Counter(cases).items():
            oracle.kept("real", sql)
            if count > 1 and not oracle.refresh and not only_reads(sql):
                sys.exit(f"bq_oracle: listed twice, and changes state; --refresh executes both: {sql}")
        # One after the other: a statement may need what the one before it did.
        verdicts = [oracle.real_verdict(sql) for sql in cases]
    else:
        verdict = oracle.raw_verdict if args.no_parse_probe else oracle.dry_verdict
        with ThreadPoolExecutor(args.workers) as pool:
            verdicts = list(pool.map(verdict, cases))
    for sql, (verdict, evidence) in zip(cases, verdicts):
        date = oracle.date("real" if args.real else "dry", sql)
        print("\t".join([escape(sql), escape(verdict), escape(evidence), date]))
    print(f"{len(cases)} statements, {oracle.sent} requests; replies in {oracle.path}", file=sys.stderr)


def positive_int(text):
    if int(text) <= 0:
        raise ValueError
    return int(text)


def main():
    global MAX_BYTES_BILLED
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    add = parser.add_argument
    add("mode", choices=["ask", "batch", "raw", "job", "rest", "rest-write"])
    add("target", help="the SQL (ask, raw, job), a file of cases (batch), or a path of the v2 API in "
        "which %%s is the project (rest, rest-write)")
    add("--project", default=DEFAULT_PROJECT,
        help="ask there and bill to it; the default has no billing account, and answers DML with ACCOUNT")
    add("--default-dataset", default="", metavar="[PROJECT.]DATASET", help="of tables that name none")
    add("--real", action="store_true", help="execute, which costs money and may change data")
    add("--max-bytes-billed", type=positive_int, default=MAX_BYTES_BILLED, metavar="BYTES",
        help="for each query that is executed, or for a script as a whole (default: 1 GiB)")
    add("--cache", default=DEFAULT_CACHE)
    add("--refresh", action="store_true", help="ask again for what has a reply")
    add("--no-parse-probe", action="store_true",
        help="ask, batch: one request for each case, if it is known that all of them parse")
    add("--yes-really", action="store_true", help="batch --real: more than 10 cases")
    add("--workers", type=int, default=8)
    add("--query-config", metavar="JSON", help="raw, job: fields to add to the query, such as formatOptions "
        "or parameterMode; an empty queryParameters has job report undeclaredQueryParameters")
    writes = [
        add("--mutate", action="store_true", help="rest-write: do change the service"),
        add("--method", choices=["POST", "PATCH", "PUT", "DELETE"],
            help="rest-write: POST if not given"),
        add("--body", metavar="JSON", help="rest-write: %%s is the project here too"),
        add("--upload-data", metavar="FILE", help="rest-write: the data of the load job in --body"),
    ]
    args = parser.parse_args()
    if args.mode != "rest-write" and any(getattr(args, write.dest) for write in writes):
        sys.exit(f"{', '.join(write.option_strings[0] for write in writes)} are for rest-write")

    MAX_BYTES_BILLED = args.max_bytes_billed
    oracle = Oracle(args.cache, args.project, args.default_dataset, args.refresh)
    try:
        run = print_verdicts if args.mode in ("ask", "batch") else print_whole_reply
        run(oracle, args)
    finally:
        oracle.close()


if __name__ == "__main__":
    try:
        main()
    except (OSError, RuntimeError) as error:
        sys.exit(f"error: {error}")
