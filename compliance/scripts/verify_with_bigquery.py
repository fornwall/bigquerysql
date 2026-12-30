#!/usr/bin/env python3
"""Ask BigQuery what its parser answers for corpus cases, for `data/parser/bigquery_verified.txt`.

    PARSER_GOLDEN_VERIFY_SQL=/tmp/unanswered.tsv cargo run -p bigquerysql-compliance
    python3 compliance/scripts/verify_with_bigquery.py /tmp/unanswered.tsv

The export has the failing cases without an answer, as `<key>\\t<sql>` lines. Dry runs go through
`scripts/bq_oracle.py` and its cache, whose `parser_verdict` says how one shows what the parser did.
"""

import argparse
import pathlib
import sys
from concurrent.futures import ThreadPoolExecutor

ROOT = pathlib.Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))

import bq_oracle as oracle  # noqa: E402

LEDGER = ROOT / "compliance/data/parser/bigquery_verified.txt"


def read_rows(path, columns):
    """The tab-separated rows of a file by their first field."""
    rows = {}
    for number, line in enumerate(path.read_text().splitlines(), start=1):
        if not line or line.startswith("#"):
            continue
        key, *rest = line.split("\t")
        if not key or key in rows or len(rest) != columns - 1:
            raise ValueError(f"{path}:{number}: no {columns} fields, or a key that is there twice")
        rows[key] = rest
    return rows


def answers(asked, cache, token):
    """The `(answer, where and when)` of each `(key, sql)`."""
    dry_run = oracle.make_cached_dry_run(token, cache, "")
    with ThreadPoolExecutor(max_workers=8) as pool:
        verdicts = pool.map(lambda case: oracle.dry_verdict(dry_run, case[1]), asked)
    found = []
    for (key, sql), (answer, evidence) in zip(asked, verdicts):
        if answer.startswith("POST_PARSE "):
            answer = "ACCEPTS"
        if answer != "ACCEPTS" and not (answer.startswith("ERROR: ") and oracle.reported_position(answer)):
            raise ValueError(f"{key}: {answer}, which shows nothing about the parser: {evidence}")
        when = cache.fetched_on("dry", "", sql) or "undated"
        found.append((answer.removeprefix("ERROR: "), f"{oracle.PROJECT} {when}"))
    return found


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("input", type=pathlib.Path, help="the exported cases")
    parser.add_argument("--project", default=oracle.DEFAULT_PROJECT)
    parser.add_argument("--cache", default=str(oracle.DEFAULT_CACHE), help="oracle cache path")
    parser.add_argument("--refresh", action="store_true", help="ask again for cached replies")
    args = parser.parse_args()
    asked = [(key, oracle.unescape(sql)) for key, [sql] in read_rows(args.input, 2).items()]
    if not asked:
        sys.exit("no cases to ask about")
    rows = read_rows(LEDGER, 3)
    oracle.use_project(args.project)
    cache = oracle.Cache(args.cache, refresh=args.refresh)
    try:
        found = answers(asked, cache, oracle.access_token())
    finally:
        cache.close()
    rows.update((key, answer) for (key, _), answer in zip(asked, found))
    lines = ("\t".join([key, *row]) + "\n" for key, row in sorted(rows.items()))
    LEDGER.write_text(HEADER + "".join(lines))
    print(f"{LEDGER}: {len(rows)} cases, {len(asked)} asked")


HEADER = """\
# What BigQuery answers for parser corpus cases whose recording it contradicts, because upstream
# recorded them under other settings than BigQuery's or its parser is another version.
#
# Only `compliance/scripts/verify_with_bigquery.py` adds rows, from dry runs. Delete the row of a
# case that is not in the corpus any more.
#
#   <case key>\\t<syntax error, or `ACCEPTS`>\\t<project and date of the dry run>
#
# `ACCEPTS` is about the parser: something after it can still refuse the statement.
"""

if __name__ == "__main__":
    main()
