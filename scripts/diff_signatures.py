#!/usr/bin/env python3
"""Compare overload lists in bigquerysql and BigQuery signature errors.

A `No matching signature` reply lists candidate overloads:

    No matching signature for function ABS
      Argument types: STRUCT<x INT64, y STRING>
      Signature: ABS(INT64)
      ...

Read TSV output from `cargo run --release -p bigquerysql-compliance --example
analyze_lines` and `scripts/bq_oracle.py` for the same case file. Report:

* `ONLY BQ`: an overload listed only by BigQuery.
* `ONLY OURS`: an overload listed only by bigquerysql.
* `ORDER`: the same overloads in a different order.

These differences identify candidates for further testing; error messages do
not establish whether a particular call succeeds or which overload it selects.

    python3 scripts/diff_signatures.py listing.ours.tsv listing.bq.tsv
"""

import argparse
import pathlib
import re
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))

from bq_oracle import unescape  # noqa: E402


def read(path):
    rows = {}
    with open(path) as f:
        for line in f:
            fields = line.rstrip("\n").split("\t")
            if len(fields) < 3:
                continue
            rows[fields[0]] = (fields[1], unescape(fields[2]))
    return rows


def signatures(message):
    """Extract `Signature: …` lines in order, excluding continuation diagnostics."""
    return [m.strip() for m in re.findall(r"^\s*Signature: (.*)$", message, re.M)]


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("ours", help="`analyze_lines` TSV")
    parser.add_argument("bigquery", help="`bq_oracle.py` TSV for the same case file")
    args = parser.parse_args()
    analyzed, answered = read(args.ours), read(args.bigquery)
    findings = 0
    for sql, (_, our_message) in analyzed.items():
        if sql not in answered:
            continue
        _, bigquery_message = answered[sql]
        ours, theirs = signatures(our_message), signatures(bigquery_message)
        if not ours and not theirs:
            continue
        only_bq = [s for s in theirs if s not in ours]
        only_ours = [s for s in ours if s not in theirs]
        if not only_bq and not only_ours:
            if ours != theirs:
                findings += 1
                print(f"ORDER    {sql}\n  ours: {ours}\n  bq:   {theirs}")
            continue
        findings += 1
        print(f"DIFFER   {sql}")
        for s in only_bq:
            print(f"  ONLY BQ   {s}")
        for s in only_ours:
            print(f"  ONLY OURS {s}")
    print(f"\n{findings} name(s)/arity(ies) differ, of {len(analyzed)} asked", file=sys.stderr)


if __name__ == "__main__":
    main()
