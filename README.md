# bigquerysql

[![crates.io](https://img.shields.io/crates/v/bigquerysql)](https://crates.io/crates/bigquerysql)
[![docs.rs](https://img.shields.io/docsrs/bigquerysql)](https://docs.rs/bigquerysql)

A Rust library that parses and analyzes BigQuery SQL. It turns SQL text into a
syntax tree, then resolves every name against a catalog you provide and
type-checks the statement. The result is either a typed, name-resolved tree
or the error BigQuery would report, down to its message and position. It has
no dependencies and executes nothing.

The crate is a Rust port of the front end of
[GoogleSQL](https://github.com/google/googlesql), the SQL dialect BigQuery
uses, narrowed to what BigQuery accepts. It is not affiliated with Google.

## Who it is for

- Tools that check SQL before it reaches BigQuery, offline and without
  credentials: editors, linters, CI checks.
- Static analysis: which tables and columns a query reads, what its result
  columns and types are, what types its query parameters need.
- Query engines, emulators and transpilers that want BigQuery's semantics
  without writing a front end: they lower the resolved tree to their own plan.

It is not a query engine, a BigQuery client, a formatter or a parser for other
SQL dialects.

## Status

Experimental: the API may change in any release.

The crate is published on [crates.io](https://crates.io/crates/bigquerysql),
and its API documentation is on [docs.rs](https://docs.rs/bigquerysql):

```sh
cargo add bigquerysql
```

The minimum supported Rust version is the `rust-version` in `Cargo.toml`.

## Quick start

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
let tables: Vec<&str> = analysis.table_scans().map(|scan| scan.table.name()).collect();
assert_eq!(tables, ["orders"]);

// Errors carry BigQuery's message and position.
let error = analyze("SELECT total FROM orders", &catalog).unwrap_err();
assert_eq!(error.to_string(), "Unrecognized name: total at [1:8]");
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

**The result** of analysis is an [`Analysis`]. It answers the common
questions directly: `output_columns()` lists a query's result columns and
their types, and `table_scans()` the tables a statement reads or writes. Its
`statement()` is the root of the resolved tree in the [`resolved`] module: a
[`resolved::Statement`] whose queries are trees of relational scans
(`TableScan`, `FilterScan`, `AggregateScan`, ...) computing typed expressions
over numbered columns. Node and field names follow GoogleSQL's resolved AST.
[`resolved::visit`] walks a tree, [`debug_string`] prints one, and
[`resolved::validate`] checks a tree's invariants. An [`Analysis`] also
carries deprecation warnings and the inferred types of undeclared parameters.

**Errors** are one [`Error`] type whose [`ErrorKind`] says what went wrong:

- [`ErrorKind::Lex`] and [`ErrorKind::Parse`]: the input is not valid SQL.
- [`ErrorKind::Analysis`]: the SQL is well-formed but does not resolve, does
  not type-check or breaks a BigQuery rule. Its [`AnalysisKind`] classifies
  the problem.
- [`ErrorKind::Unsupported`]: valid GoogleSQL that this crate does not support
  yet. It is not a verdict on the input.

An error's message follows BigQuery's wording, and an error with a source
location carries a byte span and a line and column. Displaying an error
renders it as BigQuery does (`... at [1:8]`), and [`caret_string`] adds the
source line with a caret under the position.

**Types** live in the [`types`] module: the resolved type of a value, the
length, precision and scale parameters written with it, and its collation.

**Beyond analysis**, three modules serve programs that also run SQL, such as
an emulator; parsing and analyzing SQL needs none of them. [`service`] holds
the rules BigQuery applies around analysis when it runs a request, with the
messages it returns, [`encoding`] BigQuery's text and binary encodings of
values, and [`column_schema`] a table's stored schema. [`dialect`] states how
BigQuery narrows GoogleSQL, for tools that compare this crate with
GoogleSQL's own test corpora.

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

- Some valid GoogleSQL is not supported yet and fails with
  [`ErrorKind::Unsupported`].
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

## Contributing

[CONTRIBUTING.md](https://github.com/fornwall/bigquerysql/blob/main/CONTRIBUTING.md)
describes the repository layout, how to run the checks and what a change
needs.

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
[`ErrorKind`]: src/error.rs
[`ErrorKind::Lex`]: src/error.rs
[`ErrorKind::Parse`]: src/error.rs
[`ErrorKind::Analysis`]: src/error.rs
[`ErrorKind::Unsupported`]: src/error.rs
[`AnalysisKind`]: src/error.rs
[`caret_string`]: src/error.rs
[`types`]: src/types/mod.rs
[`column_schema`]: src/column_schema.rs
[`encoding`]: src/encoding/mod.rs
[`service`]: src/service.rs
[`REQUIRED_STACK_SIZE`]: src/stack.rs
