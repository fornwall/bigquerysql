#!/usr/bin/env python3
"""Add GoogleSQL's parse trees to `data/parser/upstream_trees.txt`.

BigQuery accepts the exported corpus cases, but a dry run returns no tree, and
no recording has one for BigQuery's language options.

    PARSER_GOLDEN_TREE_SQL=/tmp/unasked.tsv cargo run -p bigquerysql-compliance
    python3 compliance/scripts/ask_googlesql_frontend.py /tmp/unasked.tsv

The export has the cases without a tree. To record all of them again, as a
change of the request needs, delete the file before the export. A case for
which googlesql-frontend has an error stays without a tree: BigQuery accepts it,
so find out why.
"""

import pathlib
import subprocess
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))

import verify_with_bigquery as verifier  # noqa: E402

CRATE = pathlib.Path(__file__).resolve().parents[1]
LEDGER = CRATE / "data" / "parser" / "upstream_trees.txt"
REQUEST_HEADER = "# googlesql-frontend request: "

HEADER = """\
# The tree reference GoogleSQL builds for corpus inputs whose recorded output is
# not BigQuery's to reproduce and which BigQuery accepts anyway.
#
# Written by `compliance/scripts/ask_googlesql_frontend.py`;
# nothing in the build writes it and nothing in the build may. Do not hand-edit:
# every compliance run checks that each row still names a corpus case
# googlesql-frontend can answer for, under the root it records, in the
# rendering the tool produces, and that an override uses it.
#
# The sibling of `bigquery_verified.txt`: that file answers "does BigQuery
# take this input, and with what message"; this one answers "what shape does
# GoogleSQL build". A row in the wrong file answers a question nobody asked.
#
# The `# googlesql-frontend request:` line below is the question every row
# answers, re-derived on every run of the suite from the tables that make up
# BigQuery's configuration. If it fails there, one of those moved and these
# trees have to be recorded again:
#
#   PARSER_GOLDEN_TREE_SQL=<path> cargo run -p bigquerysql-compliance
#   python3 compliance/scripts/ask_googlesql_frontend.py <path>
#   cargo run -p bigquerysql-compliance -- --update
#
# One row per line, sorted, tab-separated:
#
#   <case key>\\t<the dump, newlines escaped>\\t<the parse root it was asked under>
#
# The dump is snippet-free because googlesql-frontend's dumper prints no
# ` [snippet]`; the comparison re-renders ours the same way.
"""


def upstream_diff(*args):
    argv = ["cargo", "run", "-q", "--example", "upstream_diff", "--", *args]
    output = subprocess.run(argv, cwd=CRATE, stdout=subprocess.PIPE, text=True, check=True)
    return output.stdout.splitlines()


def committed_rows(request_line):
    """The rows of the file, which must answer the request of today."""
    rows = verifier.read_ledger(LEDGER)
    if rows and request_line not in LEDGER.read_text().splitlines():
        sys.exit(f"{LEDGER} answers another request. Delete it, and export the cases again.")
    return rows


def add_answers(rows, asked, answers):
    """Add the `<key>\\t<tree or error>\\t<root>` lines that have a tree."""
    if [answer.split("\t")[0] for answer in answers] != asked:
        sys.exit(f"not one answer for each case in its order; {LEDGER} is unchanged")
    for key, answer in zip(asked, answers):
        if not answer.split("\t")[1].startswith("ERROR: "):
            rows[key] = answer
        elif key in rows:
            sys.exit(f"{key} has a tree in {LEDGER}, which is unchanged, and now an error")


def main():
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    export = pathlib.Path(sys.argv[1]).resolve()
    asked = [line.split("\t")[0] for line in export.read_text().splitlines()]
    if not asked:
        sys.exit(f"{export} has no case; {LEDGER} is unchanged")
    request_line = REQUEST_HEADER + upstream_diff("--print-request")[0]
    rows = committed_rows(request_line)
    add_answers(rows, asked, upstream_diff("--answer", str(export)))
    verifier.write_ledger(rows, LEDGER, f"{HEADER}{request_line}\n")
    print(f"{LEDGER}: {len(rows)} trees; {len(asked)} cases asked")


if __name__ == "__main__":
    main()
