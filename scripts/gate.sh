#!/bin/sh
# Run the local checks: clippy, rustfmt and the Python script tests. `--commit`
# adds what CI also checks: shellcheck, actionlint, cargo-deny, rustdoc,
# nextest, doctests, the stack checks and the compliance run, plus the
# comparison with GoogleSQL's own resolved trees where the `googlesql-frontend`
# on PATH is built from the commit googlesql.pin names.
#
# Stages run concurrently. Each cargo profile builds in its own directory under
# target/gate, because cargo locks a target directory. Output goes to
# target/gate/log/<stage>.log; a failing stage's log is printed at the end.
#
#   scripts/gate.sh [--commit]
set -eu

cd "$(dirname "$0")/.."

case "${1-}" in
    "")       tier=iteration ;;
    --commit) tier=commit ;;
    *)        echo "usage: $0 [--commit]" >&2; exit 2 ;;
esac

# Report all missing prerequisites before starting the gates.
missing=0
require() {
    command -v "$1" >/dev/null 2>&1 && return 0
    echo "gate: $1 is required: $2" >&2
    missing=1
}

require cargo "install Rust through rustup, see https://rustup.rs"
require python3 "install Python 3"

if [ "$tier" = commit ]; then
    require cargo-nextest "cargo install cargo-nextest"
    require cargo-deny "cargo install cargo-deny"
    require shellcheck "install shellcheck, or see https://www.shellcheck.net"
    require actionlint "go install github.com/rhysd/actionlint/cmd/actionlint@latest"

    # bigquerysql-compliance's tests read the corpus where its corpus module
    # looks for it.
    pin=$(awk '$1 == "commit" { print $2; exit }' googlesql.pin)
    # Another commit's analyzer builds other trees, so its answers are no reference.
    reference=$(googlesql-frontend --version 2>/dev/null || echo 'googlesql-frontend is not on PATH')
    corpus=${GOOGLESQL_DIR:-${XDG_CACHE_HOME:-$HOME/.cache}/googlesql-src/googlesql-$pin}
    if [ ! -d "$corpus/googlesql/parser/testdata" ]; then
        echo "gate: the pinned GoogleSQL corpus is required: run scripts/fetch-googlesql.sh, or set GOOGLESQL_DIR" >&2
        missing=1
    fi
fi

[ "$missing" -eq 0 ] || exit 1

# Keep link-step temporaries off a tmpfs /tmp.
: "${TMPDIR:=${CARGO_TARGET_DIR:-$PWD/target}/tmp}"
export TMPDIR
mkdir -p "$TMPDIR"

gate=${CARGO_TARGET_DIR:-$PWD/target}/gate
rm -rf "$gate/log"
mkdir -p "$gate/log"
INSTA_UPDATE=no
export INSTA_UPDATE

# stage <name> <command...>: log the output and record the exit status.
stage() {
    name=$1
    shift
    started=$(date +%s)
    status=0
    "$@" >"$gate/log/$name.log" 2>&1 || status=$?
    printf '%s\t%s\t%ss\n' "$status" "$name" "$(($(date +%s) - started))" >>"$gate/log/status"
}

lint_shell() { git ls-files '*.sh' '*.bash' | xargs --no-run-if-empty shellcheck; }

(CARGO_TARGET_DIR=$gate/clippy stage clippy cargo clippy --workspace --all-targets -- -D warnings) &
stage fmt cargo fmt --all -- --check &
stage python python3 -m unittest discover -s scripts -p 'test_*.py' &
stage python-compliance python3 -m unittest discover -s compliance/scripts -p 'test_*.py' &

if [ "$tier" = commit ]; then
    stage shellcheck lint_shell &
    stage actionlint actionlint &
    stage deny cargo deny check &
    (CARGO_TARGET_DIR=$gate/doc stage doc cargo doc --workspace --no-deps --document-private-items) &
    # Stack budgets are measured unoptimized; the dev profile builds at opt-level 1.
    (CARGO_TARGET_DIR=$gate/stack CARGO_PROFILE_DEV_DEBUG=2 CARGO_PROFILE_TEST_DEBUG=2 \
        stage stack cargo test --test stack --config profile.dev.package.bigquerysql.opt-level=0) &
    (CARGO_TARGET_DIR=$gate/release stage stack-release cargo test --test stack --release) &
    # These share the default target directory, which cargo locks while it builds: build once,
    # then run them side by side.
    {
        stage build cargo test --workspace --no-run
        stage nextest cargo nextest run --workspace --no-fail-fast &
        stage doctest cargo test --doc --workspace &
        stage compliance cargo run -p bigquerysql-compliance &
        case $reference in
            # The ignored compliance tests need GoogleSQL's own analyzer.
            *"$pin"*) stage reference-trees cargo test -p bigquerysql-compliance -- --ignored & ;;
        esac
        wait
    } &
    case $reference in
        *"$pin"*) ;;
        *) printf 'gate: reference trees NOT compared: need googlesql %s, have: %s\n' "$pin" "$reference" >&2 ;;
    esac
fi
wait

failed=$(awk '$1 != 0 { print $2 }' "$gate/log/status")
for name in $failed; do
    printf '\ngate: %s failed:\n' "$name" >&2
    tail -n 60 "$gate/log/$name.log" >&2
done
printf '\ngate: %s tier, exit status and time of each stage:\n' "$tier"
sort -n "$gate/log/status"
# A stage that was killed has a log but no status.
[ -z "$failed" ] && [ "$(wc -l <"$gate/log/status")" -eq "$(find "$gate/log" -name '*.log' | wc -l)" ]
