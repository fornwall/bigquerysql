#!/usr/bin/env python3
"""Record reference parser trees in `upstream_trees.txt`.

The exported cases are accepted by BigQuery, but neither their upstream
recording nor `expectations::SiblingRecordings` supplies an applicable tree.
Dry runs establish acceptance without returning a tree. Until this script
records one, those cases fail with `TODO(tree unasked):`.

    rm crates/smallquery-compliance/data/parser/upstream_trees.txt   # re-record it whole
    PARSER_GOLDEN_TREE_SQL=/tmp/unasked.tsv cargo run -p smallquery-compliance
    python3 crates/smallquery-compliance/scripts/ask_googlesql_frontend.py /tmp/unasked.tsv

By default, this replaces the ledger. Remove the existing ledger before
exporting to include every eligible case; the export otherwise includes only
cases still marked `TODO(tree unasked):`. `--merge` retains other rows, but
requires the committed request header to match the current configuration.

Writes are atomic and reject empty exports, incomplete or malformed answers,
duplicate or unknown answered cases, and unsettled committed rows. Reference-tool
rejections are logged and omitted; rejection of an existing ledger row stops
the write. These inputs were accepted by the live service, so rejections need
investigation rather than replacement expectations.

`cargo run --example upstream_diff -- --answer=<export>` asks the questions
through `src/reference/googlesql_frontend.rs`'s `Client`; this script only
merges the answers into the ledger and writes it.

The request uses BigQuery's language configuration rather than the tool's
defaults. `parse.request.options` carries a `LanguageOptionsProto`, described
by `cargo run --example upstream_diff -- --print-request`:
`enabledLanguageFeatures` from `upstream_feature_spec`, `reservedKeywords` from
`reserves_keyword` (an exact per-keyword set that only ever adds), and
`supportedGenericEntityTypes` with its sibling from
`product::GENERIC_{SUB_,}ENTITY_TYPES`, without which `CREATE RESERVATION` is
`RESERVATION is not a supported object type`.

The configuration is recorded in a `# googlesql-frontend request:` header and
checked by `tests/status.rs::the_tree_ledger_is_evidence`.

`macro_expansion_mode` is not a field of `LanguageOptionsProto` at all, so
googlesql-frontend always parses under the default `MacroExpansionMode::kNone`,
which is what `run_parser_test` records the corpus under. A case recorded under
another macro mode is withheld from the export and marked
`ACCEPTS(googlesql-frontend cannot be asked):`;
`OverrideReason::googlesql_frontend_can_be_asked` defines this restriction.

Evidence collection remains separate from build and test commands so they
cannot silently regenerate their own expectations.
"""

import argparse
import os
import signal
import subprocess
import sys

import verify_with_bigquery as parser_verifier

HERE = os.path.dirname(os.path.abspath(__file__))
LEDGER = os.path.join(HERE, os.pardir, "data", "parser", "upstream_trees.txt")
# `upstream_diff` derives the request line this script stamps into the ledger and
# asks googlesql-frontend every question.
COMPLIANCE_CRATE = os.path.join(HERE, os.pardir)

EXE = "googlesql-frontend"

# Bound the sweep so a stalled reference process cannot hang the recorder.
SWEEP_TIMEOUT_SECONDS = 120

# Kept in step with `expectations::REQUEST_HEADER` and
# `expectations::googlesql_frontend_request`.
REQUEST_HEADER = "# googlesql-frontend request: "

HEADER = """\
# The tree reference GoogleSQL builds for corpus inputs whose recorded output is
# not BigQuery's to reproduce and which BigQuery accepts anyway.
#
# Written by `crates/smallquery-compliance/scripts/ask_googlesql_frontend.py`;
# nothing in the build writes it and nothing in the build may. Do not hand-edit:
# `tests/status.rs::the_tree_ledger_is_evidence` checks that every row still
# names a corpus case googlesql-frontend can speak about, under the root it
# records, in the rendering the tool produces, and that something reads it.
#
# The sibling of `bigquery_verified.txt`: that file answers "does the service
# take this input, and with what message"; this one answers "what shape does
# GoogleSQL build". A row in the wrong file answers a question nobody asked.
#
# The `# googlesql-frontend request:` line below is the question every row
# answers, re-derived on every run of the suite from the tables that make up
# BigQuery's configuration. If it fails there, one of those moved and these
# trees have to be recorded again:
#
#   PARSER_GOLDEN_TREE_SQL=<path> cargo run -p smallquery-compliance
#   python3 crates/smallquery-compliance/scripts/ask_googlesql_frontend.py <path>
#   cargo run -p smallquery-compliance -- --update
#
# One row per line, sorted, tab-separated:
#
#   <case key>\\t<the dump, newlines escaped>\\t<the parse root it was asked under>
#
# The dump is snippet-free because googlesql-frontend's dumper prints no
# ` [snippet]`; the comparison re-renders ours the same way.
"""


