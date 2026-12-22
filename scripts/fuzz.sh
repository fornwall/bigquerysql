#!/usr/bin/env bash
# Fuzz the parser and analyzer targets in fuzz/ in parallel, each for the given
# number of seconds (default 180). Needs nightly Rust and cargo-fuzz. A crash is
# minimized, and cargo-fuzz prints the command that reproduces it.
#
#   scripts/fuzz.sh [seconds]

# No `-e`: a crash in one target must not stop the other.
set -uo pipefail

time="${1:-180}"
if (( $# > 1 )) || [[ ! "$time" =~ ^[1-9][0-9]*$ ]]; then
    echo "Usage: $0 [time-in-seconds]" >&2
    exit 2
fi
cd "$(dirname "$0")/.." || exit

declare -A pids
for target in analyzer parser; do
    echo "Fuzzing $target for $time seconds, output in fuzz-$target.txt"
    cargo +nightly fuzz run "$target" -- "-max_total_time=$time" >"fuzz-$target.txt" 2>&1 &
    pids[$target]=$!
done

status=0
for target in "${!pids[@]}"; do
    if wait "${pids[$target]}"; then
        echo "No crash in $target"
        continue
    fi
    status=1
    echo "----- $target failed -----"
    cat "fuzz-$target.txt"
    input=$(sed -n 's/^.*Test unit written to //p' "fuzz-$target.txt" | tail -n 1)
    if [[ -n "$input" ]]; then
        cargo +nightly fuzz tmin "$target" "$input" 2>&1 | tee "fuzz-$target-tmin.txt"
    fi
done
exit "$status"
