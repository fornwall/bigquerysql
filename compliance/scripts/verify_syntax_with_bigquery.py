#!/usr/bin/env python3
"""Record cached BigQuery syntax evidence for analyzer corpus cases.

    ANALYZER_GOLDEN_VERIFY_SQL=/tmp/unasked.tsv cargo run -p bigquerysql-compliance
    python3 compliance/scripts/verify_syntax_with_bigquery.py /tmp/unasked.tsv

Uses the parser verifier's probe, cache and CLI options. Only statement-root
syntax errors are eligible; dry runs cannot provide resolved trees. src/analyzer/expectations.rs defines the export's scope.
"""

import os
import pathlib
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))

import verify_with_bigquery as parser_verifier  # noqa: E402

HERE = os.path.dirname(os.path.abspath(__file__))
LEDGER = os.path.join(HERE, os.pardir, "data", "analyzer", "bigquery_syntax_verified.txt")


def main():
    parser_verifier.verify_ledger(LEDGER, HEADER)


HEADER = """\
# What real BigQuery does with the analyzer corpus cases whose recording is a
# SYNTAX ERROR, observed rather than inferred.
#
# Every line is a dry-run reply; request-context prefixes identify the project
# and observation date. Unprefixed rows use bigquerytest-503519. All use the
# same `@@@@` probe as the parser harness. Nothing may be added by hand or
# by inference; only `compliance/scripts/verify_syntax_with_bigquery.py`
# writes it.
#
# Scope, and it is narrow on purpose: a syntax error is raised before name
# resolution and needs no sample-catalog table. No recorded resolver error is
# eligible. `src/analyzer/expectations.rs` carries the boundary.
#
# One entry per line, sorted, tab-separated:
#
#   <case key>\\t<what BigQuery does>\\t<the reply it is read from>
#
# The verdict is one of:
#   ERROR: ...    a syntax error, rewritten into `upstream_string()` shape
#   ACCEPTS       the parser consumed the whole input. For a case recorded as a
#                 syntax error that is news, but not an expectation this harness
#                 can carry: the expectation would be a resolved TREE, which a
#                 dry run cannot yield. Reported under `News:`
#   UNCONFIRMED   neither could be shown — carries no weight, and leaves the
#                 case scored against upstream's recording as before.
#
# Every compliance run re-derives each verdict from its evidence, and fails on a
# row whose verdict does not follow and on a row whose case is no longer a
# statement recorded as a syntax error.
"""

if __name__ == "__main__":
    main()
