#!/usr/bin/env python3
"""Query live BigQuery and cache its replies.

Dry runs are the default. `--real` is metered and may mutate data;
`rest-write` additionally requires `--mutate` and writes only inside the
fence: a project in `WRITE_PROJECTS`, and `sq_scratch` or a dataset the run
created as `sq_run_*`. Findings from this unaudited tool belong in offline
tests.
`rest-write --upload-data FILE` sends a multipart load with `--body` metadata.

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
probing rather than interpreting messages; see `parser_verdict`. Credentials
are application-default.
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

DEFAULT_CACHE = pathlib.Path.home() / ".cache/smallquery-bq-oracle/replies.jsonl"
DEFAULT_PROJECT = "bigquerytest-503519"
PROJECT = DEFAULT_PROJECT
ENDPOINT = f"https://bigquery.googleapis.com/bigquery/v2/projects/{PROJECT}/queries"


def use_project(project):
    """Point every request in this run at `project`."""
    global PROJECT, ENDPOINT
    PROJECT = project
    ENDPOINT = f"https://bigquery.googleapis.com/bigquery/v2/projects/{PROJECT}/queries"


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


def request_body(sql, dry, default_dataset, use_legacy_sql=False):
    """Build a request, with `ABSENT` omitting `useLegacySql`."""
    body = {"query": sql, "useLegacySql": use_legacy_sql, "dryRun": dry}
    if use_legacy_sql is ABSENT:
        del body["useLegacySql"]
    if not dry:
        body["timeoutMs"] = 120000
    if default_dataset:
        project, _, dataset = default_dataset.partition(".")
        body["defaultDataset"] = {"datasetId": dataset, "projectId": project}
    return body


# Modes whose cached reply is an answer to a question and not a record of an
# act. Every other mode executed something; see `replay_hazard`.
REPLAYABLE_MODES = ("dry", "raw-dry", "job-dry", "rest-get")
EXECUTED_QUERY_MODES = ("real", "raw-real")
# First keywords of a statement that only reads. Anything else -- DDL, DML,
# EXPORT, CALL, a script -- is taken to change state when the reply is silent.
READ_ONLY_KEYWORDS = ("SELECT", "WITH", "FROM", "GRAPH", "(")


def without_literals(sql):
    """`sql` with comments dropped and each quoted literal or identifier blanked,
    so a `;` or a keyword inside one is not read as syntax."""
    out, i, n = [], 0, len(sql)
    while i < n:
        c = sql[i]
        if sql.startswith("--", i) or c == "#":
            end = sql.find("\n", i)
            i = n if end < 0 else end
            out.append(" ")
        elif sql.startswith("/*", i):
            end = sql.find("*/", i + 2)
            i = n if end < 0 else end + 2
            out.append(" ")
        elif c in "'\"`":
            quote = c * 3 if c != "`" and sql.startswith(c * 3, i) else c
            j = i + len(quote)
            while j < n and not sql.startswith(quote, j):
                j += 2 if sql[j] == "\\" else 1
            i = j + len(quote)
            out.append(" '' ")
        else:
            out.append(c)
            i += 1
    return "".join(out)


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
        if self.path.exists():
            with open(self.path) as f:
                for line in f:
                    line = line.strip()
                    if not line:
                        continue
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
        self.handle = open(self.path, "a")

    def replay_refusal(self, mode, default_dataset, sql):
        """The message refusing a hit on this key, or `None` if it may be
        served (or is not a hit at all)."""
        if not self.enabled or self.refresh:
            return None
        key = (mode, PROJECT, default_dataset, sql)
        with self.lock:
            if key not in self.entries:
                return None
            why = replay_hazard(mode, sql, self.entries[key])
            fetched = self.fetched.get(key)
        if why is None:
            return None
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
        refusal = self.replay_refusal(mode, default_dataset, sql)
        if refusal:
            self.close()
            sys.exit(refused_replays([refusal]))
        if not self.enabled or self.refresh:
            return None, False
        with self.lock:
            key = (mode, PROJECT, default_dataset, sql)
            if key in self.entries:
                self.hits += 1
                return self.entries[key], True
        return None, False

    def holds(self, mode, default_dataset, sql):
        """Whether `get` would answer this key from the cache."""
        if not self.enabled or self.refresh:
            return False
        with self.lock:
            return (mode, PROJECT, default_dataset, sql) in self.entries

    def fetched_on(self, mode, default_dataset, sql):
        """The UTC date the reply now held for this key was fetched: `None` for
        a row older than fetch timestamps, and today for a reply this run asked
        for and did not cache (an account-layer one)."""
        key = (mode, PROJECT, default_dataset, sql)
        with self.lock:
            if key not in self.entries:
                return now_utc()[:10]
            fetched = self.fetched.get(key)
        return fetched[:10] if fetched else None

    def put(self, mode, default_dataset, sql, reply):
        with self.lock:
            self.misses += 1
            key = (mode, PROJECT, default_dataset, sql)
            fetched = now_utc()
            self.entries[key] = reply
            self.fetched[key] = fetched
            if self.handle:
                row = {"mode": mode, "sql": sql, "reply": reply, "fetched": fetched}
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


def post(token, sql, dry, default_dataset):
    """Return `(error, complete rows, affected DML rows)`; refuse partial results."""
    request = urllib.request.Request(
        ENDPOINT,
        data=json.dumps(request_body(sql, dry, default_dataset)).encode(),
        method="POST",
        headers={"Authorization": f"Bearer {token}", "Content-Type": "application/json"},
    )
    try:
        with urllib.request.urlopen(request, timeout=180) as response:
            if dry:
                return None, None, None
            payload = json.load(response)
            job = json.dumps(payload.get("jobReference") or {}, sort_keys=True)
            if payload.get("jobComplete") is not True or payload.get("pageToken"):
                why = "has not completed" if payload.get("jobComplete") is not True else "has more result pages"
                raise RuntimeError(
                    f"BigQuery query {why}; jobReference={job}. "
                    "Retrieve the complete result with jobs.getQueryResults; no result was cached."
                )
            errors = payload.get("errors") or []
            if errors:
                # jobs.query errors[] may contain warnings, so it is not a final verdict.
                # https://cloud.google.com/bigquery/docs/reference/rest/v2/jobs/query
                raise RuntimeError(
                    f"BigQuery returned errors or warnings; jobReference={job}: "
                    f"{json.dumps(errors)}. Inspect the job's final status; no result was cached."
                )
            rows = [
                [None if cell.get("v") is None else cell["v"] for cell in row.get("f", [])]
                for row in payload.get("rows", [])
            ]
            return None, rows, payload.get("numDmlAffectedRows")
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


def dry_run_envelope(token, sql, default_dataset):
    """Return an uncached dry-run HTTP error envelope."""
    request = urllib.request.Request(
        ENDPOINT,
        data=json.dumps(request_body(sql, True, default_dataset)).encode(),
        method="POST",
        headers={"Authorization": f"Bearer {token}", "Content-Type": "application/json"},
    )
    try:
        with urllib.request.urlopen(request, timeout=180):
            return 200, "", "", ""
    except urllib.error.HTTPError as e:
        try:
            error = json.load(e)["error"]
        except Exception:
            return e.code, "", "", "no JSON error body"
        first = (error.get("errors") or [{}])[0]
        return (
            e.code,
            first.get("reason", ""),
            first.get("domain", ""),
            error.get("message", ""),
        )


def raw_reply(
    token,
    sql,
    dry,
    default_dataset,
    job_creation_mode,
    timeout_ms,
    format_options,
    use_legacy_sql=False,
    query_config=None,
):
    """The whole `jobs.query` response body for `sql`, as the service sent it.

    Success body and error body both; nothing is read out of it here.
    `job_creation_mode` asks for the stateless (`JOB_CREATION_OPTIONAL`) reply,
    a `timeout_ms` of 0 for the incomplete one, and `format_options` is the
    only way to ask what `useInt64Timestamp` and `timestampOutputFormat` do.
    """
    body = request_body(sql, dry, default_dataset, use_legacy_sql)
    if job_creation_mode:
        body["jobCreationMode"] = job_creation_mode
    if timeout_ms is not None:
        body["timeoutMs"] = timeout_ms
    if format_options is not None:
        body["formatOptions"] = format_options
    if query_config:
        body.update(query_config)
    request = urllib.request.Request(
        ENDPOINT,
        data=json.dumps(body).encode(),
        method="POST",
        headers={"Authorization": f"Bearer {token}", "Content-Type": "application/json"},
    )
    try:
        with urllib.request.urlopen(request, timeout=180) as response:
            return json.load(response)
    except urllib.error.HTTPError as e:
        try:
            return json.load(e)
        except Exception:
            return {"httpStatus": e.code, "body": "no JSON error body"}


ABSENT = object()


def jobs_insert_dry_run(
    token,
    sql,
    default_dataset,
    use_legacy_sql=False,
    parameter_mode=None,
    query_parameters=None,
    query_config=None,
):
    """The whole `Job` resource a **dry-run `jobs.insert`** answers with.

    The only surface carrying `statistics.query`, a `QueryResponse` having no
    statistics at all. Dry run only: an executed `jobs.insert` would be metered
    and would leave a job behind.

    `use_legacy_sql` goes on `configuration.query` as written -- the field is a
    `BoolValue` wrapper -- and `ABSENT` omits it, the one way to ask what this
    surface's default dialect is. `parameter_mode` and `query_parameters` (`[]`
    and `None` being different requests) are how
    `statistics.query.undeclaredQueryParameters` is asked for.
    """
    query = {"query": sql}
    if use_legacy_sql is not ABSENT:
        query["useLegacySql"] = use_legacy_sql
    if parameter_mode:
        query["parameterMode"] = parameter_mode
    if query_parameters is not None:
        query["queryParameters"] = query_parameters
    if query_config:
        query.update(query_config)
    configuration = {"query": query, "dryRun": True}
    if default_dataset:
        project, _, dataset = default_dataset.partition(".")
        configuration["query"]["defaultDataset"] = {"datasetId": dataset, "projectId": project}
    request = urllib.request.Request(
        f"https://bigquery.googleapis.com/bigquery/v2/projects/{PROJECT}/jobs",
        data=json.dumps({"configuration": configuration}).encode(),
        method="POST",
        headers={"Authorization": f"Bearer {token}", "Content-Type": "application/json"},
    )
    try:
        with urllib.request.urlopen(request, timeout=180) as response:
            return json.load(response)
    except urllib.error.HTTPError as e:
        try:
            return json.load(e)
        except Exception:
            return {"httpStatus": e.code, "body": "no JSON error body"}


def rest_get(token, path):
    """One `GET` on the v2 REST API, body and all, for a path under
    `https://bigquery.googleapis.com/bigquery/v2/`.

    `tabledata.list` and `getQueryResults` bind their `formatOptions` and
    paging through a different layer than `jobs.query`, so what one refuses
    says nothing about another. A `%s` in the path becomes the run's project.
    """
    url = "https://bigquery.googleapis.com/bigquery/v2/" + path.replace("%s", PROJECT)
    request = urllib.request.Request(
        url, method="GET", headers={"Authorization": f"Bearer {token}"}
    )
    try:
        with urllib.request.urlopen(request, timeout=180) as response:
            return json.load(response)
    except urllib.error.HTTPError as e:
        try:
            return json.load(e)
        except Exception:
            return {"httpStatus": e.code, "body": "no JSON error body"}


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


def rest_write(token, method, path, body):
    """One mutating request on the v2 REST API, and the reply verbatim."""
    url = "https://bigquery.googleapis.com/bigquery/v2/" + path.replace("%s", PROJECT)
    headers = {"Authorization": f"Bearer {token}"}
    data = None
    if body is not None:
        data = json.dumps(body).encode()
        headers["Content-Type"] = "application/json"
    request = urllib.request.Request(url, data=data, method=method, headers=headers)
    try:
        with urllib.request.urlopen(request, timeout=180) as response:
            text = response.read()
            if not text:
                return {"httpStatus": response.status, "body": ""}
            return json.loads(text)
    except urllib.error.HTTPError as e:
        try:
            return json.load(e)
        except Exception:
            return {"httpStatus": e.code, "body": "no JSON error body"}


def upload_load(token, path, metadata, data):
    """Upload a load job using the same metadata fence as `rest-write`."""
    boundary = "smallquery-oracle-" + uuid.uuid4().hex
    body = (
        f"--{boundary}\r\nContent-Type: application/json; charset=UTF-8\r\n\r\n".encode()
        + json.dumps(metadata).encode()
        + f"\r\n--{boundary}\r\nContent-Type: application/octet-stream\r\n\r\n".encode()
        + data
        + f"\r\n--{boundary}--\r\n".encode()
    )
    request = urllib.request.Request(
        "https://bigquery.googleapis.com/upload/bigquery/v2/"
        + path.replace("%s", PROJECT)
        + "?uploadType=multipart",
        data=body,
        method="POST",
        headers={
            "Authorization": f"Bearer {token}",
            "Content-Type": f"multipart/related; boundary={boundary}",
        },
    )
    try:
        with urllib.request.urlopen(request, timeout=180) as response:
            return json.load(response)
    except urllib.error.HTTPError as error:
        try:
            return json.load(error)
        except Exception:
            return {"httpStatus": error.code, "body": "no JSON error body"}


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
# Upstream's `kTabWidth`: `end_position` reproduces the service's column
# arithmetic exactly, as `src/error.rs`'s `Position` does in Rust.
TAB_WIDTH = 8


def end_position(sql):
    """The 1-based `(line, column)` the parser reports when it runs out of input.

    One past the last *non-whitespace* character: the tokenizer skips trailing
    whitespace before noticing there is nothing left. Columns count code
    points, a tab advances to the next multiple of `TAB_WIDTH` plus one, and
    `\\r\\n` counts as a single break -- upstream's `AdvanceOneChar`, ported a
    second time because this file cannot call `Position::in_source`.
    """
    text = sql.rstrip()
    line, column, i = 1, 1, 0
    while i < len(text):
        if text[i] == "\r":
            i += 2 if text[i + 1 : i + 2] == "\n" else 1
            line, column = line + 1, 1
        elif text[i] == "\n":
            i, line, column = i + 1, line + 1, 1
        elif text[i] == "\t":
            i, column = i + 1, -(-column // TAB_WIDTH) * TAB_WIDTH + 1
        else:
            i, column = i + 1, column + 1
    return line, column


def reported_position(reply):
    """The `(line, column)` in a reply's trailing ` at [L:C]`, or None."""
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


