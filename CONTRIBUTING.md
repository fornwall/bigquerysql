# Contributing to bigquerysql

Read [AGENTS.md](AGENTS.md) for design, BigQuery evidence, and validation
requirements. Prefer fidelity to feature count: unsupported SQL must be
rejected, and new behavior requires BigQuery evidence.

## Verification

Install the [development prerequisites](README.md#development), fetch the
pinned corpus with `scripts/fetch-googlesql.sh`, then run:

```sh
scripts/gate.sh            # iteration tier
scripts/gate.sh --commit   # required before a pull request
```

[gate.sh](scripts/gate.sh) defines the tiers. Report the tier and exit status.
CI also runs the stack tests at `opt-level = 0` and in release; AGENTS.md lists
the commands.

Local gates and CI need no cloud credentials. Live BigQuery verification uses
the projects in [AGENTS.md](AGENTS.md); without access, include a reproducing
query and its observed BigQuery result or error.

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