def upstream_diff(spec, flag):
    argv = ["cargo", "run", "-q", "--all-features", "--example", "upstream_diff", "--", flag]
    return argv + [f"--features={spec}"] if spec else argv


def bounded_stdout(argv, timeout):
    """`argv`'s stdout, or `None` if it exits non-zero. It runs in its own process
    group, killed whole on a timeout or an interrupt, so that `cargo run`'s child
    and googlesql-frontend under it cannot outlive the sweep."""
    with subprocess.Popen(
        argv, cwd=COMPLIANCE_CRATE, stdout=subprocess.PIPE, text=True, start_new_session=True
    ) as process:
        try:
            stdout, _ = process.communicate(timeout=timeout)
        except BaseException as error:
            os.killpg(process.pid, signal.SIGKILL)
            process.wait()
            if isinstance(error, subprocess.TimeoutExpired):
                sys.exit(
                    f"`{' '.join(argv)}` had not finished after {timeout}s and was killed: `{EXE}` "
                    f"answers the sweep in well under a second, so this is the tool wedged rather "
                    f"than busy. {LEDGER} is untouched."
                )
            raise
        return stdout if process.returncode == 0 else None


def request_line(spec):
    """The one line the header carries, from the one place that derives it —
    this crate's `src/reference/googlesql_frontend.rs`, reached through
    `examples/upstream_diff.rs --print-request`, so the committed header and the
    requests behind it move together."""
    out = subprocess.run(
        upstream_diff(spec, "--print-request"), cwd=COMPLIANCE_CRATE, capture_output=True, text=True
    )
    if out.returncode != 0:
        sys.exit("cannot derive the request shape:\n" + out.stderr)
    return out.stdout.strip().splitlines()[-1]


def read_answers(lines, asked):
    """`{key: (escaped dump, root)}` for every case googlesql-frontend built a
    tree for, and `{key: escaped message}` for the ones it refused.

    Every asked key must come back exactly once: a short or doubled answer set
    written out is a ledger missing rows or a row overwritten without a word.
    """
    trees, refused = {}, {}
    for line in lines:
        fields = line.split("\t")
        if len(fields) != 4 or fields[2] not in ("TREE", "REFUSED"):
            sys.exit(f"`upstream_diff --answer` printed a line that is not an answer:\n  {line}")
        key, root, verdict, text = fields
        if key not in asked:
            sys.exit(f"`upstream_diff --answer` answered `{key}`, which this sweep never asked")
        if key in trees or key in refused:
            sys.exit(f"`upstream_diff --answer` answered `{key}` twice")
        if verdict == "TREE":
            trees[key] = (text, root)
        else:
            refused[key] = text
    missing = [key for key in asked if key not in trees and key not in refused]
    if missing:
        named = "".join(f"  {key}\n" for key in missing[:10])
        more = f"  ... and {len(missing) - 10} more\n" if len(missing) > 10 else ""
        sys.exit(
            f"`upstream_diff --answer` answered {len(asked) - len(missing)} of the {len(asked)} "
            f"case(s) it was given. Unanswered:\n{named}{more}{LEDGER} is untouched."
        )
    return trees, refused


def ask_all(path, spec, asked):
    """`read_answers` over one `upstream_diff --answer` run, which keeps one
    googlesql-frontend process for the whole sweep."""
    argv = upstream_diff(spec, f"--answer={os.path.abspath(path)}")
    stdout = bounded_stdout(argv, SWEEP_TIMEOUT_SECONDS)
    if stdout is None:
        sys.exit(
            f"`upstream_diff --answer` failed; its diagnostics, and `{EXE}`'s, went to stderr. "
            f"{LEDGER} is untouched."
        )
    return read_answers(stdout.splitlines(), asked)


def read_ledger():
    """The committed rows keyed by case, and the request shape the file says they
    were recorded under — `(rows, committed_shape)`, the second `None` if there is
    no file or it carries no `# googlesql-frontend request:` line."""
    rows, shape = {}, None
    try:
        with open(LEDGER) as f:
            for number, line in enumerate(f, start=1):
                line = line.rstrip("\n")
                if line.startswith(REQUEST_HEADER):
                    if shape is not None:
                        sys.exit(f"{LEDGER}:{number}: duplicate request header")
                    shape = line[len(REQUEST_HEADER) :]
                if not line.strip() or line.startswith("#"):
                    continue
                key, tree, root = line.split("\t")
                if key in rows:
                    sys.exit(f"{LEDGER}:{number}: duplicate case key {key!r}")
                rows[key] = (tree, root)
    except FileNotFoundError:
        pass
    return rows, shape


RE_RECORD_INSTEAD = (
    "Re-record the whole file instead — drop --merge, and export every case first:\n"
    "  rm upstream_trees.txt\n"
    "  PARSER_GOLDEN_TREE_SQL=<path> cargo run -p smallquery-compliance\n"
    "(that export offers only cases still marked TODO(tree unasked):, so deleting the\n"
    " ledger first is what makes it offer the rows already committed)."
)


