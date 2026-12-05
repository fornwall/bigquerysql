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

Upstream records output under GoogleSQL's language options, which differ from
BigQuery's. Where BigQuery answers differently, the expected output comes from
BigQuery itself, observed through dry runs, or from the reference
implementation run with BigQuery's options.

## Running

The corpora come from the GoogleSQL commit the repository's `googlesql.pin`
names. Fetch it once with `scripts/fetch-googlesql.sh`, or point
`GOOGLESQL_DIR` at a checkout of that commit. Runs are offline.

```sh
cargo run -p bigquerysql-compliance              # score both tiers
cargo run -p bigquerysql-compliance -- --update  # rewrite the status files
```

## Status files

`data/<tier>/cases.txt` pins the outcome of every case, one tab-separated row
per case: its key, its status and, unless it passes, the reason.

- `passing`: the output matches the expectation, including a correct rejection.
- `passing(override)`: it matches BigQuery's answer, which replaced upstream's
  recording.
- `failing`: it does not match; the reason is the actual difference.
- `ignored`: the case is not scored, for the stated reason.

A run fails on any change of status or reason, improvements included, so every
change in behavior shows up in review. After a deliberate change, run
`--update` and commit the regenerated file with it. The header of each
`cases.txt` explains the reason prefixes people write by hand.

The other files under `data/` are evidence: records of what BigQuery or the
reference implementation answered for cases where upstream's recording does not
apply. The scripts in `scripts/` write them and `tests/status.rs` checks that
each row is still used and valid; do not edit them by hand. [AGENTS.md](AGENTS.md)
has the rules for adding evidence.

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
cargo test -p bigquerysql-compliance --test upstream_analyze -- --ignored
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
