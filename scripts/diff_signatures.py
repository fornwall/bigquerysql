#!/usr/bin/env python3
"""Compare overload lists in bigquerysql and BigQuery signature errors.

    cargo build --release -p bigquerysql-compliance --examples
    target/release/examples/sweep_functions listing > cases.sql
    target/release/examples/analyze_lines cases.sql > ours.tsv
    python3 scripts/bq_oracle.py batch --no-parse-probe cases.sql > bq.tsv
    python3 scripts/diff_signatures.py ours.tsv bq.tsv

`ONLY BQ` and `ONLY OURS` are overloads that one side lists, and `ORDER` the
same overloads in a different order. These are candidates for further testing:
error messages do not establish whether a particular call succeeds or which
overload it selects.
"""

import argparse
import pathlib
import re
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))

from bq_oracle import unescape  # noqa: E402


def read(path):
    """The message of each statement in a TSV file."""
    with open(path) as f:
        rows = [line.rstrip("\n").split("\t") for line in f]
    return {row[0]: unescape(row[2]) for row in rows if len(row) >= 3}


def signatures(message):
    """The `Signature: …` lines in order, without their continuation lines."""
    return [m.strip() for m in re.findall(r"^\s*Signature: (.*)$", message, re.M)]


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("ours", help="`analyze_lines` TSV")
    parser.add_argument("bigquery", help="`bq_oracle.py` TSV for the same case file")
    args = parser.parse_args()
    analyzed, answered = read(args.ours), read(args.bigquery)
    differences = 0
    for sql in filter(answered.__contains__, analyzed):
        ours, theirs = signatures(analyzed[sql]), signatures(answered[sql])
        if ours == theirs:
            continue
        differences += 1
        if set(ours) == set(theirs):
            print(f"ORDER    {sql}\n  ours: {ours}\n  bq:   {theirs}")
            continue
        print(f"DIFFER   {sql}")
        for label, some, others in (("BQ  ", theirs, ours), ("OURS", ours, theirs)):
            for signature in some:
                if signature not in others:
                    print(f"  ONLY {label} {signature}")
    print(f"\n{differences} name(s)/arity(ies) differ, of {len(analyzed)} asked", file=sys.stderr)


if __name__ == "__main__":
    main()
