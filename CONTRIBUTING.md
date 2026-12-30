# Contributing to bigquerysql

bigquerysql aims to accept exactly the SQL that BigQuery accepts, resolve it
the way BigQuery does, and reject the rest with BigQuery's error. SQL that it
cannot analyze yet fails with `ErrorKind::Unsupported` rather than with a guess.

[AGENTS.md](AGENTS.md) has the rules for design, tests, evidence and validation.
It is written for AI coding agents, but its rules apply to every change.

## Layout

| Path | Contents |
| --- | --- |
| `src/lexer/`, `src/parser/` | Tokens and the recursive-descent parser, following GoogleSQL's grammar and syntax errors |
| `src/ast/` | The syntax tree the parser builds |
| `src/analyzer/` | Name resolution, type checking and coercion, producing the resolved tree; `functions/builtins.rs` is the registry of builtin functions |
| `src/resolved/` | The resolved tree, its traversal, `debug_string` rendering and invariant checks |
| `src/types/` | Types, type parameters and collations |
| `src/bigquery/` | BigQuery's own rules on top of GoogleSQL, and the checks that run after resolution (`post_resolver/`) |
| `src/catalog.rs`, `src/catalog/` | The `Catalog` trait, the objects of a catalog and `SimpleCatalog` |
| `src/service.rs`, `src/script.rs` | Rules BigQuery applies around analysis when it runs requests and scripts |
| `src/encoding/` | BigQuery's text and binary encodings of values |
| `tests/` | Tests by topic, most of them statements with their error or tree in `.txt` files, in the format `tests/support/cases.rs` describes |
| `compliance/` | The crate that replays GoogleSQL's test corpora and pins every case's status; see [its README](compliance/README.md) |
| `benches/`, `fuzz/`, `scripts/` | Benchmarks, `cargo-fuzz` targets, and tools, each described in its header |

## Evidence

A change in what the crate accepts or rejects needs evidence of what BigQuery
does; GoogleSQL's behavior is none where BigQuery differs. A dry run, which is
free, settles whether a statement is accepted and with which error it is refused.
Put the query, BigQuery's exact answer and the date in the pull request, and
record the finding as an offline test. Maintainers ask through
`scripts/bq_oracle.py`, which caches every reply.

A dry run does not show the resolved tree. Compare trees with those of
GoogleSQL's own analyzer, through
[googlesql-frontend](https://github.com/fornwall/googlesql-frontend).

## Setup and verification

Install Rust with [rustup](https://rustup.rs). The checks also need Python 3, and
the full set needs `cargo-nextest`, `cargo-deny`, `shellcheck`, `actionlint` and
the GoogleSQL corpus:

```sh
scripts/fetch-googlesql.sh   # check out the pinned corpus under ~/.cache
scripts/gate.sh              # clippy, rustfmt and the Python tests, while iterating
scripts/gate.sh --commit     # everything CI checks; required before a pull request
```

State in the pull request which tier you ran and whether it passed.

## Authorship and sign-off

AI-assisted contributions are welcome when the contributor understands and
accepts responsibility for the result. Disclose unknowns and assumptions;
credit tools with an `Assisted-by:` or `Co-Authored-By:` trailer.

Every commit must be authored and signed off by a human under the
[Developer Certificate of Origin 1.1](https://developercertificate.org).
`git commit -s` adds the line, which CI requires to match the author exactly:

```text
Signed-off-by: Jane Smith <jane.smith@example.com>
```

It certifies the right to submit the change under Apache-2.0, and that the
contribution and the sign-off are public and permanent.
