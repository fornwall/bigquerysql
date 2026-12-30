# bigquerysql-compliance

Scores the parser and analyzer against GoogleSQL corpora; reports track measured gaps.

## Evidence and status

- Keep status in `data/<tier>/cases.txt`, defined by `src/harness/status.rs`.
  Every status or reason change, including improvements, fails until `--update`
  is reviewed and committed.
- Passing rows have no reason; failing and ignored rows carry the actual reason.
  Preserve authoritative `divergence:` outcomes while valid and record the
  failure each explains; review its justification when the measurement changes.
  `nondeterministic:` and `declined:` are valid only on `ignored` rows of a tier
  that discards their verdict; the parser and analyzer measure every case.
- Score or consume every corpus chunk by name; unknown shapes fail parsing.
- `passing(override)` requires external evidence: a row of `data/parser/bigquery_verified.txt`,
  which only `scripts/verify_with_bigquery.py` writes, or a rule or feature of the analyzer tier.
  Ask BigQuery about every failing parser case.
- Notes citing `spectests` or a `<area>/<name>.yml` path mean smallquery's
  `crates/smallquery-spectests/testdata`.

## Tiers and reference tooling

- Compare parser output byte-for-byte, except inside `NODES_WITHOUT_CONTENT` of
  `src/parser/corpus.rs`, whose content bigquerysql does not keep. Parser `ignored` rows cover
  only absent recorded output; growth is a regression.
- Compare analyzer trees/errors byte-for-byte with `src/reference/`'s catalog, except for
  the `OMITTED_FIELDS` of `src/reference/dump.rs`, which only GoogleSQL's rewriters read, and
  the numbers that `renumbered` makes equal, which show how often GoogleSQL resolved a part.
  Explain a recording BigQuery contradicts by a rule in `src/analyzer/overrides.txt`
  with its dry-run or upstream evidence, or by a feature's errors in `src/features.txt`.
  Fixture gaps fail; syntax evidence is not resolved-tree evidence.
- Use only `src/reference/googlesql_frontend.rs` to call the reference from Rust.
  Differential cases predict verdicts and fail when stale. Put renderer assertions
  in `tests/trees.test`, BigQuery acceptance in `bigquerysql`.
- Give the evidence for every feature in `src/features.txt`; enable only confirmed
  features. Review the frontend on flips; preserve upstream analyzer-option validation.

## Library

- smallquery's engine tier (`crates/smallquery-compliance` there) depends on this
  crate by path for `corpus`, `feature`, and `harness`. Change that API together
  with its caller.
- A tier owns its ledger through a `status::Tier`; never resolve another crate's
  data relative to this crate's manifest.
