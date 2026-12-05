#!/usr/bin/env python3
"""Compare overload lists in bigquerysql and BigQuery signature errors.

A `No matching signature` reply lists candidate overloads:

    No matching signature for function ABS
      Argument types: STRUCT<x INT64, y STRING>
      Signature: ABS(INT64)
      ...

Read TSV output from `cargo run --release -p bigquerysql-compliance --example
port_answers` and `scripts/bq_oracle.py` for the same case file. Report:

* `ONLY BQ`: an overload listed only by BigQuery.
* `ONLY PORT`: an overload listed only by bigquerysql (the port).
* `ORDER`: the same overloads in a different order.

These differences identify candidates for further testing; error messages do
not establish whether a particular call succeeds or which overload it selects.

    python3 scripts/diff_signatures.py listing.port.tsv listing.bq.tsv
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
    parser.add_argument("port", help="`port_answers` TSV")
    parser.add_argument("service", help="`bq_oracle.py` TSV for the same case file")
    args = parser.parse_args()
    port, service = read(args.port), read(args.service)
    findings = 0
    for sql, (_, port_message) in port.items():
        if sql not in service:
            continue
        _, service_message = service[sql]
        ours, theirs = signatures(port_message), signatures(service_message)
        if not ours and not theirs:
            continue
        only_bq = [s for s in theirs if s not in ours]
        only_port = [s for s in ours if s not in theirs]
        if not only_bq and not only_port:
            if ours != theirs:
                findings += 1
                print(f"ORDER    {sql}\n  port: {ours}\n  bq:   {theirs}")
            continue
        findings += 1
        print(f"DIFFER   {sql}")
        for s in only_bq:
            print(f"  ONLY BQ   {s}")
        for s in only_port:
            print(f"  ONLY PORT {s}")
    print(f"\n{findings} name(s)/arity(ies) differ, of {len(port)} asked", file=sys.stderr)


if __name__ == "__main__":
    main()
