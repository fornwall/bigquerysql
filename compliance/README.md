# smallquery-compliance

Scores parser, analyzer, and execution fidelity against GoogleSQL corpora.
Fetch them with `scripts/fetch-googlesql.sh`; normal runs are offline.

```sh
cargo run -p smallquery-compliance -- --help
cargo run -p smallquery-compliance -- [ENGINE_FILE_FILTER]
cargo run -p smallquery-compliance -- --update [ENGINE_FILE_FILTER]
```

The filter selects engine filenames; parser and analyzer always run in full.
`data/<tier>/cases.txt` pins statuses and reasons. Any change, including an
improvement, fails until reviewed and regenerated with `--update`. Unselected
engine files retain their statuses. Passing includes correct rejections; the row
score measures execution fidelity. See [AGENTS.md](AGENTS.md) for evidence rules.

Optional resolved-tree comparisons require
[googlesql-frontend](https://github.com/fornwall/googlesql-frontend) on `PATH`:

```sh
cargo test -p smallquery-compliance --test upstream_analyze -- --ignored
```
