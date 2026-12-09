#!/bin/sh
# Run the local checks: clippy, rustfmt and the Python script tests. `--commit`
# adds what CI also checks: shellcheck, actionlint, cargo-deny, rustdoc,
# nextest, doctests, the stack checks and the compliance run, plus the
# comparison with GoogleSQL's own resolved trees where `googlesql-frontend` is
# on PATH.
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

run() {
    printf '\ngate: %s\n' "$*" >&2
    "$@"
}

run cargo clippy --workspace --all-targets -- -D warnings
run cargo fmt --all -- --check

for suite in scripts compliance/scripts; do
    run python3 -m unittest discover -s "$suite" -p 'test_*.py'
done

if [ "$tier" = iteration ]; then
    printf '\ngate: iteration tier passed (clippy, fmt, python) -- doc and cargo tests NOT run\n'
    exit 0
fi

run sh -c "git ls-files '*.sh' '*.bash' | xargs --no-run-if-empty shellcheck"
run actionlint
run cargo deny check

run cargo doc --workspace --no-deps --document-private-items

INSTA_UPDATE=no
export INSTA_UPDATE

run cargo nextest run --workspace
run cargo test --doc --workspace

# Stack budgets are measured unoptimized; the dev profile builds at opt-level 1.
run cargo test --example stack_probe
run env CARGO_PROFILE_DEV_DEBUG=2 CARGO_PROFILE_TEST_DEBUG=2 \
    cargo test --test stack --config profile.dev.package.bigquerysql.opt-level=0
run cargo test --test stack --release

run cargo run -p bigquerysql-compliance

# The ignored compliance tests compare resolved trees with GoogleSQL's own
# analyzer, so they need its binary; nothing else runs them.
if command -v googlesql-frontend >/dev/null 2>&1; then
    run cargo test -p bigquerysql-compliance -- --ignored
    reference=', reference trees'
else
    printf '\ngate: googlesql-frontend is not on PATH: reference trees NOT compared\n' >&2
    reference=''
fi

printf '\ngate: commit tier passed (clippy, fmt, python, shellcheck, actionlint,'
printf ' cargo-deny, doc, nextest, doctests, stack, compliance%s)\n' "$reference"
