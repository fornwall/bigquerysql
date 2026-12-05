#!/usr/bin/env python3
"""Record BigQuery parser evidence for exported corpus cases.

    PARSER_GOLDEN_VERIFY_SQL=/tmp/unanswered.tsv cargo run -p smallquery-compliance
    python3 crates/smallquery-compliance/scripts/verify_with_bigquery.py /tmp/unanswered.tsv

Requests go through scripts/bq_oracle.py and its cache. --project selects the
billing project; --refresh rechecks cached replies. Ledger rows retain the
observation date.

`bq_oracle.parser_verdict` decides each verdict. Expression/type roots cannot be
verified by a query dry run.

The ledger merges observations atomically. tests/status.rs audits each row's
scope, evidence and use.
"""

import argparse
import os
import pathlib
import subprocess
import sys
import tempfile
from concurrent.futures import ThreadPoolExecutor

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[2] / "scripts"))

import bq_oracle as oracle  # noqa: E402

HERE = os.path.dirname(os.path.abspath(__file__))
LEDGER = os.path.join(HERE, os.pardir, "data", "parser", "bigquery_verified.txt")
MARKER = "TODO(unverified):"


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
            rows.append((key, oracle.unescape(sql)))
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


def probe_rows(rows, cache, token):
    """Use cached probes and refuse replies that cannot establish parser behavior."""
    dry_run = oracle.make_cached_dry_run(token, cache, "")
    with ThreadPoolExecutor(max_workers=8) as pool:
        results = list(pool.map(lambda row: oracle.dry_verdict(dry_run, row[1]), rows))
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
    parser.add_argument("--project", default=oracle.DEFAULT_PROJECT)
    parser.add_argument("--cache", default=str(oracle.DEFAULT_CACHE), help="oracle cache path")
    parser.add_argument("--refresh", action="store_true", help="recheck cached replies")
    args = parser.parse_args()
    try:
        rows = read_input(args.input)
        ledger = read_ledger(path)
        if not rows:
            print("no cases to verify; ledger unchanged", file=sys.stderr)
            return
        print(f"verifying {len(rows)} cases in {args.project}", file=sys.stderr)
        oracle.use_project(args.project)
        cache = oracle.Cache(args.cache, refresh=args.refresh)
        try:
            results = probe_rows(rows, cache, oracle.access_token())
        finally:
            cache.close()
        for (key, _), (answer, evidence) in zip(rows, results):
            if (
                answer == "UNCONFIRMED"
                and key in ledger
                and ledger[key].split("\t")[1] != "UNCONFIRMED"
            ):
                raise ValueError(f"{key}: inconclusive probe; existing evidence preserved")
            ledger[key] = f"{key}\t{answer}\t{oracle.escape(evidence)}"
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
