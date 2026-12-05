# bigquerysql-compliance

Scores bigquerysql's parser and analyzer against the corpora GoogleSQL ships
with itself. Fetch the commit the repository's `googlesql.pin` names with its
`scripts/fetch-googlesql.sh`, or point `GOOGLESQL_DIR` at a checkout; normal
runs are offline.

```sh
cargo run -p bigquerysql-compliance
cargo run -p bigquerysql-compliance -- --update
```

`data/<tier>/cases.txt` pins every case's status and reason. Any change,
including an improvement, fails until it is regenerated with `--update` and
reviewed. A pass includes a correct rejection. See [AGENTS.md](AGENTS.md) for
the evidence rules.

A run reads these environment variables:

- `PARSER_GOLDEN_DETAIL`, `ANALYZER_GOLDEN_DETAIL`: show expected and actual
  output for failing cases whose reason contains the value; `*_DETAIL_LIMIT`
  caps them, `0` lifts the cap.
- `PARSER_GOLDEN_BY_FILE`, `PARSER_GOLDEN_BY_BUCKET`, `ANALYZER_GOLDEN_BY_FILE`,
  `ANALYZER_GOLDEN_BY_MESSAGE`: group matching cases.
- `PARSER_GOLDEN_VERIFY_SQL`, `ANALYZER_GOLDEN_VERIFY_SQL`,
  `PARSER_GOLDEN_TREE_SQL`: export the unanswered questions to a file for
  `scripts/verify_with_bigquery.py`, `scripts/verify_syntax_with_bigquery.py`
  and `scripts/ask_googlesql_frontend.py`.

Optional resolved-tree comparisons require
[googlesql-frontend](https://github.com/fornwall/googlesql-frontend) on `PATH`:

```sh
cargo test -p bigquerysql-compliance --test upstream_analyze -- --ignored
```

## Library

smallquery's engine tier scores with this crate's ledger mechanics and corpus
readers. A tier names its ledger with a `harness::status::Tier`, so each crate
keeps its `cases.txt` beside the code that measures it:

```rust
use bigquerysql_compliance::harness::status::{self, Tier};

const ENGINE: Tier = Tier {
    name: "engine",
    data_dir: concat!(env!("CARGO_MANIFEST_DIR"), "/data/engine"),
    update_command: "cargo run -p smallquery-compliance -- --update",
};

fn pinned() -> Result<status::Rows, String> {
    status::read(ENGINE)
}
```
