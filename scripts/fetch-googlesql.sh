#!/bin/sh
#
# Check out the GoogleSQL commit that googlesql.pin names, whose test corpora
# the bigquerysql-compliance crate replays, at
# ${XDG_CACHE_HOME:-$HOME/.cache}/googlesql-src/googlesql-<commit>. Repairs a
# modified checkout.
set -eu

cd "$(dirname "$0")/.."
commit=$(awk '$1 == "commit" { print $2 }' googlesql.pin)
cache=${XDG_CACHE_HOME:-$HOME/.cache}/googlesql-src
checkout=$cache/googlesql-$commit

if [ ! -e "$checkout" ]; then
	mkdir -p "$cache"
	new=$(mktemp -d "$cache/new.XXXXXX")
	trap 'rm -rf "$new"' EXIT
	git -C "$new" init --quiet
	git -C "$new" fetch --depth 1 https://github.com/google/googlesql "$commit"
	git -C "$new" checkout --quiet --detach "$commit"
	# Another run can have been faster.
	[ -e "$checkout" ] || mv "$new" "$checkout"
fi
cd "$checkout"
if [ "$(git rev-parse HEAD; git status --porcelain)" != "$commit" ]; then
	git checkout --quiet --force --detach "$commit"
	git clean --quiet -d --force
fi
echo "GoogleSQL $commit is at $checkout" >&2
