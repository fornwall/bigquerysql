# smallquery-compliance

Scores parser, analyzer, and engine against GoogleSQL corpora; reports track measured gaps.

## Evidence and status

- Keep status in `data/<tier>/cases.txt`, defined by `src/harness/status.rs`.
  Every status or reason change, including improvements, fails until `--update`
  is reviewed and committed.
- Passing rows have no reason; failing and ignored rows carry the actual reason.
  Preserve authoritative `nondeterministic:`, `declined:`, and `divergence:`
  outcomes while valid; the first two are valid only on `ignored` engine rows,
  whose verdict the tier discards. Record the failure a divergence explains;
  review its justification when the measurement changes.
- Score or consume every corpus chunk by name; unknown shapes fail parsing.
- `passing(override)` requires external evidence. Keep tier evidence separate;
  only ledger scripts write it. Reject stale, unused, moved or unsupported rows.

## Tiers and reference tooling

- Compare parser output byte-for-byte; substitute only evidence from BigQuery,
  upstream tooling, or sibling corpora. `OUT_OF_REACH` covers only unrepresentable
  Rust inputs or absent recorded output; growth is a regression.
- Compare analyzer trees/errors byte-for-byte with `src/reference/`'s catalog.
  Overrides require verified BigQuery rejections. Fixture gaps fail; syntax
  evidence is not resolved-tree evidence.
- Fork template database state per engine case.
- Use only `src/reference/googlesql_frontend.rs` to call the reference from Rust.
  Differential cases predict verdicts and fail when stale. Put renderer assertions
  in `tests/reference_dump/`, BigQuery acceptance in `bigquerysql`.
- Require evidence for every `src/feature.rs` verdict; enable only confirmed
  features. Review the frontend on flips; preserve upstream analyzer-option validation.

## Scoring and fidelity

- Classify frontend rejections by typed errors, distinguishing BigQuery rejection
  from missing support. Keep unmatched messages visible; fail unused non-defensive prefixes.
- Gate on required/forbidden language features. Ignore unreadable or deliberately
  declined cases; executable gaps fail. BigQuery-rejected features are not work.
- Score correct rows; compare unordered output as multisets. Preserve the
  rejection-ratio warning, header types, time zones, and per-table failures.
- Reject subquery shapes where DataFusion can silently change three-valued logic.
- `unsupported: SAFE.<name>` is engine work; invalid SAFE names are frontend work.
- Fixtures may model internal types without exposing SQL names. Ignore
  unrepresentable parser shapes; add parser coverage before accepting new ones.
