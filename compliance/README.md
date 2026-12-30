# bigquerysql-compliance

Measures how closely bigquerysql's parser and analyzer reproduce GoogleSQL's
own test corpora, adjusted to what BigQuery actually does. This crate is part
of the bigquerysql workspace and is not published.

GoogleSQL ships thousands of recorded test cases: SQL inputs with the parse
tree, resolved tree or error its reference implementation produces. This crate
replays them against bigquerysql in two tiers:

- `parser`: parse trees and syntax errors, compared byte for byte.
- `analyzer`: resolved trees and analysis errors, compared byte for byte, with
  the corpus's test catalog rebuilt in `src/reference/`.

GoogleSQL records its output under its own language options, which differ from
BigQuery's. Where BigQuery behaves differently, the expected output comes from
BigQuery itself, observed through dry runs.

## Running

The corpora come from the GoogleSQL commit the repository's `googlesql.pin`
names. Fetch it once with `scripts/fetch-googlesql.sh`, or point
`GOOGLESQL_DIR` at a checkout of that commit. Runs are offline.

```sh
cargo run -p bigquerysql-compliance              # score both tiers
cargo run -p bigquerysql-compliance -- --update  # rewrite the status files
cargo test -p bigquerysql-compliance             # unit tests, and the fixtures against the corpus
```

The run exits non-zero when any case's status or reason differs from the
committed status files, and prints the differing rows.

## Reading the report

The first two lines have the counts of the status files. The sections that follow group each
tier's cases:

- `PASS`: the output matches the recording, or BigQuery's behavior where the recording does not
  apply.
- `FAIL for bigquerysql to fix`: another tree or error, or `Unsupported`.
- `FAIL blocked on the harness`: the case needs something this crate does not provide yet, such as
  an object in `src/reference/sample_catalog.txt`, an analyzer setting, or BigQuery's answer.
- `IGNORED`: the recording cannot be compared, for example because it was made with a catalog
  object or a setting that BigQuery does not have.

The report ends with work lists for the analyzer.

## Status files

`data/<tier>/cases.txt` pins the outcome of every case: its key, its status and, unless it passes,
the reason. Its header explains both.

A run fails on any change of status or reason, improvements included, so every change in behavior
shows up in review. After a deliberate change, run `--update` and commit the regenerated file with
it.

`data/parser/bigquery_verified.txt` has what BigQuery's parser answers for cases that fail against
their recording. `scripts/verify_with_bigquery.py` writes it. The rules in
`src/analyzer/overrides.txt` do the same for the analyzer.

## Investigating failures

These environment variables refine a run's report:

- `PARSER_GOLDEN_DETAIL`, `ANALYZER_GOLDEN_DETAIL`: print expected and actual
  output for failing cases whose reason contains the value, 20 or
  `*_DETAIL_LIMIT` of them.
- `PARSER_GOLDEN_VERIFY_SQL`: write the failing parser cases without an answer of
  BigQuery to a file, for `scripts/verify_with_bigquery.py`, which queries live
  BigQuery and needs Google Cloud credentials.

Comparing trees with the reference implementation needs
[googlesql-frontend](https://github.com/fornwall/googlesql-frontend), a
command-line wrapper around GoogleSQL's parser and analyzer, on `PATH`:

```sh
cargo test -p bigquerysql-compliance -- --ignored
```

## Examples

`upstream_diff` compares bigquerysql's parse tree with googlesql-frontend's,
run with BigQuery's language options, and prints each difference. It exits
non-zero when any case differs.

```sh
cargo run -p bigquerysql-compliance --example upstream_diff -- "SELECT 1"
cargo run -p bigquerysql-compliance --example upstream_diff -- --expression "a + 1"
cargo run -p bigquerysql-compliance --example upstream_diff -- --cases cases.txt
```

A cases file holds one input per line, skipping blank and `#` lines; `-`
reads standard input. `--script`, `--type` and `--multiple` select the other
parse roots, and `--resolve` compares resolved trees over GoogleSQL's sample
catalog. `--show` prints equal trees too.

`analyze_lines <file>` analyzes each line of a file of SQL statements, one per
line with newlines escaped, against the table and the graph of
`scripts/bq_fixtures.sql`. It prints one tab-separated row per statement: the
SQL, `ACCEPTS` or the error kind, and the error message. `sweep_functions`
prints calls of every builtin function in that format. The documentation of
`scripts/diff_signatures.py` shows how to compare the function signatures with
BigQuery's.

## Library

An execution engine built on bigquerysql can score its own tier against the same corpora with the
same status files: `harness::status::Tier` names a tier and its directory.
