# bigquerysql

A dependency-free Rust port of the GoogleSQL front end, adapted to BigQuery:
parsing, resolution, types, coercion, and resolved AST validation. Prioritize
fidelity, then analysis throughput, binary size, and memory use. Keep runtime
dependencies empty and execution semantics out.

smallquery, the in-memory BigQuery emulator, depends on the root crate and on
`compliance/` by path; change a public API together with its callers there.
Read [compliance/AGENTS.md](compliance/AGENTS.md) before editing `compliance/`.

```sh
scripts/gate.sh [--commit]
cargo run --example hello -- "SELECT 1 + 2 AS x"
scripts/fetch-googlesql.sh && cargo run -p bigquerysql-compliance
scripts/fuzz.sh [seconds]
```

## Implementation

- Verify BigQuery support before enabling features; reject unsupported behavior
  and prefer explicit, conservative rejection when uncertain. Follow documented,
  observed BigQuery over upstream GoogleSQL. For unspecified or variable behavior,
  choose simple, deterministic behavior and document differences.
- Remove a feature that GoogleSQL has and BigQuery lacks, public API included; do not
  keep it for completeness. Its syntax gets BigQuery's error, pinned in `tests/`.
- `Unsupported` means valid GoogleSQL not implemented yet; `Parse` and `Lex` mean
  invalid input.
- Use BigQuery's exact error text. Give it up only where it has little value to a user and a
  measured high cost, in a commit of its own that says so; what is accepted or rejected, and at
  which position, always follows BigQuery.
- Refuse with `reject!(span, "...")`, or make the error with `invalid!`; give another
  `AnalysisKind` only to an error that a program acts on.
- Mark intentional shortcuts `SHORTCUT` with the required replacement; link
  upstream workarounds to a repository issue. Remove obsolete APIs and aliases.
- A shortcut is resolved once its required replacement is in place, validated and reviewed,
  and the marker is gone; fixing a subcase or moving it does not count. Verify outdated
  claims before changing code.
- Clean up and simplify what you find, even if unrelated to the task at hand.
- Express intent through names, types, assertions, and behavior tests; comments explain
  non-obvious rationale. Every public item has a brief contract doc without internal
  vocabulary, for readers who know BigQuery but not this repository; only fields and variants
  of parse and resolved nodes that are named after GoogleSQL may go without. Put module
  overviews in `//!`, not on `mod` lines.
- Keep each `AGENTS.md` under 200 lines and limited to durable guidance, not
  history or facts already visible in code/tests.

## Design

- Keep analysis clock-free; carry time and table-age inputs for engine evaluation.
- Keep fixed keywords, DDL object types, system variables, and dialect policy in
  `src/bigquery/`.
- Sequence post-resolver checks in `post_resolver::validate`, gating the rules on a body
  that BigQuery checks only where it is read or called. Positioned rules belong in `analyzer/`; measured
  unpositioned rules belong in `src/bigquery/post_resolver/`.
- After `evaluate_options`, rules walk with `nodes_except_options` or
  `nodes_through_called_bodies` of `src/bigquery/post_resolver/walk.rs`. Walk separately
  only for ancestry, query-block scope, or another order, using
  `push_children_except_options`. Query rules must not read option or hint values.
- Evaluate options through `ConstantEvaluator`; record builtin refusals in the
  registry's `constant_expression`.
- Collect deferred rejections without pre-empting resolver errors; test priority.
- Stored view/table-function creation defers some query rules. Analyze readers with
  `is_stored_definition` set, calling `Catalog::read_stored_body` before the rules in `src/bigquery/`.
- Prune a statement once, after dispatch.
- Add rejections only when measured, decidable from available state, closed over
  their input domain, and ordered against interacting rules.
- Keep query-block ordering local; combine competing rules in one traversal.
  Implement multi-instance rules as tree passes.
- Put shared runtime encodings in `src/encoding/`, script validation in `src/script.rs`.
- Keep `src/column_schema.rs` the data-only stored column schema that smallquery's
  engine and API crates share.
- Borrow SQL, carry byte spans, and never invent positions for synthesized nodes.
- Take maps and sets from `src/hash.rs` and sort through `src/stable_sort.rs`, which compile their
  algorithm once for all types; the standard library's maps, sets and sorts cost 2 to 8 KB for each.
  Scan a list that a statement cannot make long.
- Define parse nodes with `node!`, which derives their children and dump line from their
  fields, and list them in `ast/visit.rs`'s `nodes!`. Never hand-write a node or its dump.
- Define resolved tree types with `tree_types!`, marking the columns a node reads `as read`,
  and list them in `resolved/visit.rs` as a node or a part of its holder. List other field
  types in `resolved/dump.rs`, which derives the debug string.
- Match resolved enums exhaustively; share arm bodies, never variant lists.
- Give an enum with the same variants in the parse tree and the resolved tree one definition,
  in `src/ast/`.
- Keep builtin identity, signatures, rendering, dispatch, window support, and
  `SAFE.` policy in one exhaustive registry; resolve operators through it.