def upstream_shape(reply):
    """BigQuery's `<message> at [L:C]` rewritten as `ERROR: <message> [at L:C]`,
    which is what `Error::upstream_string()` renders."""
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

    `compliance/tests/status.rs` re-derives each `bigquery_verified.txt`
    verdict from its evidence column; keep the two rules in step.
    """
    truncated = rejected_at_end_of_input(sql, reply)
    if truncated != "no":
        seen = f"{reply}; not probed: a syntax error at end of input, which `{PROBE}` cannot leave alone"
        return (upstream_shape(reply) if truncated == "yes" else "UNCONFIRMED"), seen
    probed = dry_run(sql.rstrip() + " " + PROBE)
    seen = f"{'accepted outright' if reply is None else reply}; with `{PROBE}` appended: {probed}"
    if probed is not None and probed.startswith("Syntax error:") and PROBE[:2] in probed:
        return "ACCEPTS", seen
    if reply is not None and probed == reply and reported_position(reply) is not None:
        return upstream_shape(reply), seen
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
        return f"POST_PARSE {upstream_shape(reply)}", evidence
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


LEDGER_HEADER = """\
# Live BigQuery findings outside the corpus harnesses, sorted by SQL:
#
#   <sql>\\t<verdict>\\t<evidence>\\t<date the reply was fetched, or undated>
#
# Verdicts: ACCEPTS, ERROR: ..., POST_PARSE ERROR: ..., ACCOUNT, VALUE ..., DML ...
#
# This unaudited record is provenance, not a test input. Pin useful findings in
# offline tests.
"""


def write_ledger(path, rows):
    """Merge `rows` into the ledger at `path`, keyed by SQL.

    Merge and not replace: a run that replaced the file would drop every
    finding it did not happen to re-ask.
    """
    existing = {}
    if os.path.exists(path):
        with open(path) as f:
            for line in f:
                if line.startswith("#") or not line.strip():
                    continue
                existing[line.split("\t")[0]] = line.rstrip("\n")
    added = 0
    for sql, answer, evidence, date in rows:
        key = escape(sql)
        if key not in existing:
            added += 1
        line = "\t".join([key, escape(answer), escape(evidence), date])
        # An undated replay of the answer already filed keeps that row's date.
        filed = existing.get(key, "").rsplit("\t", 1)[0]
        if date == "undated" and filed == line.rsplit("\t", 1)[0]:
            continue
        existing[key] = line
    with open(path, "w") as f:
        f.write(LEDGER_HEADER)
        for _, line in sorted(existing.items()):
            f.write(line + "\n")
    return added, len(existing)


FIXTURE_DDL = """\
-- The fixture `port_answers` mirrors in its own catalog, so a sweep can ask
-- about a *column* argument and not only a literal: GoogleSQL's
-- `EXPLICIT_OR_LITERAL` coercions fire for a literal and not for a column.
CREATE TABLE IF NOT EXISTS sq_scratch.sweep (
  c_bool BOOL, c_int64 INT64, c_float64 FLOAT64,
  c_numeric NUMERIC, c_bignumeric BIGNUMERIC,
  c_string STRING, c_bytes BYTES,
  c_date DATE, c_datetime DATETIME, c_time TIME, c_timestamp TIMESTAMP,
  c_interval INTERVAL, c_json JSON,
  c_arr_int64 ARRAY<INT64>, c_arr_string ARRAY<STRING>, c_arr_float64 ARRAY<FLOAT64>,
  c_struct STRUCT<x INT64>
);

