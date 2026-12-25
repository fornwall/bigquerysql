#!/usr/bin/env python3
"""Ask live BigQuery how it answers SQL, caching every reply.

    python3 scripts/bq_oracle.py ask "SELECT 1"
    python3 scripts/bq_oracle.py batch cases.sql > replies.tsv

Needs Google Cloud application-default credentials. Requests bill to
`DEFAULT_PROJECT` unless `--project` names another. Record what a reply shows
in an offline test: tests and CI run without credentials.

Dry runs are the default. `--real` is metered and may mutate data;
`rest-write` additionally requires `--mutate` and writes only inside a fence:
a project in `WRITE_PROJECTS`, and the `sq_scratch` dataset or a dataset the
run created as `sq_run_*`.
`rest-write --upload-data FILE` sends a multipart load with `--body` metadata.

BigQuery refuses a query that would bill more than 1 GiB, and stops a script
before the statement that would take it past that. `--max-bytes-billed` sets
another limit. Such a refusal says nothing about the SQL: it is an `ACCOUNT`
reply, and is never cached.

Replies are keyed by mode, project, default dataset, and exact SQL. `batch`
sends each non-comment line verbatim. Output is TSV:
`<sql>\t<verdict>\t<evidence>\t<date>`, the date being when the reply was
fetched (`undated` for a cache row older than fetch timestamps).

A cached reply to a dry run, a `rest` GET, or an executed read-only query is
served again. One to an executed request that changes state -- DDL, DML, a
script, any `rest-write` -- is refused, not replayed: replaying it would report
a CREATE or DROP that did not run now. Pass `--refresh` to execute it again, or
use a fresh name so it is a new request.

`ask` and `batch` tell parser, post-parse, and account failures apart by
probing rather than interpreting messages; see `parser_verdict`.
"""

import argparse
import datetime
import hashlib
import json
import os
import pathlib
import re
import subprocess
import sys
import threading
import urllib.error
import urllib.request
import uuid
from concurrent.futures import ThreadPoolExecutor

# Named for smallquery, where this tool started: the replies already in it were
# paid for, and smallquery's scripts read the same file.
DEFAULT_CACHE = pathlib.Path.home() / ".cache/smallquery-bq-oracle/replies.jsonl"
DEFAULT_PROJECT = "bigquerytest-503519"
PROJECT = DEFAULT_PROJECT
EXECUTION_TIMEOUT_MS = 120000
DEFAULT_MAX_BYTES_BILLED = 1 << 30
MAX_BYTES_BILLED = DEFAULT_MAX_BYTES_BILLED


def use_project(project):
    """Point every request in this run at `project`."""
    global PROJECT
    PROJECT = project


def use_max_bytes_billed(limit):
    """Let no query of this run bill more than `limit` bytes."""
    global MAX_BYTES_BILLED
    MAX_BYTES_BILLED = limit


# Measured account-layer replies; false positives would discard semantic evidence.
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

# ErrorProto reasons describe infrastructure failures even under HTTP 400.
# https://cloud.google.com/bigquery/docs/error-messages
INFRASTRUCTURE_REASONS = {
    "accessDenied", "backendError", "billingNotEnabled", "blocked", "internalError",
    "invalidUser", "jobBackendError", "jobInternalError", "jobRateLimitExceeded",
    "quotaExceeded", "rateLimitExceeded", "stopped", "tableUnavailable", "timeout",
}


# The projects set aside for fixtures, which `write_refusal` fences writes into.
WRITE_PROJECTS = (
    "bigquerytest-503519",
    "smallquery-billing",
    "smallquery-primary-free",
    "smallquery-secondary-free",
    "smallquery-primary-ondemand",
    "smallquery-secondary-ondemand",
)
SCRATCH_DATASET = "sq_scratch"
MINTED_DATASET = re.compile(r"^sq_run_[a-z0-9_]+$")
WRITE_METHODS = ("POST", "PATCH", "PUT", "DELETE")


def escape(s):
    """`s` as one TSV field; `unescape` reverses it."""
    return s.replace("\\", "\\\\").replace("\n", "\\n").replace("\r", "\\r").replace("\t", "\\t")


def unescape(s):
    out, i = [], 0
    while i < len(s):
        if s[i] == "\\" and i + 1 < len(s):
            out.append({"n": "\n", "r": "\r", "t": "\t", "\\": "\\"}.get(s[i + 1], "\\" + s[i + 1]))
            i += 2
        else:
            out.append(s[i])
            i += 1
    return "".join(out)


def access_token():
    return subprocess.run(
        ["gcloud", "auth", "application-default", "print-access-token"],
        capture_output=True, text=True, check=True,
    ).stdout.strip()


def is_account_reply(reply):
    if reply is None:
        return False
    folded = reply.lower()
    return any(m.lower() in folded for m in ACCOUNT_MARKERS)


def canonical_default_dataset(spec):
    """Canonicalize the cache key's dataset scope."""
    if not spec:
        return ""
    parts = spec.split(".")
    if len(parts) > 2 or not all(parts):
        sys.exit(f"--default-dataset: expected DATASET or PROJECT.DATASET, not {spec!r}")
    return spec if len(parts) == 2 else f"{PROJECT}.{spec}"


