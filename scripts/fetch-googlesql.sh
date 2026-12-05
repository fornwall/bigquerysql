#!/bin/sh
#
# Check out the GoogleSQL commit that googlesql.pin names, whose test corpora
# the bigquerysql-compliance crate replays, at
# ${XDG_CACHE_HOME:-$HOME/.cache}/googlesql-src/googlesql-<commit>. Each commit
# gets its own worktree of one shared blobless clone, so checkouts using other
# pins keep theirs. Repairs a modified worktree; `--force` recreates it.
#
#   scripts/fetch-googlesql.sh [--force]

set -eu

force=0
case "$#:${1:-}" in
0:) ;;
1:--force) force=1 ;;
*)
	echo "usage: ${0##*/} [--force]" >&2
	exit 2
	;;
esac

command -v git >/dev/null 2>&1 || {
	echo "git is required to fetch the upstream checkout" >&2
	exit 1
}

root=$(unset CDPATH; cd -- "$(dirname -- "$0")/.." && pwd)
pin="$root/googlesql.pin"

[ -f "$pin" ] || { echo "no pin file at $pin" >&2; exit 1; }

commit=$(awk '$1 == "commit" { print $2; exit }' "$pin")
[ -n "$commit" ] || { echo "$pin is missing a 'commit' line" >&2; exit 1; }

cache="${XDG_CACHE_HOME:-}"
if [ -z "$cache" ]; then
	[ -n "${HOME:-}" ] || {
		echo "neither XDG_CACHE_HOME nor HOME is set, so there is nowhere" >&2
		echo "to cache the tree. Set one of them, or fetch a checkout" >&2
		echo "yourself and point GOOGLESQL_DIR at it." >&2
		exit 1
	}
	cache="$HOME/.cache"
fi
cache="$cache/googlesql-src"

repo="$cache/repo"
dest="$cache/googlesql-$commit"
url="https://github.com/google/googlesql"

if [ "$force" -eq 0 ] && [ -e "$dest/.git" ] &&
	[ "$(git -C "$dest" rev-parse HEAD 2>/dev/null || true)" = "$commit" ] &&
	[ -z "$(git -C "$dest" status --porcelain 2>/dev/null || echo dirty)" ]; then
	exit 0
fi

# Serialize creation of the same cached worktree.
lock="$cache/.lock"
mkdir -p "$cache"

if [ -d "$lock" ] && [ -z "$(find "$lock" -maxdepth 0 -mmin -10 2>/dev/null)" ]; then
	echo "breaking a stale lock at $lock" >&2
	rmdir "$lock" 2>/dev/null || true
fi

waited=0
until mkdir "$lock" 2>/dev/null; do
	[ "$waited" -eq 0 ] && echo "waiting for another fetch to finish" >&2
	waited=$((waited + 1))
	[ "$waited" -gt 600 ] && { echo "gave up waiting for $lock" >&2; exit 1; }
	sleep 1
done
cleanup() { rmdir "$lock" 2>/dev/null || true; }
trap cleanup EXIT
trap 'cleanup; exit 130' INT
trap 'cleanup; exit 143' TERM

if [ "$force" -eq 0 ] && [ -e "$dest/.git" ] &&
	[ "$(git -C "$dest" rev-parse HEAD 2>/dev/null || true)" = "$commit" ] &&
	[ -z "$(git -C "$dest" status --porcelain 2>/dev/null || echo dirty)" ]; then
	exit 0
fi

if [ ! -d "$repo" ]; then
	echo "cloning $url" >&2
	git clone --filter=blob:none --no-checkout --quiet "$url" "$repo"
fi

git -C "$repo" worktree prune

if ! git -C "$repo" cat-file -e "$commit^{commit}" 2>/dev/null; then
	echo "fetching $commit" >&2
	git -C "$repo" fetch --filter=blob:none --quiet origin ||
		echo "could not update refs; trying the commit directly" >&2
	git -C "$repo" cat-file -e "$commit^{commit}" 2>/dev/null ||
		git -C "$repo" fetch --filter=blob:none --quiet origin "$commit" || true
fi

git -C "$repo" cat-file -e "$commit^{commit}" 2>/dev/null || {
	echo "$url has no commit $commit — check the 'commit' line in $pin" >&2
	exit 1
}

if [ -e "$dest/.git" ] && [ "$force" -eq 0 ]; then
	echo "repairing $dest" >&2
	git -C "$dest" checkout --quiet --detach "$commit"
	git -C "$dest" restore --staged --worktree -- . 2>/dev/null || true
	git -C "$dest" clean -qfd
else
	[ -e "$dest" ] && { git -C "$repo" worktree remove --force "$dest" 2>/dev/null || rm -rf "$dest"; }
	git -C "$repo" worktree prune
	echo "checking out $commit" >&2
	git -C "$repo" worktree add --detach --quiet "$dest" "$commit"
fi

remaining=$(git -C "$dest" status --porcelain)
[ -z "$remaining" ] || {
	echo "$dest is still modified after repair:" >&2
	echo "$remaining" >&2
	echo "Re-run with --force." >&2
	exit 1
}

echo "upstream GoogleSQL $commit at $dest" >&2