-- The primary-key fixtures. A `FOREIGN KEY` is checked against the referenced
-- table's key, so its shape is what the sentences turn on and one table cannot
-- show them all: `pk_t` reads the plural count and a single offender, `pk_one`
-- the singular (`has 1 primary key`), and `pk_two` which of several offenders
-- is named. Most of the probes in `tests/analyze/keys_and_constraints.rs`
-- rest on these.
CREATE TABLE IF NOT EXISTS sq_scratch.pk_t (
  id INT64, sub STRING, other INT64,
  PRIMARY KEY (id, sub) NOT ENFORCED
);
CREATE TABLE IF NOT EXISTS sq_scratch.pk1_t (
  id INT64, other INT64,
  PRIMARY KEY (id) NOT ENFORCED
);
CREATE TABLE IF NOT EXISTS sq_scratch.pk_one (
  k INT64, x INT64, y INT64,
  PRIMARY KEY (k) NOT ENFORCED
);
CREATE TABLE IF NOT EXISTS sq_scratch.pk_two (
  a INT64, b INT64, c INT64, d INT64,
  PRIMARY KEY (a, b) NOT ENFORCED
);

-- The only way to hold a MEASURE value in BigQuery: declared as a graph
-- property and read back through `GRAPH_EXPAND`. Without this graph every such
-- probe answers `Not found: Property graph`, which reads as a language verdict
-- and is not one. `bigquerysql-compliance`'s ENABLE_MEASURES row rests on it.
CREATE PROPERTY GRAPH IF NOT EXISTS sq_scratch.mg
NODE TABLES (
  sq_scratch.sweep KEY(c_int64)
    PROPERTIES(c_int64, MEASURE(SUM(c_int64)) AS total, MEASURE(COUNT(c_int64)) AS cnt)
);