def dataset_reference(default_dataset):
    project, _, dataset = default_dataset.partition(".")
    return {"datasetId": dataset, "projectId": project}


# Modes whose cached reply is an answer to a question and not a record of an
# act. Every other mode executed something; see `replay_hazard`.
REPLAYABLE_MODES = ("dry", "raw-dry", "job-dry", "rest-get")
EXECUTED_QUERY_MODES = ("real", "raw-real")
# First keywords of a statement that only reads. Anything else -- DDL, DML,
# EXPORT, CALL, a script -- is taken to change state when the reply is silent.
READ_ONLY_KEYWORDS = ("SELECT", "WITH", "FROM", "GRAPH", "(")


COMMENT_OR_QUOTED = re.compile(
    r"""(?P<comment>(?:--|\#)[^\n]*|/\*.*?(?:\*/|\Z))"""
    r"""|(?P<quote>\'\'\'|\"\"\"|['"`])(?:\\.|(?!(?P=quote)).)*(?:(?P=quote)|\Z)""",
    re.DOTALL,
)


def without_literals(sql):
    """`sql` with comments dropped and each quoted literal or identifier blanked,
    so a `;` or a keyword inside one is not read as syntax."""
    return COMMENT_OR_QUOTED.sub(lambda match: " " if match["comment"] else " '' ", sql)


def keyword_mutation(sql):
    """Why `sql` is taken to change state, read from its text alone, or `None`."""
    statements = [s for s in without_literals(sql).split(";") if s.strip()]
    if len(statements) > 1:
        return f"its text is a script of {len(statements)} statements"
    first = re.match(r"\s*(\(|[A-Za-z_]\w*)", statements[0] if statements else "")
    keyword = first.group(1).upper() if first else ""
    if keyword in READ_ONLY_KEYWORDS:
        return None
    return f"its first keyword is {keyword or 'missing'}, which is not one of " + "/".join(
        READ_ONLY_KEYWORDS
    )


def query_mutation(sql, entry):
    """Why an executed query's cached `entry` records a state change, or `None`.

    The reply decides when it says: a `jobs.query` body carries
    `numDmlAffectedRows`/`dmlStats` for DML, a job's statistics carry
    `statementType` and `ddlOperationPerformed`, and a `real` entry is
    `[reply, rows, dml_rows]`. A `jobs.query` reply to DDL or a script says
    nothing, so the statement's text decides then, erring towards refusal.
    """
    if isinstance(entry, list) and len(entry) > 2 and entry[2] is not None:
        return f"its cached reply affected {entry[2]} row(s) as DML"
    if isinstance(entry, dict):
        statistics = (entry.get("statistics") or {}).get("query") or {}
        for place in (entry, statistics):
            statement_type = place.get("statementType")
            if statement_type == "SELECT":
                return None
            if statement_type:
                return f"its cached reply has statementType {statement_type}"
        for place in (entry, statistics):
            for key in ("numDmlAffectedRows", "dmlStats", "ddlOperationPerformed"):
                if place.get(key) is not None:
                    return f"its cached reply carries {key}"
    return keyword_mutation(sql)


def replay_hazard(mode, key, entry):
    """Why serving the cached `entry` again would misreport a state change, or
    `None` when replaying it is the intended "ask once" behaviour."""
    base = mode.split("+", 1)[0]
    if base in REPLAYABLE_MODES:
        return None
    if base in EXECUTED_QUERY_MODES:
        return query_mutation(key, entry)
    # rest-post/put/patch/delete, rest-upload-load, and any mode added later.
    return f"it is a {mode} request, which rest-write sends only to change the service"


def sorted_json(value):
    return json.dumps(value, sort_keys=True)


def now_utc():
    return datetime.datetime.now(datetime.timezone.utc).isoformat(timespec="seconds")


