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
BigQuery itself, observed through dry runs, or from GoogleSQL's reference
implementation run with BigQuery's options.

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

The first two lines summarize each tier as the status files count it. The
per-tier sections that follow break the result down:

- `PASS`: cases whose output matches, as a share of the cases bigquerysql could
  pass today (passing cases plus failures for bigquerysql to fix).
- `FAIL ... for bigquerysql to fix`: the parser or analyzer produced a
  different tree or error, or reported `Unsupported`.
- `FAIL ... blocked on the harness`: the case needs something this crate does
  not provide yet, such as a catalog object in `src/reference/catalog.rs`, an
  analyzer setting, or BigQuery evidence for its expected output.
- `IGNORED`: the recording cannot be compared, for example because it was made
  with a catalog object or setting BigQuery does not have.
- Overrides: cases scored against BigQuery's behavior instead of the corpus's
  recorded output, grouped by why that output does not apply.

The analyzer section ends with work lists: missing fixture objects, names
bigquerysql failed to resolve, corpus features this crate does not model, and
`Unsupported` cases by corpus file.

## Status files

`data/<tier>/cases.txt` pins the outcome of every case, one tab-separated row
per case: its key, its status and, unless it passes, the reason.

- `passing`: the output matches the expectation, including a correct rejection.
- `passing(override)`: it matches BigQuery's behavior, which replaced the
  corpus's recorded output.
- `failing`: it does not match; the reason is the actual difference.
- `ignored`: the case is not scored, for the stated reason.

A run fails on any change of status or reason, improvements included, so every
change in behavior shows up in review. After a deliberate change, run
`--update` and commit the regenerated file with it. The header of each
`cases.txt` explains the reason prefixes people write by hand.

The other files under `data/` hold the expected output that replaces the
corpus's recorded output where it does not apply to BigQuery. Do not edit them
by hand:

- `parser/bigquery_verified.txt`, `analyzer/bigquery_syntax_verified.txt`:
  BigQuery dry-run verdicts, written by `scripts/verify_with_bigquery.py` and
  `scripts/verify_syntax_with_bigquery.py`.
- `parser/upstream_trees.txt`: parse trees from the reference implementation
  run with BigQuery's language options, written by
  `scripts/ask_googlesql_frontend.py`.
- `parser/bigquery_overrides.txt`: every parser override without such
  evidence, with the output it expects; `--update` writes it.

The run checks that each evidence row still names a corpus case, is still
used, and, for the BigQuery files, holds the verdict its recorded reply
supports; it fails otherwise. `PARSER_GOLDEN_PRUNE_VERIFIED=1 cargo run -p
bigquerysql-compliance` removes the rows of `parser/bigquery_verified.txt` that
are no longer used, and prints each one. [AGENTS.md](AGENTS.md) has the rules
for adding evidence.

## Investigating failures

These environment variables refine a run's report:

- `PARSER_GOLDEN_DETAIL`, `ANALYZER_GOLDEN_DETAIL`: print expected and actual
  output for failing cases whose reason contains the value; `*_DETAIL_LIMIT`
  caps the count, `0` lifts the cap.
- `PARSER_GOLDEN_BY_FILE`, `PARSER_GOLDEN_BY_BUCKET`, `ANALYZER_GOLDEN_BY_FILE`,
  `ANALYZER_GOLDEN_BY_MESSAGE`: group matching cases.
- `PARSER_GOLDEN_VERIFY_SQL`, `ANALYZER_GOLDEN_VERIFY_SQL`,
  `PARSER_GOLDEN_TREE_SQL`: export cases that still lack evidence to a file,
  for `scripts/verify_with_bigquery.py`, `scripts/verify_syntax_with_bigquery.py`
  and `scripts/ask_googlesql_frontend.py` respectively. The first two query
  live BigQuery and need Google Cloud credentials.

Comparing resolved trees with the reference implementation needs
[googlesql-frontend](https://github.com/fornwall/googlesql-frontend), a
command-line wrapper around GoogleSQL's parser and analyzer, on `PATH`:

```sh
cargo test -p bigquerysql-compliance -- --ignored
```

`scripts/gate.sh --commit` runs these tests when the `googlesql-frontend` on
`PATH` is built from the commit in `googlesql.pin`, and says so when it is not.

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
parse roots, `--show`
prints matching trees too, and `--features=<spec>` replaces BigQuery's feature
set. `--answer=<export>` answers a `PARSER_GOLDEN_TREE_SQL` export for
`scripts/ask_googlesql_frontend.py`.

`analyze_lines` analyzes each line of a file of SQL statements, one per line
with newlines escaped, against a catalog that mirrors the `sq_scratch` fixtures
`scripts/bq_oracle.py` creates. It prints one tab-separated row per statement:
the SQL, `ACCEPTS` or the error kind, and the error message. The root
crate's `scripts/sweep_functions.py` and `scripts/diff_signatures.py` use it to
compare function signatures with BigQuery's:

```sh
cargo run --release -p bigquerysql-compliance --example analyze_lines -- cases.txt
```

## Library

The crate is also a library, so that an execution engine built on bigquerysql
can score its own tier against the same corpora with the same status-file
mechanics. A tier names its status file with a `harness::status::Tier`, so each
crate keeps its `cases.txt` beside the code that measures it:

```rust
use bigquerysql_compliance::harness::status::{self, Tier};

const ENGINE: Tier = Tier {
    name: "engine",
    data_dir: concat!(env!("CARGO_MANIFEST_DIR"), "/data/engine"),
    update_command: "cargo run -p my-engine-compliance -- --update",
};

fn pinned() -> Result<status::Rows, String> {
    status::read(ENGINE)
}
```
