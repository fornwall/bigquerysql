# bigquerysql

A Rust library that parses and analyzes BigQuery SQL. It turns SQL text into a
syntax tree, then resolves every name against a catalog you provide and
type-checks the statement. The result is either a typed, name-resolved tree
or the error BigQuery would report, with BigQuery's message and position. It
has no dependencies and executes nothing.

The crate is a Rust port of the front end of
[GoogleSQL](https://github.com/google/googlesql), the SQL dialect BigQuery
uses, narrowed to what BigQuery accepts.

## Who it is for

- Tools that check SQL before it reaches BigQuery, offline and without
  credentials: editors, linters, CI checks.
- Static analysis: which tables and columns a query reads, what its result
  columns and types are, what types its query parameters need.
- Query engines, emulators and transpilers that want BigQuery's semantics
  without writing a front end: they lower the resolved tree to their own plan.

It is not a query engine, a BigQuery client, a formatter or a parser for other
SQL dialects. It is not affiliated with Google.

## Status

Experimental. The crate is not published on crates.io (its version is
`0.0.0`), and its API changes without notice. Depend on it through git, and
pin a revision:

```toml
[dependencies]
bigquerysql = { git = "https://github.com/fornwall/bigquerysql", rev = "<commit>" }
```

The minimum supported Rust version is the `rust-version` in `Cargo.toml`.

## Quick start

Build a catalog with a table, analyze a query against it, and inspect the
result:

```rust
use bigquerysql::resolved::Statement;
use bigquerysql::resolved::visit::Visitable as _;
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
let Statement::Query(query) = analysis.statement() else {
    unreachable!("a SELECT is a query statement");
};
let columns: Vec<String> = query
    .output_columns
    .iter()
    .map(|output| format!("{} {}", output.name, output.column.ty))
    .collect();
assert_eq!(columns, ["customer STRING", "total NUMERIC"]);

// The tables the query reads, found by walking the resolved tree.
let tables: Vec<&str> = analysis
    .statement()
    .descendants()
    .filter_map(|node| node.base_table())
    .map(|scan| scan.table.name())
    .collect();
assert_eq!(tables, ["orders"]);

// Rejections carry BigQuery's message and position.
let error = analyze("SELECT total FROM orders", &catalog).unwrap_err();
assert_eq!(error.bigquery_string(), "Unrecognized name: total at [1:8]");
# Ok::<(), bigquerysql::Error>(())
```

The examples go further:

```sh
cargo run --example hello -- "SELECT 1 + 2 AS x"   # print the parse and resolved trees
cargo run --example referenced_columns              # list the columns a query reads
```

## Concepts

**Parsing** turns SQL text into a syntax tree in the [`ast`] module. [`parse`]
reads one statement, [`parse_statements`] a sequence of them, and
[`parse_expression`], [`parse_type`] and [`parse_script`] read an expression, a
type or a multi-statement script. Parsing needs no catalog. Every node records
the byte span of the text it came from.

**Analysis** resolves a statement against a catalog: it binds table, column
and function names, infers and checks types, applies implicit coercions, and
enforces BigQuery's rules. [`analyze`] parses and analyzes one statement,
[`analyze_with`] does the same with [`AnalyzeOptions`], and [`analyze_parsed`]
analyzes a statement already parsed. [`analyze_statements`] analyzes a
sequence of statements independently: a `CREATE TABLE` earlier in the
sequence does not make its table visible to later statements.

**The catalog** is how analysis finds the objects a statement names. The
[`Catalog`] trait looks up tables, views, functions, table-valued functions,
procedures, models, connections, types, constants and property graphs by the
path written in the SQL. [`SimpleCatalog`] is an in-memory implementation for
tests and small tools; implement [`Catalog`] to analyze against your own
metadata. The [`catalog`] module holds the trait and the object traits it
returns.

**Options** in [`AnalyzeOptions`] declare query parameters (named,
positional, or undeclared with their types inferred), the default time zone,
and how statements in scripts and sessions are treated.

**The result** of analysis is an [`Analysis`]. Its `statement()` is the root
of the resolved tree in the [`resolved`] module: a [`resolved::Statement`]
whose queries are trees of relational scans (`TableScan`, `FilterScan`,
`AggregateScan`, ...) computing typed expressions over numbered columns. Node
and field names follow GoogleSQL's resolved AST. [`resolved::visit`] walks a
tree, [`debug_string`] prints one, and [`resolved::validate`] checks a tree's
invariants. An [`Analysis`] also carries deprecation warnings and the inferred
types of undeclared parameters.

**Errors** are one [`Error`] type whose variant says what went wrong:

- [`Error::Lex`] and [`Error::Parse`]: the input is not valid SQL.
- [`Error::Analysis`]: the SQL is well-formed but does not resolve, does not
  type-check or breaks a BigQuery rule. Its [`AnalysisKind`] classifies the
  problem, and the message follows BigQuery's wording.
- [`Error::Unsupported`]: valid GoogleSQL that this crate does not support
  yet. It is not a verdict on the input.

Errors with a source location carry a byte span and a line and column.
[`bigquery_string`] renders an error as BigQuery does (`... at [1:8]`), and
[`caret_string`] adds the source line with a caret under the position.

The [`types`] module holds the type system, [`column_schema`] a stored table
schema, [`encoding`] BigQuery's text formats for values, and [`service`] the
rules BigQuery applies around analysis when it runs requests, for emulators.

## Stack size

The parser and analyzer are recursive, so deeply nested SQL needs deep stacks.
They measure their own stack use and reject SQL nested too deeply with an
error instead of overflowing, but that guard assumes the calling thread has at
least [`REQUIRED_STACK_SIZE`] (2 MiB) of stack left. The main thread on Linux
and macOS has 8 MiB, which is enough. Elsewhere, for example on Windows, in a
thread pool, or in an async runtime's worker threads, run parsing and analysis
on a thread you create with room for them and for your own code:

```rust
use bigquerysql::{REQUIRED_STACK_SIZE, SimpleCatalog, analyze};

let worker = std::thread::Builder::new()
    .stack_size(REQUIRED_STACK_SIZE + 512 * 1024)
    .spawn(|| analyze("SELECT 1 + 2 AS three", &SimpleCatalog::new()).map(|_| ()))?;
worker.join().expect("analysis panicked")?;
# Ok::<(), Box<dyn std::error::Error>>(())
```

Catalog implementations that themselves analyze SQL, for example to read a
view's stored query, run on the same thread and need their own room.

## Relation to GoogleSQL

The crate ports GoogleSQL's lexer, parser, analyzer and builtin function
signatures to Rust. It neither downloads nor links GoogleSQL: no C++
toolchain, protocol buffers or network access is involved in building it.
The syntax and resolved trees keep GoogleSQL's node names and structure, so
GoogleSQL's documentation of its resolved AST largely applies.

It differs from GoogleSQL where BigQuery does:

- Language features BigQuery does not enable are rejected, with BigQuery's
  error where it has been measured.
- Error messages follow BigQuery's wording and positions.
- BigQuery-specific rules, such as option validation and restrictions on DDL,
  are enforced during analysis.

GoogleSQL can rewrite some constructs into simpler ones after analysis; this
crate does not. `PIVOT`, `UNPIVOT` and similar constructs stay as their own
resolved nodes for the consumer to lower.

## How fidelity is checked

BigQuery itself is the reference. Three kinds of evidence back the crate's
behavior:

- **GoogleSQL's test corpora.** The `bigquerysql-compliance` crate in
  `compliance/` replays the thousands of parser and analyzer cases that
  GoogleSQL ships, at the commit `googlesql.pin` names, and pins the outcome
  of every case. Where BigQuery answers differently from GoogleSQL's
  recording, BigQuery's answer is the expectation. See
  [compliance/README.md](https://github.com/fornwall/bigquerysql/blob/main/compliance/README.md).
- **Live BigQuery.** Accept and reject verdicts and error messages are checked
  against BigQuery with dry runs, and the observations are recorded as
  offline tests. Tests and CI need no credentials.
- **The reference implementation.** Resolved trees can be compared with those
  GoogleSQL's own analyzer produces, through
  [googlesql-frontend](https://github.com/fornwall/googlesql-frontend).

## Known limitations

- Some valid GoogleSQL is not supported yet and returns [`Error::Unsupported`].
  The status files in `compliance/data/` list every corpus case that fails and
  why.
- Analysis does not evaluate anything that needs data, storage or a clock,
  such as time travel timestamps, table snapshots or option values computed at
  run time. The catalog supplies those through optional hooks; without them,
  the checks that depend on them are skipped.
- Each statement is analyzed on its own: a `CREATE` earlier in a script does
  not make its object visible to later statements unless the catalog provides
  it.
- The resolved tree is not rewritten or optimized; see above.

## Repository layout

| Path | Contents |
| --- | --- |
| `src/` | The `bigquerysql` library |
| `tests/` | Parser and analyzer tests; `goldens.rs` pins trees and error messages, `stack.rs` deep nesting |
| `examples/` | `hello` prints trees, `referenced_columns` walks a resolved tree, `stack_probe` measures stack use |
| `benches/` | Throughput benchmarks, allocation counts (checked by `cargo test`) and type sizes |
| `compliance/` | The `bigquerysql-compliance` crate, which replays GoogleSQL's test corpora |
| `fuzz/` | `cargo-fuzz` targets for the parser and analyzer, run by `scripts/fuzz.sh` |
| `scripts/` | The local check script, BigQuery query tooling, signature sweeps, the corpus fetcher and benchmark harness |

## Development

Install Rust with [rustup](https://rustup.rs); `rust-toolchain.toml` selects
the version. The checks also need Python 3, and the full set needs
`cargo-nextest`, `cargo-deny`, `shellcheck`, `actionlint` and the GoogleSQL
corpus:

```sh
scripts/fetch-googlesql.sh   # check out the pinned corpus under ~/.cache
scripts/gate.sh              # clippy, rustfmt and the script tests
scripts/gate.sh --commit     # everything CI checks
```

[CONTRIBUTING.md](https://github.com/fornwall/bigquerysql/blob/main/CONTRIBUTING.md)
describes what a change needs and the sign-off it requires.
[AGENTS.md](https://github.com/fornwall/bigquerysql/blob/main/AGENTS.md) holds
the detailed design and testing rules, written for AI coding agents and
followed by everyone.

## License

Apache-2.0; see
[LICENSE.txt](https://github.com/fornwall/bigquerysql/blob/main/LICENSE.txt).

[`ast`]: src/ast/mod.rs
[`parse`]: src/parser/mod.rs
[`parse_statements`]: src/parser/next.rs
[`parse_expression`]: src/parser/mod.rs
[`parse_type`]: src/parser/mod.rs
[`parse_script`]: src/parser/mod.rs
[`analyze`]: src/lib.rs
[`analyze_with`]: src/lib.rs
[`analyze_parsed`]: src/lib.rs
[`analyze_statements`]: src/lib.rs
[`AnalyzeOptions`]: src/options.rs
[`Catalog`]: src/catalog.rs
[`SimpleCatalog`]: src/catalog.rs
[`catalog`]: src/catalog.rs
[`Analysis`]: src/analysis.rs
[`resolved`]: src/resolved/mod.rs
[`resolved::Statement`]: src/resolved/mod.rs
[`resolved::visit`]: src/resolved/visit.rs
[`debug_string`]: src/resolved/dump/mod.rs
[`resolved::validate`]: src/resolved/validate/mod.rs
[`Error`]: src/error.rs
[`Error::Lex`]: src/error.rs
[`Error::Parse`]: src/error.rs
[`Error::Analysis`]: src/error.rs
[`Error::Unsupported`]: src/error.rs
[`AnalysisKind`]: src/error.rs
[`bigquery_string`]: src/error.rs
[`caret_string`]: src/error.rs
[`types`]: src/types/mod.rs
[`column_schema`]: src/column_schema.rs
[`encoding`]: src/encoding/mod.rs
[`service`]: src/service.rs
[`REQUIRED_STACK_SIZE`]: src/stack.rs