class Cache:
    """Replies on disk, keyed by `(mode, project, default dataset, exact SQL)`.

    JSONL and append-only, so an interrupted sweep keeps every answer it paid
    for; a later line for the same key wins, which is what `--refresh` writes.
    Each row records when it was `fetched`; rows written before that field
    existed are undated. A hit that `replay_hazard` objects to exits instead of
    being served.
    """

    def __init__(self, path, enabled=True, refresh=False):
        self.path = pathlib.Path(path)
        self.enabled = enabled
        self.refresh = refresh
        self.entries = {}
        self.fetched = {}
        self.hits = 0
        self.misses = 0
        self.lock = threading.Lock()
        self.handle = None
        if not enabled:
            return
        self.path.parent.mkdir(parents=True, exist_ok=True)
        # `a+` creates the file; reads need the position moved to the start.
        self.handle = open(self.path, "a+")
        self.handle.seek(0)
        for line in self.handle:
            try:
                row = json.loads(line)
            except json.JSONDecodeError:
                continue
            key = (
                row["mode"],
                row.get("project", DEFAULT_PROJECT),
                row.get("default_dataset", ""),
                row["sql"],
            )
            self.entries[key] = row["reply"]
            self.fetched[key] = row.get("fetched")

    def holds(self, mode, default_dataset, sql):
        """Whether `get` would find this key in the cache."""
        if not self.enabled or self.refresh:
            return False
        with self.lock:
            return (mode, PROJECT, default_dataset, sql) in self.entries

    def replay_refusal(self, mode, default_dataset, sql):
        """The message refusing a hit on this key, or `None` if it may be
        served (or is not a hit at all)."""
        if not self.holds(mode, default_dataset, sql):
            return None
        key = (mode, PROJECT, default_dataset, sql)
        why = replay_hazard(mode, sql, self.entries[key])
        if why is None:
            return None
        fetched = self.fetched[key]
        shown = escape(sql)
        if len(shown) > 300:
            shown = shown[:300] + "..."
        return (
            f"  {shown}\n"
            f"    cached as mode {mode}, project {PROJECT}"
            + (f", default dataset {default_dataset}" if default_dataset else "")
            + f", {'fetched ' + fetched if fetched else 'fetch time unrecorded'}, in {self.path};"
            f" changes state because {why}"
        )

    def get(self, mode, default_dataset, sql):
        """`(reply, whether it is cached)`."""
        refusal = self.replay_refusal(mode, default_dataset, sql)
        if refusal:
            self.close()
            sys.exit(refused_replays([refusal]))
        if not self.holds(mode, default_dataset, sql):
            return None, False
        with self.lock:
            self.hits += 1
            return self.entries[mode, PROJECT, default_dataset, sql], True

    def fetched_on(self, mode, default_dataset, sql):
        """The UTC date the reply now held for this key was fetched: `None` for
        a row older than fetch timestamps, and today for a reply this run asked
        for and did not cache (an account-layer one)."""
        with self.lock:
            fetched = self.fetched.get((mode, PROJECT, default_dataset, sql), now_utc())
        return fetched[:10] if fetched else None

    def put(self, mode, default_dataset, sql, reply):
        with self.lock:
            self.misses += 1
            key = (mode, PROJECT, default_dataset, sql)
            self.entries[key] = reply
            self.fetched[key] = now_utc()
            if self.handle:
                row = {"mode": mode, "sql": sql, "reply": reply, "fetched": self.fetched[key]}
                if PROJECT != DEFAULT_PROJECT:
                    row["project"] = PROJECT
                if default_dataset:
                    row["default_dataset"] = default_dataset
                self.handle.write(json.dumps(row) + "\n")
                self.handle.flush()

    def close(self):
        if self.handle:
            self.handle.close()
            self.handle = None

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.close()


def refused_replays(refusals):
    """The exit message for cached state changes that were asked for again."""
    return (
        "bq_oracle: refusing to replay a cached reply to a request that changes state; "
        "nothing was sent.\n"
        + "\n".join(refusals)
        + "\nThe cached reply records an execution that was not this one: serving it would "
        "report a CREATE, DROP, DML or write that did not run now. Pass --refresh to execute "
        "it again (metered, and not necessarily idempotent), or use a fresh name so it is a "
        "new request."
    )


def api(path, upload=False):
    """The URL of a v2 REST `path`, in which `%s` stands for the run's project."""
    return (
        f"https://bigquery.googleapis.com/{'upload/' if upload else ''}bigquery/v2/"
        + path.replace("%s", PROJECT)
    )


def with_billing_limit(body):
    """`body` with `MAX_BYTES_BILLED` on the query that it executes, if it does
    and names no limit of its own. BigQuery applies none to a dry run."""
    if not isinstance(body, dict):
        return body
    configuration = body.get("configuration")
    if isinstance(configuration, dict) and isinstance(configuration.get("query"), dict):
        query, dry = configuration["query"], configuration.get("dryRun")
    elif isinstance(body.get("query"), str):
        query, dry = body, body.get("dryRun")
    else:
        return body
    if dry is True or query.get("maximumBytesBilled") is not None:
        return body
    limited = {**query, "maximumBytesBilled": str(MAX_BYTES_BILLED)}
    return limited if query is body else {**body, "configuration": {**configuration, "query": limited}}


def send(token, method, url, body=None, content_type="application/json"):
    """The open response to one authorized request; an error status raises
    `HTTPError`. `body` is JSON to encode, or bytes to send as they are."""
    headers = {"Authorization": f"Bearer {token}"}
    data = None
    body = with_billing_limit(body)
    if body is not None:
        data = body if isinstance(body, bytes) else json.dumps(body).encode()
        headers["Content-Type"] = content_type
    request = urllib.request.Request(url, data=data, method=method, headers=headers)
    return urllib.request.urlopen(request, timeout=180)


def whole_reply(method, url, body=None, content_type="application/json", empty_success=False):
    """The reply to one request as the service sent it, an error's included;
    nothing is read out of it here.

    `rest-write` alone passes `empty_success`, for the 204 a DELETE answers
    with: it gets the status named in place of a body, which is safe because a
    write's reply is never served again. Elsewhere an empty body raises, since
    a stand-in would be cached and replayed as something the service said.
    """
    try:
        with send(access_token(), method, url, body, content_type) as response:
            text = response.read()
            if text:
                return json.loads(text)
            if empty_success:
                return {"httpStatus": response.status, "body": ""}
            raise RuntimeError(
                f"BigQuery answered {method} {url} with HTTP {response.status} and an empty "
                "body; no reply was cached"
            )
    except urllib.error.HTTPError as e:
        try:
            return json.load(e)
        except Exception:
            return {"httpStatus": e.code, "body": "no JSON error body"}


