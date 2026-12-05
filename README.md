# bigquerysql

A dependency-free Rust port of the [GoogleSQL](https://github.com/google/googlesql)
front end, narrowed to BigQuery. It parses, name-resolves, and type-checks
BigQuery SQL into a resolved AST; it does not execute it. Valid but unsupported
GoogleSQL returns `Error::Unsupported`, distinct from invalid syntax.

## Usage

Use `parse`, `parse_expression`, or `parse_type` for syntax trees with source spans.
Use `analyze` or `analyze_with` to resolve names and types against a `Catalog`;
`AnalyzeOptions` configures parameters and analysis context. Inspect the result
through `Analysis::statement`. `parse_statements` and `analyze_statements` iterate over
multiple statements without executing them or applying their DDL.

```rust
use bigquerysql::{REQUIRED_STACK_SIZE, SimpleCatalog, analyze};

let worker = std::thread::Builder::new()
    .stack_size(REQUIRED_STACK_SIZE)
    .spawn(|| -> bigquerysql::Result<()> {
        let analysis = analyze("SELECT 1 + 2 AS answer", &SimpleCatalog::new())?;
        assert!(analysis.deprecation_warnings().is_empty());
        Ok(())
    })?;
worker.join().expect("analysis thread panicked")?;
# Ok::<(), Box<dyn std::error::Error>>(())
```

`cargo run --example hello -- "SELECT 1 + 2 AS x"` prints both trees.

Runtime evaluation uses caller-supplied callbacks for script expressions,
options, and table snapshots. The caller owns storage and clock-dependent checks.

## Stack requirements

Parsing and analysis require `REQUIRED_STACK_SIZE` (2 MiB) of available stack.
Recursion guards do not enlarge the stack; allow extra space for caller frames
and catalog callbacks that reenter analysis. Stack tests cover parser-produced
trees, not arbitrarily deep caller-built trees.

## Relation to GoogleSQL

The crate ports the GoogleSQL lexer, parser, resolver, and builtin signatures.
The typed Rust boundary keeps analysis in-process, without a C++ runtime or
protobuf serialization. Builds neither download nor link GoogleSQL.

There is no separate rewrite pass. Constructs that upstream rewrites need
explicit lowering by the consumer: for example, `PIVOT` and `UNPIVOT` retain
distinct resolved scan nodes.
[smallquery](https://github.com/fornwall/smallquery), an in-memory BigQuery
emulator, lowers the resolved AST to DataFusion for execution.

## Fidelity

BigQuery is the reference, and fidelity is checked three ways:

- [`bigquerysql-compliance`](https://github.com/fornwall/bigquerysql/tree/main/compliance)
  replays the parser and analyzer corpora that GoogleSQL ships with itself, at
  the commit
  [`googlesql.pin`](https://github.com/fornwall/bigquerysql/blob/main/googlesql.pin)
  names, and pins every case's status in `compliance/data/<tier>/cases.txt`.
- Live BigQuery replies, gathered through `scripts/bq_oracle.py`, are recorded
  in offline tests here and in smallquery's spectests. Tests and CI need no
  credentials.
- Optional resolved-tree comparisons run against
  [googlesql-frontend](https://github.com/fornwall/googlesql-frontend), built
  separately and placed on `PATH`.

```sh
scripts/fetch-googlesql.sh          # check out the pinned corpus under ~/.cache
cargo run -p bigquerysql-compliance # score both tiers against their statuses
```

## Repository layout

| Path | Contents |
| --- | --- |
| `src/` | The `bigquerysql` crate |
| `tests/` | Parser, analyzer, and graph tests; `goldens.rs` snapshots trees and rejection wording; `stack.rs` checks stack safety |
| `benches/` | Throughput benches, allocation pins (`allocs`, run by `cargo test`), and type sizes |
| `examples/` | `hello` prints trees; `stack_probe` measures stack use per phase |
| `compliance/` | The `bigquerysql-compliance` crate and its status files |
| `fuzz/` | `cargo-fuzz` targets and seed corpus, driven by `scripts/fuzz.sh` |
| `scripts/` | The local gate, the BigQuery oracle, signature sweeps, the corpus fetcher, and the benchmark harness |

## Development

Install Rust through rustup; `rust-toolchain.toml` pins the version. The local
gate also needs Python 3, and its commit tier needs `cargo-nextest`,
`cargo-deny`, `shellcheck`, `actionlint`, and the pinned corpus.

```sh
scripts/gate.sh            # clippy, rustfmt, Python suites
scripts/gate.sh --commit   # adds lints, rustdoc, tests, and compliance
```

See
[CONTRIBUTING.md](https://github.com/fornwall/bigquerysql/blob/main/CONTRIBUTING.md)
for sign-off requirements and
[AGENTS.md](https://github.com/fornwall/bigquerysql/blob/main/AGENTS.md) for
design, evidence, and validation rules.

## License

Apache-2.0; see
[LICENSE.txt](https://github.com/fornwall/bigquerysql/blob/main/LICENSE.txt).
