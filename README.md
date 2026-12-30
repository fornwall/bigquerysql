# bigquerysql

[![crates.io](https://img.shields.io/crates/v/bigquerysql)](https://crates.io/crates/bigquerysql)
[![docs.rs](https://img.shields.io/docsrs/bigquerysql)](https://docs.rs/bigquerysql)

A Rust library that parses and analyzes BigQuery SQL. It turns SQL text into a
syntax tree, then resolves every name against a catalog you provide and
type-checks the statement. The result is either a typed, name-resolved tree
or the error BigQuery would report, down to its message and position. It has
no dependencies and executes nothing.

It serves

- tools that check SQL before it reaches BigQuery, offline and without
  credentials: editors, linters, CI checks;
- static analysis: which tables and columns a query reads, what its result
  columns and types are, what types its query parameters need;
- query engines, emulators and transpilers, which lower the resolved tree to
  their own plan.

It is not a query engine, a BigQuery client, a formatter or a parser for other
SQL dialects, and it is not affiliated with Google.

## Quick start

```sh
cargo add bigquerysql
```

Build a catalog with a table, analyze a query against it, and inspect the
result:

```rust
use bigquerysql::{Column, SimpleCatalog, SimpleTable, Type, analyze};

let catalog = SimpleCatalog::new().with_table(SimpleTable::new(
    "orders",
    vec![
        Column::new("id", Type::Int64),
        Column::new("customer", Type::String),
        Column::new("amount", Type::Numeric),
    ],
));

let sql = "SELECT customer, SUM(amount) AS total FROM orders GROUP BY customer";
let analysis = analyze(sql, &catalog)?;

// The result columns and their types.
let columns: Vec<String> = analysis
    .output_columns()
    .expect("a SELECT is a query")
    .iter()
    .map(|output| format!("{} {}", output.name, output.column.ty))
    .collect();
assert_eq!(columns, ["customer STRING", "total NUMERIC"]);

// The tables the query reads.
let tables: Vec<&str> = analysis.table_scans().map(|scan| scan.table.name.as_str()).collect();
assert_eq!(tables, ["orders"]);

// Errors carry BigQuery's message and position.
let error = analyze("SELECT total FROM orders", &catalog).unwrap_err();
assert_eq!(error.to_string(), "Unrecognized name: total at [1:8]");
# Ok::<(), bigquerysql::Error>(())
```

The repository's examples go further:

```sh
cargo run --example hello -- "SELECT 1 + 2 AS x"   # print the parse and resolved trees
cargo run --example referenced_columns              # list the columns a query reads
```

The [documentation](https://docs.rs/bigquerysql) has a tour of the API. The
crate is experimental: any release may change it. The parser and the analyzer
need 2 MiB of stack, which threads other than the main one may not have.

## Relation to GoogleSQL

The crate is a Rust port of the front end of
[GoogleSQL](https://github.com/google/googlesql), the SQL dialect that BigQuery
uses. It neither downloads nor links GoogleSQL. Its trees keep GoogleSQL's node
names and structure, so GoogleSQL's documentation of its resolved AST largely
applies. Where BigQuery differs from GoogleSQL, the crate follows BigQuery:

- Functions and system variables that BigQuery adds, such as `VECTOR_SEARCH` and
  `@@project_id`, are built in.
- Language features that BigQuery does not enable are rejected.
- Error messages have BigQuery's words and positions.
- BigQuery's own rules are enforced, such as those for options and DDL.

GoogleSQL can rewrite some constructs, such as `PIVOT`, into simpler ones after
analysis. This crate leaves that to the consumer.

## Known limitations

- Some valid GoogleSQL is not supported yet and fails with an error of its own
  kind, `ErrorKind::Unsupported`. The crate is tested against GoogleSQL's own
  test cases; the status files in the repository's `compliance/data/` list every
  case that fails and why.
- Analysis does not evaluate what needs data, storage or a clock, such as the
  values of options computed at run time. The catalog can supply them; without
  them, the checks that depend on them are skipped.
- `service::analyze_script` checks a script as far as BigQuery's dry run does: it
  stops at an `IF` or a loop, and after a statement that creates or drops a table.

## Contributing

[CONTRIBUTING.md](https://github.com/fornwall/bigquerysql/blob/main/CONTRIBUTING.md)
describes how to build and test the crate and what a change needs.

## License

Apache-2.0; see
[LICENSE.txt](https://github.com/fornwall/bigquerysql/blob/main/LICENSE.txt).