def post(token, sql, dry, default_dataset):
    """Return `(error, complete rows, affected DML rows)`; refuse partial results."""
    body = {"query": sql, "dryRun": dry, "useLegacySql": False}
    if not dry:
        body["timeoutMs"] = EXECUTION_TIMEOUT_MS
    if default_dataset:
        body["defaultDataset"] = dataset_reference(default_dataset)
    try:
        with send(token, "POST", api("projects/%s/queries"), body) as response:
            if dry:
                return None, None, None
            payload = json.load(response)
    except urllib.error.HTTPError as e:
        try:
            with e:
                error = json.load(e)["error"]
            message = error["message"]
            infrastructure = next((
                item.get("reason") for item in error.get("errors", [])
                if item.get("reason") in INFRASTRUCTURE_REASONS
            ), None)
        except (ValueError, KeyError, TypeError, AttributeError) as malformed:
            raise RuntimeError(f"BigQuery returned HTTP {e.code} without a JSON error message") from malformed
        if not isinstance(message, str) or not message:
            raise RuntimeError(f"BigQuery returned HTTP {e.code} without an error message")
        if infrastructure or e.code in (401, 403, 408, 429) or e.code >= 500:
            reason = f", {infrastructure}" if infrastructure else ""
            raise RuntimeError(f"BigQuery request failed (HTTP {e.code}{reason}): {message}") from e
        return message, None, None

    job = sorted_json(payload.get("jobReference") or {})
    if payload.get("jobComplete") is not True or payload.get("pageToken"):
        why = "has not completed" if payload.get("jobComplete") is not True else "has more result pages"
        raise RuntimeError(
            f"BigQuery query {why}; jobReference={job}. "
            "Retrieve the complete result with jobs.getQueryResults; no result was cached."
        )
    if payload.get("errors"):
        # jobs.query errors[] may contain warnings, so it is not a final verdict.
        # https://cloud.google.com/bigquery/docs/reference/rest/v2/jobs/query
        raise RuntimeError(
            f"BigQuery returned errors or warnings; jobReference={job}: "
            f"{json.dumps(payload['errors'])}. Inspect the job's final status; no result was cached."
        )
    rows = [[cell.get("v") for cell in row.get("f", [])] for row in payload.get("rows", [])]
    return None, rows, payload.get("numDmlAffectedRows")


def raw_or_job_request(args, default_dataset):
    """`(cache mode, path, body)` of the `jobs.query` that `raw` sends or the
    dry-run `jobs.insert` that `job` sends.

    `job` is the only surface carrying `statistics.query`, a `QueryResponse`
    having no statistics at all. An executed one would be metered and would
    leave a job behind.

    Each option that is given goes on the request and in the cache mode. The
    default `useLegacySql`, `false`, does not go in the mode: the replies
    cached before the option existed stay hits.
    """
    is_job = args.mode == "job"
    query = {"query": args.target}
    mode = ["job-dry" if is_job else "raw-real" if args.real else "raw-dry"]
    if default_dataset:
        query["defaultDataset"] = dataset_reference(default_dataset)
    if not is_job:
        query["dryRun"] = not args.real
        if args.real:
            query["timeoutMs"] = EXECUTION_TIMEOUT_MS
        if args.job_creation_mode:
            query["jobCreationMode"] = args.job_creation_mode
            mode.append(args.job_creation_mode)
        if args.timeout_ms is not None:
            query["timeoutMs"] = args.timeout_ms
            mode.append(f"timeout{args.timeout_ms}")
        if args.format_options is not None:
            query["formatOptions"] = json.loads(args.format_options)
            if not isinstance(query["formatOptions"], dict):
                sys.exit("--format-options: expected a JSON object")
            mode.append(f"fmt{sorted_json(query['formatOptions'])}")
    if args.use_legacy_sql != "absent":
        query["useLegacySql"] = json.loads(args.use_legacy_sql)
    if query.get("useLegacySql") is not False:
        mode.append(f"legacy{args.use_legacy_sql}")
    if is_job:
        if args.parameter_mode:
            query["parameterMode"] = args.parameter_mode
            mode.append(f"param{args.parameter_mode}")
        parameters = json.loads(args.query_parameters or "null")
        if parameters is not None:
            query["queryParameters"] = parameters
            mode.append(f"params{sorted_json(parameters)}")
    config = json.loads(args.query_config or "null")
    if config:
        if not is_job and not args.real and config.get("dryRun", True) is not True:
            sys.exit("--query-config: a dryRun other than true executes the query; pass --real")
        query.update(config)
        mode.append(f"config{sorted_json(config)}")
    if is_job:
        body = {"configuration": {"query": query, "dryRun": True}}
        return "+".join(mode), "projects/%s/jobs", body
    return "+".join(mode), "projects/%s/queries", query