-- The property graphs `smallquery-spectests`' `gql/graphs-within-sql/graph-expand.yml` asks
-- about. GRAPH_EXPAND names each result column `{element table}_{property}`
-- and reads the node tables alone, so no single graph shows the rule: `g2` is
-- the happy path, `g6` the same table under an alias, `g1` adds an edge table
-- that contributes nothing, and `g3`/`g4`/`g5` are the three multi-node-table
-- answers. A case naming a dropped graph silently starts measuring
-- `Not found: Property graph`.
CREATE TABLE IF NOT EXISTS sq_scratch.g_person AS
  SELECT * FROM UNNEST([STRUCT(1 AS id, 'ann' AS name), (2, 'bob'), (3, 'cid')]);
CREATE TABLE IF NOT EXISTS sq_scratch.g_knows AS
  SELECT * FROM UNNEST([STRUCT(1 AS src, 2 AS dst, 'x' AS since), (2, 3, 'y')]);

CREATE PROPERTY GRAPH IF NOT EXISTS sq_scratch.g1
  NODE TABLES (sq_scratch.pk1_t KEY (id) LABEL Person PROPERTIES (id, other))
  EDGE TABLES (sq_scratch.pk_t KEY (id, sub)
    SOURCE KEY (id) REFERENCES pk1_t DESTINATION KEY (id) REFERENCES pk1_t
    LABEL Knows PROPERTIES (other));
