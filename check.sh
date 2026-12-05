#!/bin/sh
set -e -u

cd "$(dirname "$0")" || exit 1

# Avoid filling a tmpfs during link steps.
: "${TMPDIR:=${CARGO_TARGET_DIR:-$PWD/../../target}/tmp}"
export TMPDIR
mkdir -p "$TMPDIR"

cargo fmt -p bigquerysql

cargo clippy -p bigquerysql --all-targets -- -D warnings

INSTA_UPDATE=no
export INSTA_UPDATE

cargo nextest run -p bigquerysql

cargo test -p bigquerysql --doc

cargo doc -p bigquerysql --no-deps --document-private-items