def named_ids(path, body):
    """`(projects, datasets)` a write names, in its path and anywhere in its body.

    Neither alone is the destination: a load job's
    `configuration.load.destinationTable` names one the path never mentions,
    which is why the body walk is by key at any depth.
    """
    projects, datasets = [], []
    parts = path.split("?", 1)[0].strip("/").split("/")
    for i, part in enumerate(parts[:-1]):
        if part == "projects":
            projects.append(parts[i + 1])
        elif part == "datasets":
            datasets.append(parts[i + 1])

    def walk(node):
        if isinstance(node, dict):
            for key, value in node.items():
                if key == "projectId" and isinstance(value, str):
                    projects.append(value)
                elif key == "datasetId" and isinstance(value, str):
                    datasets.append(value)
                else:
                    walk(value)
        elif isinstance(node, list):
            for item in node:
                walk(item)

    walk(body)
    return projects, datasets


def write_refusal(method, path, body):
    """Why this write must not be sent, or `None`."""
    if method not in WRITE_METHODS:
        return f"rest-write sends {'/'.join(WRITE_METHODS)}; a GET is `rest`, which cannot mutate"
    projects, datasets = named_ids(path, body)
    if not projects:
        return f"rest-write: {path!r} names no project; a write states the one it lands in"
    for project in projects:
        if project not in WRITE_PROJECTS:
            return (
                f"rest-write: refusing to write to project {project!r}, which is not one of "
                f"{', '.join(WRITE_PROJECTS)} -- the only projects a fixture may live in"
            )
    for dataset in datasets:
        if dataset != SCRATCH_DATASET and not MINTED_DATASET.match(dataset):
            return (
                f"rest-write: refusing to write to dataset {dataset!r}. A fixture lives in "
                f"{SCRATCH_DATASET} or in a dataset this run minted, and a minted one is named "
                f"sq_run_<suffix> so this check can tell the two apart from a dataset nobody here "
                f"created"
            )
    tail = path.split("?", 1)[0].strip("/").split("/")
    if method == "DELETE" and tail[-2:-1] == ["datasets"] and tail[-1] == SCRATCH_DATASET:
        return (
            f"rest-write: refusing to delete {SCRATCH_DATASET}; it is shared and no run created "
            f"it. Delete the table, or the dataset this run minted"
        )
    return None


def multipart_load(metadata, data):
    """The `(body, content type)` that uploads `data` as the load job `metadata`."""
    boundary = "smallquery-oracle-" + uuid.uuid4().hex
    body = (
        f"--{boundary}\r\nContent-Type: application/json; charset=UTF-8\r\n\r\n".encode()
        + json.dumps(metadata).encode()
        + f"\r\n--{boundary}\r\nContent-Type: application/octet-stream\r\n\r\n".encode()
        + data
        + f"\r\n--{boundary}--\r\n".encode()
    )
    return body, f"multipart/related; boundary={boundary}"


def make_cached_dry_run(token, cache, default_dataset):
    """`dry_run(sql)`: the dry-run reply to `sql`, or `None` when BigQuery
    accepted it, answered from `cache` when it can. Every verdict below asks
    through one of these, the `@@@@` probe included."""

    def dry_run(sql):
        reply, hit = cache.get("dry", default_dataset, sql)
        if hit:
            return reply
        reply, _, _ = post(token, sql, True, default_dataset)
        # An account-level reply is never cached: storing it would make the
        # miss permanent, since the next run would never re-ask.
        if not is_account_reply(reply):
            cache.put("dry", default_dataset, sql, reply)
        return reply

    return dry_run


# Appended to an accepted input to prove the parser reached the end of it.
# Four `@` and not two, because `@@` opens a system-variable reference and so
# is not a syntax error everywhere.
PROBE = "@@@@"
# How GoogleSQL's parser spells the end-of-input token, the entry point
# deciding which of the three. The REST dry run answers with the first.
END_OF_INPUT = ("end of script", "end of statement", "end of input")


def end_position(sql):
    """The 1-based `(line, column)` the parser reports when it runs out of input.

    One past the last *non-whitespace* character: the tokenizer skips trailing
    whitespace before noticing there is nothing left. Columns count code points
    and a tab ends at a multiple of 8, as in upstream's `AdvanceOneChar`;
    `Position::in_source` in `src/error.rs` is the same rule.
    """
    lines = re.split("\r\n|\r|\n", sql.rstrip())
    return len(lines), len(lines[-1].expandtabs(8)) + 1


BRACKET_HINT = (
    ". If this is a table identifier, escape the name with `, e.g. `table.name` rather than "
    "[table.name]."
)


def without_bracket_hint(reply):
    """`reply` without the hint the service appends after `Unexpected "["`'s
    position. The parser does not write it, and bigquerysql renders it outside
    `Error::upstream_string()`."""
    return reply.removesuffix(BRACKET_HINT) if reply is not None else None


def reported_position(reply):
    """The `(line, column)` in a reply's trailing ` at [L:C]`, or None."""
    reply = without_bracket_hint(reply)
    if reply is None or not reply.endswith("]") or " at [" not in reply:
        return None
    line, _, column = reply.rpartition(" at [")[2][:-1].partition(":")
    return (int(line), int(column)) if line.isdigit() and column.isdigit() else None


