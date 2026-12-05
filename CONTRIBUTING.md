# Contributing to bigquerysql

bigquerysql aims to accept exactly the SQL that BigQuery accepts, resolve it
the way BigQuery does, and reject the rest with BigQuery's error. Most changes
therefore port more of GoogleSQL or align the crate with observed BigQuery
behavior. Fidelity comes before feature count: SQL that BigQuery rejects must
be rejected, and valid GoogleSQL the crate cannot yet analyze must fail with
`Error::Unsupported` rather than with a guess.

## Evidence

A change in what the crate accepts or rejects needs evidence of what BigQuery
does. A BigQuery dry run, which is free, settles whether a statement is
accepted and which error it reports; an error with an `at [line:column]`
position comes from analysis, which this crate models. Include the query and
BigQuery's result or exact error message in the pull request, and the date you
observed it. Upstream GoogleSQL behavior is not evidence where BigQuery
differs.

Maintainers query BigQuery through `scripts/bq_oracle.py`, which caches every
reply. Either way, record each finding as an offline test: tests and CI run
without cloud credentials.

## Tests

- `tests/goldens.rs` holds one table of SQL inputs with the parse tree,
  resolved tree or rejection message each produces. Error messages observed
  from BigQuery are written there by hand; do not regenerate them.
- `tests/parse/`, `tests/analyze/` and `tests/graph/` hold focused tests, for
  example those that need a custom catalog or analysis options.
- `compliance/` replays GoogleSQL's own test corpora and pins every case's
  status. If your change alters one, regenerate the statuses with
  `cargo run -p bigquerysql-compliance -- --update` and commit the reviewed
  difference; see [compliance/README.md](compliance/README.md).
- `tests/stack.rs` checks that deeply nested input fails cleanly instead of
  overflowing the stack. Recursive parser and analyzer code needs a depth
  guard.

Name a test after the behavior it pins, and check that it fails when the
behavior changes.

## Verification

Install the [development prerequisites](README.md#development) and fetch the
pinned GoogleSQL corpus with `scripts/fetch-googlesql.sh`, then run:

```sh
scripts/gate.sh            # quick checks while iterating
scripts/gate.sh --commit   # everything CI checks; required before a pull request
```

[gate.sh](scripts/gate.sh) lists what each tier runs. State in the pull request
which tier you ran and whether it passed.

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