- Route undeclared parameters through shared coercion. Share named-argument
  binding, spans, and errors in `analyzer/functions/named.rs` across call kinds.

## Tests

- Pin analysis behavior here: parse and resolved trees, acceptance, and rejection
  wording. Behavior visible only on execution belongs in smallquery's spectests.
  Name tests after behavior and distinguish measurements from assumptions.
- Record a statement with its error or tree in the topic's `tests/<suite>/<topic>.txt`, in the
  format `tests/support/cases.rs` describes. `UPDATE_TREES=1 cargo nextest run case_files`
  rewrites whole trees; errors are BigQuery's words and are written by hand. Use Rust tests for
  custom catalogs, options and tree structure.
- Do not pin the same path twice: cut a unit test whose behavior a statement or the corpus shows.
- Record behavior in tests or `compliance/data`, not prose; keep this crate's `debug_string`
  separate from upstream renderer tests. Perturb each new pin to prove it fails.
- Keep parse modes as distinct start symbols and resolved validation exhaustive in
  `src/resolved/validate/`.
- Before enabling syntax, measure BigQuery and compare unrecorded variants with
  upstream; add parser coverage, resolved validation/output, and reviewed
  `compliance/data/<tier>/cases.txt` statuses.
- Never require an upstream checkout to build or test the root crate. Corpus and
  differential tooling belongs in `bigquerysql-compliance`.
- Sweep signatures with the `sweep_functions` and `analyze_lines` examples of
  `bigquerysql-compliance`, `scripts/bq_oracle.py` and `scripts/diff_signatures.py`.

## BigQuery evidence

- Use `scripts/bq_oracle.py`, never `bq`: `bigquerytest-503519` by default,
  `smallquery-billing` for DML and cross-project questions. smallquery's
  spectests also use `smallquery-{primary,secondary}-{free,ondemand}`.
- Verify documented guarantees and unclear semantics live; investigate
  disagreements without treating incidental behavior as a guarantee. Use dry runs
  unless measuring values. Positioned errors (`at [L:C]`) are analysis evidence;
  measure unpositioned errors before assigning them to the resolver.
- BigQuery dry runs settle verdicts, not trees; compare resolved trees with
  `googlesql-frontend` on `PATH`.
- Account, billing, quota, permission, and availability failures are not semantic
  evidence. The default project cannot establish DML semantics.
- Create fixtures only in `sq_scratch` or a run-created `sq_run_*` dataset in the
  six projects above, the oracle's `WRITE_PROJECTS`. Delete only datasets the run
  created, in their owning project.
- The oracle has BigQuery refuse a query that would bill more than 1 GiB. Raise
  `--max-bytes-billed` only for a measurement that needs it, and say so.
- Reuse cached oracle replies; smallquery shares the cache at
  `~/.cache/smallquery-bq-oracle/replies.jsonl`. Re-executing a cached state
  change requires `--refresh` or a fresh name; a cache hit does not replay it.
- Record live findings in offline tests; CI has no credentials.

## Parser safety

- Guard every recursive production by depth and byte budget. Depth decides
  acceptance; byte budgets only refuse unmeasured overruns.
- A production that fails calls a `Parser::fail` method and returns a stand-in node, so code after
  a possible failure may not rely on what earlier tokens promised. A loop goes on only after it
  has consumed a token; `tests/parse/termination.rs` checks that.
- Every parsing or analysis thread needs `REQUIRED_STACK_SIZE`.
- Hold the child of an unbounded AST or resolved chain in a `Spine`, name it in the node's
  `SpineNode` implementation, and use byte scanning for indexed strings.
- Measure at `opt-level = 0`; preserve deterministic nesting tests. The dev
  profile builds this crate at `opt-level = 1`; `scripts/gate.sh --commit` runs
  the unoptimized and release stack checks CI runs.
- Fuzz with nightly `cargo-fuzz` through `scripts/fuzz.sh`; gates omit it. Add
  parser/analyzer crashers to `fuzz/corpus/` under descriptive names.

## Validation

- Run `scripts/gate.sh` during iteration and `scripts/gate.sh --commit` for the full local
  gates, which need the corpus of `scripts/fetch-googlesql.sh`. Report the tier and the table of
  exit statuses it prints; `target/gate/log/` holds each stage's output.
- Never run `cargo check`; clippy compiles the code. Do not add `RUSTDOCFLAGS`.
- Regenerate `compliance/data` with `cargo run -p bigquerysql-compliance -- --update`
  in the dev profile, never `--release`.
- `benches/allocs.rs` runs under `cargo test` and pins allocation counts.
  Benchmark only through `scripts/linux-benchmark-{setup,run,teardown}.sh`. Use
  `linux-benchmark-ab.py` with an A/A arm, reject migrated runs, and read results
  through `linux-benchmark-report.py`. Profile with `cargo bench-prof`.
- Use background-command completion as the signal, not sleep loops or another
  agent's output files.
- Remove agent worktrees when finished. Remove `target/` when no build is active;
  otherwise use `cargo sweep` for stale artifacts.