def rejected_at_end_of_input(sql, reply):
    """Whether `reply` is the parser refusing `sql` for being *truncated*.

    `"yes"`, `"no"`, or `"unconfirmed"` when the signals disagree.

    The `@@@@` probe in `parser_verdict` is unsound for this shape: a truncated
    input fails *at* end of input, so appending anything necessarily moves the
    reply, which the probe would read as acceptance. No probe is sent here;
    three signals must agree instead:

    1. the reply is a `Syntax error:`, so it came from the parser's own error
       reporting rather than the analyzer's, the catalog's or billing's;
    2. it names *end of input* as the offending token, which means every real
       token was consumed and the state still was not an accepting one; and
    3. the position it reports is exactly `end_position(sql)`.

    (2) alone is what makes this sound; a post-parse rejection cannot satisfy
    it, having had no offending token. (1) and (3) make it checkable. (1) and
    (2) holding while (3) does not is a state nobody has an account of, so it
    answers `"unconfirmed"` rather than guessing.
    """
    if reply is None or not reply.startswith("Syntax error:"):
        return "no"
    if not any(f"Unexpected {eoi}" in reply or f"but got {eoi}" in reply for eoi in END_OF_INPUT):
        return "no"
    return "yes" if reported_position(reply) == end_position(sql) else "unconfirmed"


def upstream_error(reply):
    """BigQuery's `<message> at [L:C]` rewritten as `ERROR: <message> [at L:C]`,
    which is what `Error::upstream_string()` renders."""
    reply = without_bracket_hint(reply)
    if reply.endswith("]") and " at [" in reply:
        head, _, position = reply.rpartition(" at [")
        return f"ERROR: {head} [at {position[:-1]}]"
    return f"ERROR: {reply}"


def parser_verdict(dry_run, sql, reply):
    """`(verdict, evidence)` for whether GoogleSQL's parser accepts `sql`, whose
    dry-run reply is `reply`.

    Whether a reply came from the parser cannot be read off its text, so
    appending `@@@@` asks the question directly:

    - the reply becomes a syntax error at the `@@@@`: the parser reached the
      end of the original input, so whatever the first reply was came after the
      parse. `ACCEPTS`.
    - a positioned reply does not move: the input was rejected before the end
      mattered. `ERROR: …`. Repeated unpositioned replies are inconclusive.

    Anything else is `UNCONFIRMED`, which asserts nothing.

    The probe's one blind spot is decided before it runs, by
    `rejected_at_end_of_input`, whose `"unconfirmed"` is a refusal to answer
    rather than a fall-through back to the probe that cannot read it.
    """
    truncated = rejected_at_end_of_input(sql, reply)
    if truncated != "no":
        seen = f"{reply}; not probed: a syntax error at end of input, which `{PROBE}` cannot leave alone"
        return (upstream_error(reply) if truncated == "yes" else "UNCONFIRMED"), seen
    probed = dry_run(sql.rstrip() + " " + PROBE)
    seen = f"{'accepted outright' if reply is None else reply}; with `{PROBE}` appended: {probed}"
    if probed is not None and probed.startswith("Syntax error:") and PROBE[:2] in probed:
        return "ACCEPTS", seen
    if reply is not None and probed == reply and reported_position(reply) is not None:
        return upstream_error(reply), seen
    return "UNCONFIRMED", seen


def dry_verdict(dry_run, sql):
    """`(verdict, evidence)` for one statement, dry run.

    `parser_verdict`'s `ACCEPTS` is about the parser alone, so it is split here
    by the unprobed reply: `ACCEPTS` for no reply at all, `POST_PARSE ERROR: …`
    when the parser read the whole input and something after it refused.
    `ERROR: …` stays the parser's own rejection, and an account-layer reply is
    `ACCOUNT` before any of that.
    """
    reply = dry_run(sql)
    answer, evidence = parser_verdict(dry_run, sql, reply)
    if is_account_reply(reply):
        return "ACCOUNT", evidence
    if answer == "ACCEPTS" and reply is not None:
        return f"POST_PARSE {upstream_error(reply)}", evidence
    return answer, evidence


def raw_verdict(dry_run, sql):
    """`(verdict, evidence)` without the `@@@@` probe — `--no-parse-probe`.

    Two requests become one, which halves a sweep. **Only ever right for input
    whose parse is not in doubt**: without the probe a parser rejection and a
    post-parse one cannot be told apart, which suits a signature sweep and must
    not be used for a syntax question.
    """
    reply = dry_run(sql)
    if reply is None:
        return "ACCEPTS", "accepted outright"
    if is_account_reply(reply):
        return "ACCOUNT", reply
    return f"ERROR: {reply}", reply


def make_real_verdict(cache, default_dataset):
    """`real_verdict` with the cache attached.

    Cached under `("real", project, default dataset, sql)` with the
    `(reply, rows, dml_rows)` triple as the value, so re-running a real sweep
    replays from disk and meters nothing. A stored pair predates `dml_rows`.
    """

    def real_verdict(token, sql):
        """`(verdict, evidence)`, executed: `VALUE <rows>`, or `DML <n>`."""
        entry, hit = cache.get("real", default_dataset, sql)
        if hit:
            reply, rows, dml_rows = (*entry, None)[:3]
        else:
            reply, rows, dml_rows = post(token, sql, False, default_dataset)
            # Never cached, for the reason `make_cached_dry_run` gives.
            if not is_account_reply(reply):
                cache.put("real", default_dataset, sql, [reply, rows, dml_rows])
        if reply is None:
            if dml_rows is not None:
                return f"DML {dml_rows}", "executed"
            return f"VALUE {json.dumps(rows)}", "executed"
        if is_account_reply(reply):
            return "ACCOUNT", reply
        return f"ERROR: {reply}", reply

    return real_verdict