CREATE PROPERTY GRAPH IF NOT EXISTS sq_scratch.g2
  NODE TABLES (sq_scratch.g_person KEY (id) LABEL Person PROPERTIES (id, name));
CREATE PROPERTY GRAPH IF NOT EXISTS sq_scratch.g3
  NODE TABLES (sq_scratch.g_person KEY (id) LABEL Person PROPERTIES (id, name),
               sq_scratch.pk1_t   KEY (id) LABEL Other  PROPERTIES (id, other));
CREATE PROPERTY GRAPH IF NOT EXISTS sq_scratch.g4
  NODE TABLES (sq_scratch.g_person KEY (id) LABEL Person PROPERTIES (id, name),
               sq_scratch.pk1_t   KEY (id) LABEL Other  PROPERTIES (id, other))
  EDGE TABLES (sq_scratch.g_knows KEY (src, dst)
    SOURCE KEY (src) REFERENCES g_person DESTINATION KEY (dst) REFERENCES pk1_t
    LABEL Knows PROPERTIES (since));
CREATE PROPERTY GRAPH IF NOT EXISTS sq_scratch.g5
  NODE TABLES (sq_scratch.pk1_t  KEY (id)     LABEL A PROPERTIES (id, other),
               sq_scratch.pk_two KEY (a, b)   LABEL B PROPERTIES (a, b, c, d))
  EDGE TABLES (sq_scratch.pk_one KEY (k)
    SOURCE KEY (k) REFERENCES pk1_t DESTINATION KEY (x, y) REFERENCES pk_two
    LABEL AB PROPERTIES (k));
CREATE PROPERTY GRAPH IF NOT EXISTS sq_scratch.g6
  NODE TABLES (sq_scratch.g_person AS p KEY (id) LABEL Person PROPERTIES (id, name));

-- The `CREATE TABLE ... LIKE/CLONE/COPY` sources, each isolating one part of
-- what those forms carry over: `lcc_data` has rows, `lcc_src` a PARTITION BY,
-- CLUSTER BY, description and labels, `lcc_nn` a NOT NULL column and a PRIMARY
-- KEY, and `lcc_view` is the object kind all three refuse.
--
-- `lcc_src` uses CURRENT_DATE deliberately: `sq_scratch` carries a 60-day
-- default partition expiration, so a fixed 2024 date would create a table
-- whose partitions are expired on arrival.
CREATE TABLE IF NOT EXISTS sq_scratch.lcc_data
  OPTIONS(description='data source', labels=[('env','test')])
  AS SELECT 1 AS id, 'a' AS s UNION ALL SELECT 2 AS id, 'b' AS s;
CREATE TABLE IF NOT EXISTS sq_scratch.lcc_src
  PARTITION BY d CLUSTER BY s
  OPTIONS(description='source table', labels=[('env','test')])
  AS SELECT 1 AS id, CURRENT_DATE() AS d, 'a' AS s
     UNION ALL SELECT 2 AS id, DATE_SUB(CURRENT_DATE(), INTERVAL 1 DAY) AS d, 'b' AS s;
CREATE TABLE IF NOT EXISTS sq_scratch.lcc_nn (
  id INT64 NOT NULL, s STRING,
  PRIMARY KEY (id) NOT ENFORCED
) OPTIONS(description='nn source');
CREATE VIEW IF NOT EXISTS sq_scratch.lcc_view AS SELECT id, s FROM sq_scratch.lcc_data;