def refuse_stale_merge(committed, committed_shape, derived):
    """`--merge` may not carry rows across a change of question.

    The header certifies every row and is written from the shape derived *now*,
    so merging rows recorded under an older shape would stamp the current
    question onto answers to a different one -- which
    `the_tree_ledger_is_evidence` cannot see, comparing only header against
    derivation. Rows with no header line are the same defect by a shorter
    route; only having no rows to carry is a reason to skip the check.
    """
    if not committed or committed_shape == derived:
        return
    if committed_shape is None:
        sys.exit(
            f"refusing --merge: the committed rows carry no `{REQUEST_HEADER.strip()}` line, so "
            "nothing records what question they answer.\n"
            "Merging them would put the current header on rows that were never attributed to a "
            "question at all.\n" + RE_RECORD_INSTEAD
        )
    sys.exit(
        "refusing --merge: the committed rows were recorded under a different question\n"
        f"  committed: {committed_shape}\n"
        f"  derived:   {derived}\n"
        "Carrying them forward would put the current header on rows that do not answer it.\n"
        + RE_RECORD_INSTEAD
    )


def unsettled_committed_rows(committed, rows, refused_by_key):
    """`[(key, why)]` for every committed row this sweep neither re-answered nor
    left alone, which is what `refuse_to_write` is given.

    Two shapes: a row the input does not mention, which a replace drops, and a
    row whose case googlesql-frontend now refuses, which a replace drops and
    `--merge` keeps as an answer the tool has stopped giving. Missing is not a
    recorded absence -- `the_tree_ledger_is_evidence` reads it as
    `RecordedTree::Unasked`.
    """
    unsettled = []
    for key in committed:
        if key in refused_by_key:
            unsettled.append((key, f"{EXE} now refuses it: {refused_by_key[key]}"))
        elif key not in rows:
            unsettled.append((key, "this input does not mention it"))
    return unsettled


def refuse_to_write(unsettled):
    """The ledger is replaced only by a sweep that settles every row already in
    it — see `unsettled_committed_rows` for the two ways one is not settled."""
    named = "".join(f"  {key}\n    {why}\n" for key, why in unsettled[:10])
    more = f"  ... and {len(unsettled) - 10} more\n" if len(unsettled) > 10 else ""
    sys.exit(
        f"refusing to write: {len(unsettled)} committed row(s) this sweep does not settle.\n"
        f"{named}{more}"
        f"{LEDGER} is untouched. Either:\n"
        "  * pass --merge to keep a row this input does not mention — it stays the answer of\n"
        "    an earlier sweep under the same header, which is what the header check allows, or\n"
        "  * sweep the file whole: rm upstream_trees.txt, re-export, and run this again, or\n"
        "  * if a row is genuinely spent — its case gone from the corpus, or a construct the\n"
        "    reference implementation no longer builds a tree for — delete its line by hand,\n"
        "    which is a deliberate act and reviewable as one."
    )


def write_ledger(rows, derived):
    parser_verifier.write_ledger(
        {key: f"{key}\t{tree}\t{root}" for key, (tree, root) in rows.items()},
        path=LEDGER,
        header=f"{HEADER}{REQUEST_HEADER}{derived}\n",
        temporary_prefix=".upstream_trees.",
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("input", help="the file PARSER_GOLDEN_TREE_SQL wrote")
    parser.add_argument(
        "--merge",
        action="store_true",
        help="keep committed rows this input does not mention (see the module doc)",
    )
    parser.add_argument("--features", help="override the derived feature spec")
    args = parser.parse_args()

    with open(args.input) as f:
        asked = [line.split("\t")[0] for line in f if line.strip() and not line.startswith("#")]
    if not asked:
        sys.exit(
            f"{args.input} names no case, so there is nothing to ask and nothing to write. "
            "PARSER_GOLDEN_TREE_SQL exports only cases still marked TODO(tree unasked):, and "
            "exports none at all once every case has a row — which is the ledger being complete, "
            f"never an instruction to empty it. {LEDGER} is untouched."
        )

    # Derived before anything is asked, so the merge check compares exactly what
    # will be written.
    derived = request_line(args.features)

    committed, committed_shape = read_ledger()
    rows = {}
    if args.merge:
        refuse_stale_merge(committed, committed_shape, derived)
        rows = dict(committed)

    trees, refused = ask_all(args.input, args.features, asked)
    rows.update(trees)
    for key, message in refused.items():
        print(f"REFUSED  {key}\n         {message}", file=sys.stderr)

    unsettled = unsettled_committed_rows(committed, rows, refused)
    if unsettled:
        refuse_to_write(unsettled)

    write_ledger(rows, derived)

    print(
        f"wrote {len(rows)} row(s) to {LEDGER} ({len(trees)} recorded this run, "
        f"{len(refused)} refused by the tool and left out)"
    )
    print("now run: cargo run -p smallquery-compliance -- --update")


if __name__ == "__main__":
    main()
