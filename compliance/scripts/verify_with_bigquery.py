#!/usr/bin/env python3
"""Record BigQuery parser evidence for exported corpus cases.

    PARSER_GOLDEN_VERIFY_SQL=/tmp/unanswered.tsv cargo run -p smallquery-compliance
    python3 crates/smallquery-compliance/scripts/verify_with_bigquery.py /tmp/unanswered.tsv

Requests use scripts/bq_oracle.py's cache. --project selects the billing project;
--refresh rechecks cached replies. Ledger rows retain the observation date.

The appended @@@@ probe distinguishes parser rejections from analyzer errors.
Truncated inputs need a separate check because any appended token changes their
error. Expression/type roots cannot be verified by a query dry run.

The ledger merges observations atomically. tests/status.rs audits each row's
scope, evidence and use; keep its verdict rules aligned with verdict() below.
"""

import argparse
import importlib.util
import json
import os
import subprocess
import sys
import tempfile
import urllib.error
import urllib.request
from concurrent.futures import ThreadPoolExecutor

HERE = os.path.dirname(os.path.abspath(__file__))
LEDGER = os.path.join(HERE, os.pardir, "data", "parser", "bigquery_verified.txt")
PROJECT = "bigquerytest-503519"
ENDPOINT = f"https://bigquery.googleapis.com/bigquery/v2/projects/{PROJECT}/queries"
MARKER = "TODO(unverified):"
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


def escape(s):
    return s.replace("\\", "\\\\").replace("\n", "\\n").replace("\r", "\\r").replace("\t", "\\t")


def access_token():
    return subprocess.run(
        ["gcloud", "auth", "application-default", "print-access-token"],
        capture_output=True, text=True, check=True,
    ).stdout.strip()


def dry_run(token, sql):
    """BigQuery's reply, or None when it accepted the input."""
    request = urllib.request.Request(
        ENDPOINT,
        data=json.dumps({"query": sql, "useLegacySql": False, "dryRun": True}).encode(),
        method="POST",
        headers={"Authorization": f"Bearer {token}", "Content-Type": "application/json"},
    )
    try:
        with urllib.request.urlopen(request, timeout=120):
            return None
    except urllib.error.HTTPError as e:
        try:
            return json.load(e)["error"]["message"]
        except Exception:
            return f"HTTP {e.code} with no error message"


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

    The `@@@@` probe in `verdict` is unsound for this shape: a truncated input
    fails *at* end of input, so appending anything necessarily moves the reply,
    which the probe would read as acceptance. No probe is sent here; three
    signals must agree instead:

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


def verdict(token, sql):
    """`(verdict, evidence)` for one input.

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
    reply = dry_run(token, sql)
    truncated = rejected_at_end_of_input(sql, reply)
    if truncated != "no":
        seen = f"{reply}; not probed: a syntax error at end of input, which `{PROBE}` cannot leave alone"
        return (upstream_shape(reply) if truncated == "yes" else "UNCONFIRMED"), seen
    probed = dry_run(token, sql.rstrip() + " " + PROBE)
    seen = f"{'accepted outright' if reply is None else reply}; with `{PROBE}` appended: {probed}"
    if probed is not None and probed.startswith("Syntax error:") and PROBE[:2] in probed:
        return "ACCEPTS", seen
    if reply is not None and probed == reply and reported_position(reply) is not None:
        return upstream_shape(reply), seen
    return "UNCONFIRMED", seen


def with_request_context(evidence, project, observed):
    """Keep a cached oracle probe's project and observation date in the ledger."""
    return f"[project={project}; dry_run=true; observed={observed}] {evidence}"


def read_ledger(path=LEDGER):
    rows = {}
    try:
        with open(path) as source:
            for number, line in enumerate(source, start=1):
                if line.startswith("#") or not line.strip():
                    continue
                line = line.rstrip("\n")
                fields = line.split("\t")
                if len(fields) != 3 or not fields[0]:
                    raise ValueError(f"{path}:{number}: expected key, verdict and evidence")
                if fields[0] in rows:
                    raise ValueError(f"{path}:{number}: duplicate case key {fields[0]!r}")
                rows[fields[0]] = line
    except FileNotFoundError:
        pass
    return rows


def read_input(path):
    """Read the parser export's four columns or explicit <key>\\t<sql> rows."""
    rows, seen = [], set()
    with open(path) as source:
        for number, line in enumerate(source, start=1):
            if not line.strip() or line.startswith("#"):
                continue
            fields = line.rstrip("\n").split("\t")
            if len(fields) == 4 and fields[1] == MARKER:
                key, sql = fields[0], fields[3]
            elif len(fields) == 2:
                key, sql = fields
            else:
                raise ValueError(f"{path}:{number}: expected <key>\\t<sql> or a parser export row")
            if not key or key in seen:
                raise ValueError(f"{path}:{number}: empty or duplicate case key {key!r}")
            seen.add(key)
            rows.append((key, unescape(sql)))
    return rows