-- `require_partition_filter` sources, one per partitioning kind: the gate is
-- decided by partition-elimination analysis, which answers differently across
-- the kinds, so a sweep needs all five. `sq_pf_plain` is the unpartitioned
-- table those probes correlate against. `smallquery-spectests`
-- query/querying_partitioned_tables.yml carries what they measured.
--
-- `sq_pf_t` and `sq_pf_plain` also exist in `smallquery-billing`, where the
-- same gate over a DELETE/UPDATE/MERGE can be asked; run this file with
-- `--project smallquery-billing` to recreate them.
CREATE TABLE IF NOT EXISTS sq_scratch.sq_pf_t (d DATE, x INT64)
  PARTITION BY d OPTIONS(require_partition_filter=TRUE);
CREATE TABLE IF NOT EXISTS sq_scratch.sq_pf_ts (t TIMESTAMP, x INT64)
  PARTITION BY TIMESTAMP_TRUNC(t, DAY) OPTIONS(require_partition_filter=TRUE);
CREATE TABLE IF NOT EXISTS sq_scratch.sq_pf_dt (dt DATETIME, x INT64)
  PARTITION BY DATETIME_TRUNC(dt, DAY) OPTIONS(require_partition_filter=TRUE);
CREATE TABLE IF NOT EXISTS sq_scratch.sq_pf_int (id INT64, x INT64)
  PARTITION BY RANGE_BUCKET(id, GENERATE_ARRAY(0, 100, 10))
  OPTIONS(require_partition_filter=TRUE);
CREATE TABLE IF NOT EXISTS sq_scratch.sq_pf_ing (x INT64)
  PARTITION BY _PARTITIONDATE OPTIONS(require_partition_filter=TRUE);
