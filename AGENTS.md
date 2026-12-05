# bigquerysql

Owns GoogleSQL parsing, resolution, types, coercion, and resolved AST validation.
Keep runtime dependencies empty and execution semantics out.

```sh
./check.sh
cargo run --example hello -- "SELECT 1 + 2 AS x"
cargo run -p smallquery-compliance
./fuzz.sh [seconds]
```

## Design

- Keep analysis clock-free; carry time and table-age inputs for engine evaluation.
- `Unsupported` means valid, unported GoogleSQL; `Parse` and `Lex` mean invalid input.
- Keep fixed keywords, DDL object types, system variables, and dialect policy in
  product modules.
- Sequence post-resolver checks in `post_resolver::validate`, gating rules skipped
  by each `Checking` kind. Positioned rules belong in `analyzer/`; measured
  unpositioned rules belong in product validation.
- After `evaluate_options`, use `pre_order.rs`'s `Nodes`. Walk separately only for
  ancestry, query-block scope, or another order, using `push_children_a_rule_reads`.
  Query rules must not read option or hint values.
- Evaluate options through `OptionEvaluator`; record builtin refusals in the
  registry's `constant_expression`.
- Collect deferred rejections without pre-empting resolver errors; test priority.
- Stored view/table-function creation defers some query rules. Analyze readers with
  `StoredBodies::AsRead`, calling `Catalog::read_stored_body` before product rules.
- Prune ordinary statements once after dispatch. Finalize DML separately;
  build column-access lists from the pruned target scan.
- Add rejections only when measured, decidable from available state, closed over
  their input domain, and ordered against interacting rules.
- Keep query-block ordering local; combine competing rules in one traversal.
  Implement multi-instance rules as tree passes.
- Put shared runtime encodings in `src/encoding/`, script validation in `src/script.rs`.
- Keep `src/column_schema.rs` the data-only stored column schema that the engine
  and gcp-api share.
- Borrow SQL, carry byte spans, and never invent positions for synthesized nodes.
- Define parse nodes with `node!` and list them in `ast/visit.rs`'s `declared`.
  Hand-write structs, dumps, and `nodes` entries only when the macro cannot express them.
- Match resolved enums exhaustively; share arm bodies, never variant lists.
- Keep builtin identity, signatures, rendering, dispatch, window support, and
  `SAFE.` policy in one exhaustive registry; resolve operators through it.
- Route undeclared parameters through shared coercion. Share named-argument
  binding, spans, and errors in `analyzer/functions/named.rs` across call kinds.

## Evidence and tests

- Differential/corpus tooling belongs in `smallquery-compliance`. Use root and
  compliance tooling: BigQuery dry runs for verdicts, `googlesql-frontend` for trees.
- Never require an upstream checkout for builds or tests.
- Record behavior in tests or compliance data, not prose; keep this crate's
  `debug_string` separate from upstream renderer tests.
- Keep trees and rejection wording in `tests/goldens.rs`'s single `CASES` snapshot.
  Hand-write live BigQuery strings; never update them with `cargo insta accept`.
  Use focused assertions when custom catalogs or options are needed.
- Sweep signatures using `scripts/sweep_functions.py`, then
  `cargo run --release -p smallquery-compliance --example port_answers` and
  `scripts/bq_oracle.py`, then `scripts/diff_signatures.py`.
- Express intent through names, types, assertions, and behavior tests. Allow brief
  public API contract comments; keep other Rust source comment-free.
- Perturb each new behavior pin to prove it fails. Keep parse modes as distinct
  start symbols and resolved validation exhaustive in `src/resolved/validate/`.
- Before enabling syntax, measure BigQuery and compare unrecorded variants with
  upstream; add parser coverage, resolved validation/output, and reviewed status.

## Parser safety

- Guard every recursive production by depth and byte budget. Depth decides
  acceptance; byte budgets only refuse unmeasured overruns.
- Measure at `opt-level = 0`; preserve deterministic nesting tests.
- Use iterative spines for unbounded AST/resolved chains, exhaustive spine
  classification, and byte scanning for indexed strings.
- Every parsing or analysis thread needs `REQUIRED_STACK_SIZE`.
- Fuzz with nightly and `cargo-fuzz`; gates omit it. Add parser/analyzer crashers
  to `fuzz/corpus/` under descriptive names.
