# Contributing to bigquerysql

bigquerysql aims to accept exactly the SQL that BigQuery accepts, resolve it
the way BigQuery does, and reject the rest with BigQuery's error. Most changes
therefore port more of GoogleSQL or align the crate with observed BigQuery
behavior. Fidelity comes before feature count: SQL that BigQuery rejects must
be rejected, and valid GoogleSQL the crate cannot yet analyze must fail with
`ErrorKind::Unsupported` rather than with a guess.

## Repository layout

| Path | Contents |
| --- | --- |
| `src/` | The `bigquerysql` library, described under [Source layout](#source-layout) |
| `tests/` | Parser and analyzer tests, described under [Tests](#tests) |
| `examples/` | `hello` prints trees, `referenced_columns` lists what a query reads and returns, `stack_probe` measures stack use |
| `benches/` | Throughput benchmarks, allocation counts (checked by `cargo test`) and type sizes |
| `compliance/` | The `bigquerysql-compliance` crate, which replays GoogleSQL's test corpora; see [compliance/README.md](compliance/README.md) |
| `fuzz/` | `cargo-fuzz` targets for the parser and analyzer, run by `scripts/fuzz.sh` |
| `scripts/` | The local check script, BigQuery query tooling, signature sweeps, the corpus fetcher and the benchmark harness |

## Source layout

| Path | Contents |
| --- | --- |
| `src/lexer/`, `src/parser/` | Tokens and the recursive-descent parser, following GoogleSQL's grammar and syntax errors |
| `src/ast/` | The syntax tree the parser builds |
| `src/analyzer/` | Name resolution, type checking and coercion, producing the resolved tree; `functions/builtins.rs` is the builtin function registry |
| `src/resolved/` | The resolved tree, its traversal, `debug_string` rendering and invariant checks |
| `src/types/` | The type system: types, type parameters, collations |
| `src/function.rs` | How the resolved tree names a called function, and the trait for user-defined functions |
| `src/bigquery/` | BigQuery's own rules on top of GoogleSQL, and the checks that run after resolution (`post_resolver/`) |
| `src/catalog.rs`, `src/catalog/` | The `Catalog` trait, the object traits and `SimpleCatalog` |
| `src/service.rs`, `src/script.rs` | Rules BigQuery applies around analysis when it runs requests and scripts |
| `src/encoding/` | BigQuery's text and binary encodings of values |
| `src/error.rs`, `src/options.rs`, `src/analysis.rs`, `src/lib.rs` | The public entry points and their inputs and outputs |

## Evidence

BigQuery itself is the reference, so a change in what the crate accepts or
rejects needs evidence of what BigQuery does. A dry run, which is free, settles
whether a statement is accepted and which error it reports; an error with an
`at [line:column]` position comes from analysis, which this crate models.
Include the query and BigQuery's result or exact error message in the pull
request, and the date you observed it. GoogleSQL's behavior is not evidence
where BigQuery differs.

A dry run does not show the resolved tree. Compare trees with those of
GoogleSQL's own analyzer, through
[googlesql-frontend](https://github.com/fornwall/googlesql-frontend). When one
built from the commit in `googlesql.pin` is on `PATH`, `scripts/gate.sh --commit`
runs the recorded comparisons too.

Maintainers query BigQuery through `scripts/bq_oracle.py`, which caches every
reply; its docstring explains its use. Either way, record each finding as an
offline test: tests and CI run without cloud credentials.

## Tests

- `tests/goldens.rs` holds one table of SQL inputs with the parse tree,
  resolved tree or rejection message each produces. Error messages observed
  from BigQuery are written there by hand; do not regenerate them.
- `tests/parse/`, `tests/analyze/` and `tests/graph/` hold focused tests. Their
  `.txt` files list statements, each with its error or a part of its tree, in the
  format `tests/support/cases.rs` describes; the `.rs` files hold tests that need
  a custom catalog, analysis options or a look at the tree's structure.
- `compliance/` replays GoogleSQL's own test corpora and pins every case's
  status. If your change alters one, regenerate the statuses with
  `cargo run -p bigquerysql-compliance -- --update` and commit the reviewed
  difference; see [compliance/README.md](compliance/README.md).
- `tests/stack.rs` checks that deeply nested input fails cleanly instead of
  overflowing the stack. Recursive parser and analyzer code needs a depth
  guard.

Name a test after the behavior it pins, and check that it fails when the
behavior changes. `cargo nextest run` runs every test; pass part of a test's
name to run a subset.

## Setup and verification

Install Rust with [rustup](https://rustup.rs); `rust-toolchain.toml` selects
the version. The checks also need Python 3, and the full set needs
`cargo-nextest`, `cargo-deny`, `shellcheck`, `actionlint` and the GoogleSQL
corpus:

```sh
scripts/fetch-googlesql.sh   # check out the pinned corpus under ~/.cache
scripts/gate.sh              # clippy, rustfmt and the Python tests, while iterating
scripts/gate.sh --commit     # everything CI checks; required before a pull request
```

[gate.sh](scripts/gate.sh) lists what each tier runs. State in the pull request
which tier you ran and whether it passed. Fuzzing, which the gates leave out,
needs nightly Rust and `cargo-fuzz`: `scripts/fuzz.sh [seconds]`.

## Design guidance

[AGENTS.md](AGENTS.md) collects the project's rules for design, testing,
BigQuery evidence and validation. It is written for AI coding agents, but its
rules apply to every change.

## Authorship and sign-off

AI-assisted contributions are welcome when the contributor understands and
accepts responsibility for the result. Disclose unknowns and assumptions;
credit tools with an `Assisted-by:` or `Co-Authored-By:` trailer.

Every commit must be authored and signed off by a human under the
[Developer Certificate of Origin 1.1](https://developercertificate.org).
`git commit -s` adds the configured identity:

```text
Signed-off-by: Jane Smith <jane.smith@example.com>
```

The sign-off certifies the right to submit the change under Apache-2.0 and
acknowledges that the contribution and sign-off are public and permanent.
CI requires the sign-off to match the author exactly.