CREATE TABLE IF NOT EXISTS sq_scratch.sq_pf_plain (d DATE, a INT64);
"""


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument(
        "mode",
        choices=["ask", "batch", "status", "raw", "job", "rest", "rest-write", "fixture-ddl"],
    )
    parser.add_argument(
        "target",
        nargs="?",
        help="the SQL (ask, status, raw, job), a case file (batch), or a v2 path (rest, "
        "rest-write)",
    )
    parser.add_argument("--real", action="store_true", help="execute rather than dry-run (metered)")
    parser.add_argument(
        "--use-legacy-sql",
        metavar="JSON|absent",
        default="false",
        help="job and raw only: the JSON to put on the request's useLegacySql -- `false`, "
        "`true`, `null`, `{}` or `{\"value\": true}`, the field being a BoolValue wrapper -- "
        "or `absent` to omit it so the surface's own default decides. Part of the cache key",
    )
    parser.add_argument(
        "--method",
        help="rest-write only: the HTTP method, one of " + "/".join(WRITE_METHODS) + " (default "
        "POST). Part of the cache key",
    )
    parser.add_argument(
        "--body",
        metavar="JSON",
        help="rest-write only: the JSON request body, with %%s standing for the run's project as "
        "it does in the path. Part of the cache key, canonicalised with sorted keys",
    )
    parser.add_argument(
        "--mutate",
        action="store_true",
        help="rest-write only: permit the request to change the service, which no other mode "
        "here does",
    )
    parser.add_argument(
        "--upload-data",
        metavar="FILE",
        help="rest-write only: multipart load data; --body is job metadata and the path is "
        "projects/PROJECT/jobs. The cache includes the data contents",
    )
    parser.add_argument("--real-limit", type=int, default=10)
    parser.add_argument("--yes-really", action="store_true", help="permit a large --real batch")
    parser.add_argument("--cache", default=str(DEFAULT_CACHE))
    parser.add_argument("--no-cache", action="store_true")
    parser.add_argument(
        "--refresh",
        action="store_true",
        help="re-ask, overwriting cached replies; the only way to execute a cached "
        "state-changing request (DDL, DML, script, rest-write) again",
    )
    parser.add_argument("--ledger", help="merge the rows into this committed file")
    parser.add_argument(
        "--default-dataset",
        metavar="[PROJECT.]DATASET",
        help="resolve unqualified table names against this dataset, as the request's "
        "defaultDataset. Applies to ask, batch and status; part of the cache key",
    )
    parser.add_argument(
        "--parameter-mode",
        metavar="NAMED|POSITIONAL",
        help="job only: put this parameterMode on configuration.query, which POSITIONAL "
        "inference needs. Part of the cache key",
    )
    parser.add_argument(
        "--query-parameters",
        metavar="JSON",
        help="job only: put this JSON array on configuration.query as queryParameters. An "
        "empty one turns undeclared-parameter inference on. Part of the cache key",
    )
    parser.add_argument(
        "--query-config",
        metavar="JSON",
        help="job only: merge this JSON object into configuration.query, which is how a field "
        "with no flag of its own is asked about. Part of the cache key",
    )
    parser.add_argument(
        "--job-creation-mode",
        metavar="MODE",
        help="raw only: put this jobCreationMode on the request, JOB_CREATION_OPTIONAL for the "
        "stateless reply. Part of the cache key",
    )
    parser.add_argument(
        "--timeout-ms",
        type=int,
        help="raw only: the request's timeoutMs, 0 for the incomplete reply. Part of the cache "
        "key",
    )
    parser.add_argument(
        "--format-options",
        metavar="JSON",
        help="raw only: put this JSON object on the request as formatOptions, which is how "
        "useInt64Timestamp and timestampOutputFormat are asked about. Part of the cache key",
    )
    parser.add_argument(
        "--no-parse-probe",
        action="store_true",
        help="skip the @@@@ probe: one request per case, verdict ACCEPTS or the message. "
        "Only for input whose parse is not in question — see raw_verdict",
    )
    parser.add_argument(
        "--project",
        default=DEFAULT_PROJECT,
        help=f"bill and resolve against this project instead of {DEFAULT_PROJECT}, which has no "
        "billing account and therefore answers every DML statement ACCOUNT. Part of the cache "
        "key",
    )
    parser.add_argument("--workers", type=int, default=8)
    parser.add_argument("--quiet", action="store_true", help="write no TSV to stdout")
    args = parser.parse_args()
    use_project(args.project)
    default_dataset = canonical_default_dataset(args.default_dataset)

    if args.ledger and PROJECT != DEFAULT_PROJECT:
        sys.exit(
            "--ledger and --project do not go together: a ledger row is keyed by the SQL alone "
            f"and its header states {DEFAULT_PROJECT}, so an answer from another project would be "
            "filed as that project's — and would overwrite one. Print the TSV and pin the finding "
            "in a test."
        )

    if args.ledger and default_dataset:
        sys.exit(
            "--ledger and --default-dataset do not go together: a ledger row is keyed by the SQL "
            "alone, so a scoped answer would be filed as the service's answer to the unqualified "
            "statement — and would overwrite one. Print the TSV and pin the finding in a test."
        )

    for flag, value in (
        ("--method", args.method), ("--body", args.body), ("--mutate", args.mutate),
        ("--upload-data", args.upload_data),
    ):
        if value and args.mode != "rest-write":
            sys.exit(f"{flag} sends a mutating request, so it applies to rest-write and nothing else")

    if args.mode == "fixture-ddl":
        # No request to scope: this prints DDL, and it names its tables in full.
        print(FIXTURE_DDL)
        return

    if args.mode == "status":
        status, reason, domain, message = dry_run_envelope(
            access_token(), args.target, default_dataset
        )
        print("\t".join([str(status), reason, domain, escape(message)]))
        return

    if args.mode == "job":
        if args.real:
            sys.exit("job: dry run only — an executed jobs.insert is metered and leaves a job")
        cache = Cache(args.cache, enabled=not args.no_cache, refresh=args.refresh)
        legacy = ABSENT if args.use_legacy_sql == "absent" else json.loads(args.use_legacy_sql)
        # `false` keeps the bare key the mode has always cached under, so the
        # replies already on disk stay hits.
        mode = "job-dry" if legacy is False else f"job-dry+legacy{args.use_legacy_sql}"
        if args.parameter_mode:
            mode = f"{mode}+param{args.parameter_mode}"
        query_parameters = (
            None if args.query_parameters is None else json.loads(args.query_parameters)
        )
        if query_parameters is not None:
            mode = f"{mode}+params{json.dumps(query_parameters, sort_keys=True)}"
        query_config = None if args.query_config is None else json.loads(args.query_config)
        if query_config:
            mode = f"{mode}+config{json.dumps(query_config, sort_keys=True)}"
        payload, hit = cache.get(mode, default_dataset, args.target)
        if not hit:
            payload = jobs_insert_dry_run(
                access_token(),
                args.target,
                default_dataset,
                legacy,
                args.parameter_mode,
                query_parameters,
                query_config,
            )
            message = (payload.get("error") or {}).get("message")
            if not is_account_reply(message):
                cache.put(mode, default_dataset, args.target, payload)
        print(json.dumps(payload, indent=2, sort_keys=True))
        cache.close()
        return

    if args.mode == "rest":
        cache = Cache(args.cache, enabled=not args.no_cache, refresh=args.refresh)
        payload, hit = cache.get("rest-get", "", args.target)
        if not hit:
            payload = rest_get(access_token(), args.target)
            message = (payload.get("error") or {}).get("message")
            if not is_account_reply(message):
                cache.put("rest-get", "", args.target, payload)
        print(json.dumps(payload, indent=2, sort_keys=True))
        cache.close()
        return

    if args.mode == "rest-write":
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
        upload_data = None
        if args.upload_data is not None:
            if method != "POST" or not re.fullmatch(r"projects/[^/?]+/jobs", args.target):
                sys.exit("--upload-data requires POST to projects/PROJECT/jobs")
            configuration = body.get("configuration") if isinstance(body, dict) else None
            if not isinstance(configuration, dict) or not isinstance(configuration.get("load"), dict):
                sys.exit("--upload-data requires configuration.load job metadata in --body")
            upload_data = pathlib.Path(args.upload_data).read_bytes()
        cache = Cache(args.cache, enabled=not args.no_cache, refresh=args.refresh)
        key = f"{args.target}\n{json.dumps(body, sort_keys=True)}"
        mode = f"rest-{method.lower()}"
        if upload_data is not None:
            mode = "rest-upload-load"
            key += "\n" + hashlib.sha256(upload_data).hexdigest()
        payload, hit = cache.get(mode, "", key)
        if not hit:
            print(f"sending 1 MUTATING {method}", file=sys.stderr)
            payload = (
                rest_write(access_token(), method, args.target, body)
                if upload_data is None
                else upload_load(access_token(), args.target, body, upload_data)
            )
            message = (payload.get("error") or {}).get("message")
            if not is_account_reply(message):
                cache.put(mode, "", key, payload)
        print(json.dumps(payload, indent=2, sort_keys=True))
        cache.close()
        return

    if args.mode == "raw":
        cache = Cache(args.cache, enabled=not args.no_cache, refresh=args.refresh)
        mode = "raw-real" if args.real else "raw-dry"
        if args.job_creation_mode:
            mode = f"{mode}+{args.job_creation_mode}"
        if args.timeout_ms is not None:
            mode = f"{mode}+timeout{args.timeout_ms}"
        format_options = None
        if args.format_options is not None:
            format_options = json.loads(args.format_options)
            if not isinstance(format_options, dict):
                sys.exit("--format-options: expected a JSON object")
            mode = f"{mode}+fmt{json.dumps(format_options, sort_keys=True)}"
        legacy = ABSENT if args.use_legacy_sql == "absent" else json.loads(args.use_legacy_sql)
        # `false` is what this mode has always sent, so its cached replies stay
        # hits under the bare key.
        if legacy is not False:
            mode = f"{mode}+legacy{args.use_legacy_sql}"
        raw_config = None if args.query_config is None else json.loads(args.query_config)
        if raw_config:
            mode = f"{mode}+config{json.dumps(raw_config, sort_keys=True)}"
        payload, hit = cache.get(mode, default_dataset, args.target)
        if not hit:
            if args.real:
                print("executing 1 REAL, METERED query", file=sys.stderr)
            payload = raw_reply(
                access_token(),
                args.target,
                not args.real,
                default_dataset,
                args.job_creation_mode,
                args.timeout_ms,
                format_options,
                legacy,
                raw_config,
            )
            message = (payload.get("error") or {}).get("message")
            if not is_account_reply(message):
                cache.put(mode, default_dataset, args.target, payload)
        print(json.dumps(payload, indent=2, sort_keys=True))
        cache.close()
        return

    cases = [args.target] if args.mode == "ask" else read_cases(args.target)
    if not cases:
        sys.exit("no statements to ask about")

    if args.real and len(cases) > args.real_limit and not args.yes_really:
        sys.exit(
            f"refusing to execute {len(cases)} real queries: each is metered at BigQuery's 10MB "
            f"minimum. Pass --yes-really if that is what you want, or drop --real to dry-run them "
            f"for free."
        )
    cache = Cache(args.cache, enabled=not args.no_cache, refresh=args.refresh)
    if args.real:
        refusals = executed_replay_refusals(cache, default_dataset, cases)
        if refusals:
            cache.close()
            sys.exit(refused_replays(refusals))
        print(f"executing {len(cases)} REAL, METERED quer(ies)", file=sys.stderr)

    token = access_token()

    if args.real:
        # One at a time, in file order: a statement may depend on the one
        # before it, and a refusal must stop the run before the next is sent.
        run = make_real_verdict(cache, default_dataset)
        results = [run(token, sql) for sql in cases]
    else:
        run = raw_verdict if args.no_parse_probe else dry_verdict
        dry_run = make_cached_dry_run(token, cache, default_dataset)
        with ThreadPoolExecutor(max_workers=args.workers) as pool:
            results = list(pool.map(lambda sql: run(dry_run, sql), cases))

    mode = "real" if args.real else "dry"
    rows = [
        (sql, answer, evidence, cache.fetched_on(mode, default_dataset, sql) or "undated")
        for sql, (answer, evidence) in zip(cases, results)
    ]

    if not args.quiet:
        for sql, answer, evidence, when in rows:
            print("\t".join([escape(sql), escape(answer), escape(evidence), when]))

    if args.ledger:
        added, total = write_ledger(args.ledger, rows)
        print(f"{args.ledger}: {total} row(s), {added} new", file=sys.stderr)

    print(
        f"{len(cases)} statement(s); cache {cache.hits} hit / {cache.misses} miss "
        f"({cache.path if cache.enabled else 'disabled'})",
        file=sys.stderr,
    )
    cache.close()


if __name__ == "__main__":
    try:
        main()
    except (OSError, RuntimeError) as error:
        sys.exit(f"error: {error}")