def executed_replay_refusals(cache, default_dataset, cases):
    """Every case an executed batch would answer from a cached state change,
    found before anything is sent.

    That includes a state-changing statement listed twice: the second would
    otherwise replay what the first just cached.
    """
    refusals, seen = [], set()
    for sql in cases:
        refusal = cache.replay_refusal("real", default_dataset, sql)
        if refusal:
            refusals.append(refusal)
        elif sql in seen and cache.enabled and not cache.refresh:
            why = query_mutation(sql, None)
            if why:
                refusals.append(
                    f"  {escape(sql)}\n    listed twice in this batch; the second would "
                    f"replay the reply the first caches in {cache.path}, and it changes state "
                    f"because {why}"
                )
        seen.add(sql)
    return refusals


def read_cases(path):
    """Read each non-comment line verbatim."""
    cases = []
    with open(path) as f:
        for line in f:
            line = line.rstrip("\n")
            if line.strip() and not line.lstrip().startswith("#"):
                cases.append(line)
    return cases


def write_request(args):
    """`(cache mode, cache key, function that sends the request)` of a
    `rest-write`. Exits unless the write is inside the fence and `--mutate` is
    given."""
    method = (args.method or "POST").upper()
    body = None if args.body is None else json.loads(args.body.replace("%s", PROJECT))
    refusal = write_refusal(method, args.target.replace("%s", PROJECT), body)
    if refusal:
        sys.exit(refusal)
    if not args.mutate:
        sys.exit(
            f"rest-write: {method} {args.target} changes the service, and every other mode "
            "here does not. Pass --mutate if that is what you mean, and clean the fixture up "
            "afterwards"
        )
    mode, key = f"rest-{method.lower()}", f"{args.target}\n{sorted_json(body)}"
    request = method, api(args.target), body
    if args.upload_data is not None:
        if method != "POST" or not re.fullmatch(r"projects/[^/?]+/jobs", args.target):
            sys.exit("--upload-data requires POST to projects/PROJECT/jobs")
        configuration = body.get("configuration") if isinstance(body, dict) else None
        if not isinstance(configuration, dict) or not isinstance(configuration.get("load"), dict):
            sys.exit("--upload-data requires configuration.load job metadata in --body")
        data = pathlib.Path(args.upload_data).read_bytes()
        mode, key = "rest-upload-load", f"{key}\n{hashlib.sha256(data).hexdigest()}"
        url = api(args.target, upload=True) + "?uploadType=multipart"
        request = method, url, *multipart_load(body, data)

    def write():
        print(f"sending 1 MUTATING {method}", file=sys.stderr)
        return whole_reply(*request, empty_success=args.upload_data is None)

    return mode, key, write


def print_whole_reply(args, default_dataset):
    """`raw`, `job`, `rest` and `rest-write`: print the reply cached for the
    request, or else the service's, which is cached unless it is an
    account-layer reply (see `make_cached_dry_run`)."""
    key = args.target
    if args.mode == "rest":
        # `tabledata.list` and `getQueryResults` bind their `formatOptions` and
        # paging through a different layer than `jobs.query`, so what one
        # refuses says nothing about another.
        mode, default_dataset = "rest-get", ""

        def fetch():
            return whole_reply("GET", api(args.target))

    elif args.mode == "rest-write":
        default_dataset = ""
        mode, key, fetch = write_request(args)
    else:
        if args.mode == "job" and args.real:
            sys.exit("job: dry run only — an executed jobs.insert is metered and leaves a job")
        mode, path, body = raw_or_job_request(args, default_dataset)

        def fetch():
            if args.real:
                print("executing 1 REAL, METERED query", file=sys.stderr)
            return whole_reply("POST", api(path), body)

    with Cache(args.cache, enabled=not args.no_cache, refresh=args.refresh) as cache:
        payload, hit = cache.get(mode, default_dataset, key)
        if not hit:
            payload = fetch()
            if not is_account_reply((payload.get("error") or {}).get("message")):
                cache.put(mode, default_dataset, key, payload)
    print(json.dumps(payload, indent=2, sort_keys=True))