def write_ledger(
    ledger,
    path=LEDGER,
    header=None,
    temporary_prefix=".bigquery_verified.",
):
    """Written to a temporary file and renamed over the ledger: a
    truncate-in-place interrupted half-way would lose answers already paid for.
    `mkstemp` opens at 0600, so the ledger's existing mode is put back."""
    if header is None:
        header = HEADER
    handle, temporary = tempfile.mkstemp(
        dir=os.path.dirname(path), prefix=temporary_prefix
    )
    try:
        with os.fdopen(handle, "w") as f:
            f.write(header)
            for _, line in sorted(ledger.items()):
                f.write(line + "\n")
        try:
            mode = os.stat(path).st_mode & 0o777
        except FileNotFoundError:
            mode = 0o644
        os.chmod(temporary, mode)
        os.replace(temporary, path)
    except BaseException:
        os.unlink(temporary)
        raise


def load_oracle():
    path = os.path.join(HERE, "..", "..", "..", "scripts", "bq_oracle.py")
    spec = importlib.util.spec_from_file_location("bq_oracle", path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def probe_rows(rows, oracle, cache, token):
    """Use cached probes and refuse replies that cannot establish parser behavior."""
    previous = oracle.vq.dry_run
    oracle.vq.dry_run = oracle.make_cached_dry_run(token, cache, "")
    try:
        with ThreadPoolExecutor(max_workers=8) as pool:
            results = list(pool.map(lambda row: oracle.dry_verdict(token, row[1]), rows))
    finally:
        oracle.vq.dry_run = previous
    verified = []
    for (key, sql), (answer, evidence) in zip(rows, results):
        if answer.startswith("POST_PARSE "):
            answer = "ACCEPTS"
        if answer == "ACCOUNT" or (
            answer.startswith("ERROR:") and " [at " not in answer
        ):
            raise ValueError(f"{key}: no parser evidence; ledger unchanged: {evidence}")
        observed = cache.fetched_on("dry", "", sql) or "undated"
        verified.append((answer, with_request_context(evidence, oracle.PROJECT, observed)))
    return verified


def verify_ledger(path, header):
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("input", help="exported corpus cases (TSV)")
    parser.add_argument("--project", default=PROJECT)
    parser.add_argument("--cache", help="oracle cache path")
    parser.add_argument("--refresh", action="store_true", help="recheck cached replies")
    args = parser.parse_args()
    try:
        rows = read_input(args.input)
        ledger = read_ledger(path)
        if not rows:
            print("no cases to verify; ledger unchanged", file=sys.stderr)
            return
        print(f"verifying {len(rows)} cases in {args.project}", file=sys.stderr)
        oracle = load_oracle()
        oracle.use_project(args.project)
        cache = oracle.Cache(args.cache or oracle.DEFAULT_CACHE, refresh=args.refresh)
        try:
            results = probe_rows(rows, oracle, cache, oracle.vq.access_token())
        finally:
            cache.close()
        for (key, _), (answer, evidence) in zip(rows, results):
            if (
                answer == "UNCONFIRMED"
                and key in ledger
                and ledger[key].split("\t")[1] != "UNCONFIRMED"
            ):
                raise ValueError(f"{key}: inconclusive probe; existing evidence preserved")
            ledger[key] = f"{key}\t{answer}\t{escape(evidence)}"
        write_ledger(ledger, path=path, header=header)
        unconfirmed = sum(answer == "UNCONFIRMED" for answer, _ in results)
        print(f"{path}: {len(ledger)} cases; {len(rows)} probed, {unconfirmed} unconfirmed", file=sys.stderr)
    except (OSError, RuntimeError, ValueError, subprocess.CalledProcessError) as error:
        parser.exit(1, f"error: {error}\n")


def main():
    verify_ledger(LEDGER, HEADER)


HEADER = """\
# What real BigQuery does with the corpus cases upstream's recording does not
# cover, observed rather than reasoned about.
#
# Every line here is a dry-run reply; a request-context prefix names its project
# and observation date. Rows without a prefix use bigquerytest-503519. This is
# what lets an entry in bigquery_overrides.txt stop being a placeholder. Nothing
# may be added by hand or by inference, only by
# `crates/smallquery-compliance/scripts/verify_with_bigquery.py`, where the
# method is documented.
#
# One entry per line, sorted, tab-separated:
#
#   <case key>\\t<what BigQuery does>\\t<the reply it is read from>
#
# The verdict is one of:
#   ERROR: ...    a syntax error, rewritten into `upstream_string()` shape
#   ACCEPTS       the parser consumed the whole input; whatever rejected it
#                 afterwards is in the evidence, as is the trailing-`@@@@` reply
#   UNCONFIRMED   neither could be shown — carries no weight, and leaves the
#                 case behind whichever placeholder it already had
#
# An evidence column reading `not probed: a syntax error at end of input` is the
# one shape the `@@@@` reply says nothing about; see `rejected_at_end_of_input`.
#
# The evidence column is not commentary: `tests/status.rs`'s
# `bigquery_verified_ledger_is_evidence` re-derives every verdict from it, and
# fails on a row whose verdict does not follow, on a row belonging to a case a
# dry run cannot be asked about, and on a row no override reads any more. A row
# goes stale by being SPENT, not by being wrong: it is dropped
# (`PARSER_GOLDEN_PRUNE_VERIFIED=1`) and re-asked if the case comes back.
"""

if __name__ == "__main__":
    main()