def print_verdicts(args, default_dataset):
    """`ask` and `batch`: print one TSV row per statement."""
    cases = [args.target] if args.mode == "ask" else read_cases(args.target)
    if not cases:
        sys.exit("no statements to ask about")
    if args.real and len(cases) > args.real_limit and not args.yes_really:
        sys.exit(
            f"refusing to execute {len(cases)} real queries: each is metered at BigQuery's 10MB "
            f"minimum. Pass --yes-really if that is what you want, or drop --real to dry-run them "
            f"for free."
        )
    with Cache(args.cache, enabled=not args.no_cache, refresh=args.refresh) as cache:
        if args.real:
            refusals = executed_replay_refusals(cache, default_dataset, cases)
            if refusals:
                sys.exit(refused_replays(refusals))
            print(f"executing {len(cases)} REAL, METERED quer(ies)", file=sys.stderr)
            token = access_token()
            # One at a time, in file order: a statement may depend on the one
            # before it, and a refusal must stop the run before the next is sent.
            run = make_real_verdict(cache, default_dataset)
            results = [run(token, sql) for sql in cases]
        else:
            verdict = raw_verdict if args.no_parse_probe else dry_verdict
            dry_run = make_cached_dry_run(access_token(), cache, default_dataset)
            with ThreadPoolExecutor(max_workers=args.workers) as pool:
                results = list(pool.map(lambda sql: verdict(dry_run, sql), cases))

        for sql, (answer, evidence) in zip(cases, results):
            fetched = cache.fetched_on("real" if args.real else "dry", default_dataset, sql)
            print("\t".join([escape(sql), escape(answer), escape(evidence), fetched or "undated"]))
    print(
        f"{len(cases)} statement(s); cache {cache.hits} hit / {cache.misses} miss "
        f"({cache.path if cache.enabled else 'disabled'})",
        file=sys.stderr,
    )


def positive_int(text):
    value = int(text)
    if value <= 0:
        raise ValueError
    return value


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    add = parser.add_argument
    add("mode", choices=["ask", "batch", "raw", "job", "rest", "rest-write"])
    add("target", help="the SQL (ask, raw, job), a case file (batch), or a v2 path (rest, rest-write)")
    add("--project", default=DEFAULT_PROJECT,
        help=f"bill and resolve against this project instead of {DEFAULT_PROJECT}, which has no "
        "billing account and therefore answers every DML statement ACCOUNT")
    add("--default-dataset", metavar="[PROJECT.]DATASET",
        help="resolve unqualified table names against this dataset, as the request's defaultDataset")
    add("--real", action="store_true", help="execute rather than dry-run (metered)")
    add("--max-bytes-billed", type=positive_int, metavar="BYTES",
        default=DEFAULT_MAX_BYTES_BILLED,
        help="have BigQuery refuse an executed query that would bill more (default: 1 GiB). "
        "A script has the limit for all its statements together, a batch for each of its own")
    add("--cache", default=str(DEFAULT_CACHE))
    add("--no-cache", action="store_true")
    add("--refresh", action="store_true",
        help="re-ask, overwriting cached replies; the only way to execute a cached "
        "state-changing request (DDL, DML, script, rest-write) again")

    add = parser.add_argument_group("ask and batch").add_argument
    add("--no-parse-probe", action="store_true",
        help="skip the @@@@ probe: one request per case, verdict ACCEPTS or the message. "
        "Only for input whose parse is not in question — see raw_verdict")
    add("--real-limit", type=int, default=10)
    add("--yes-really", action="store_true", help="permit a large --real batch")
    add("--workers", type=int, default=8)

    add = parser.add_argument_group("raw and job", "each option is part of the cache key").add_argument
    add("--use-legacy-sql", metavar="JSON|absent", default="false",
        help="the JSON to put on the request's useLegacySql -- `false`, `true`, `null`, `{}` or "
        "`{\"value\": true}`, the field being a BoolValue wrapper -- or `absent` to omit it so "
        "the surface's own default decides")
    add("--query-config", metavar="JSON",
        help="merge this JSON object into the request (raw) or its configuration.query (job), "
        "which is how a field with no flag of its own is asked about")
    add("--parameter-mode", metavar="NAMED|POSITIONAL",
        help="job only: the parameterMode, which POSITIONAL inference needs")
    add("--query-parameters", metavar="JSON",
        help="job only: the queryParameters array. An empty one turns undeclared-parameter "
        "inference on, which statistics.query.undeclaredQueryParameters reports")
    add("--job-creation-mode", metavar="MODE",
        help="raw only: the jobCreationMode, JOB_CREATION_OPTIONAL for the stateless reply")
    add("--timeout-ms", type=int, help="raw only: the timeoutMs, 0 for the incomplete reply")
    add("--format-options", metavar="JSON",
        help="raw only: the formatOptions object, which is how useInt64Timestamp and "
        "timestampOutputFormat are asked about")

    add = parser.add_argument_group("rest-write").add_argument
    add("--mutate", action="store_true",
        help="permit the request to change the service, which no other mode here does")
    add("--method", help=f"the HTTP method, one of {'/'.join(WRITE_METHODS)} (default POST)")
    add("--body", metavar="JSON",
        help="the JSON request body, with %%s standing for the run's project as it does in the path")
    add("--upload-data", metavar="FILE",
        help="multipart load data; --body is job metadata and the path is projects/PROJECT/jobs")
    args = parser.parse_args()

    use_project(args.project)
    use_max_bytes_billed(args.max_bytes_billed)
    default_dataset = canonical_default_dataset(args.default_dataset)
    for flag, value in (
        ("--method", args.method), ("--body", args.body), ("--mutate", args.mutate),
        ("--upload-data", args.upload_data),
    ):
        if value and args.mode != "rest-write":
            sys.exit(f"{flag} sends a mutating request, so it applies to rest-write and nothing else")
    if args.mode in ("ask", "batch"):
        print_verdicts(args, default_dataset)
    else:
        print_whole_reply(args, default_dataset)


if __name__ == "__main__":
    try:
        main()
    except (OSError, RuntimeError) as error:
        sys.exit(f"error: {error}")
