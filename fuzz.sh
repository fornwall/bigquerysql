#!/usr/bin/env bash

# No `-e`: a crashing target must not abort the others, whose status is
# collected per target below.
set -uo pipefail

time="${1:-180}"

if (( $# > 1 )) || [[ ! "$time" =~ ^[1-9][0-9]*$ ]]; then
    echo "Usage: $0 [time-in-seconds]" >&2
    exit 2
fi

cd "$(dirname "$0")" || exit

path_after_heading() {
    local heading="$1"
    local file="$2"

    awk -v heading="$heading" '
        $0 == heading {
            found = 1
            next
        }
        found && $0 !~ /^[[:space:]]*$/ {
            sub(/^[[:space:]]*/, "")
            print
            exit
        }
    ' "$file"
}

crash_input_from() {
    local output="$1"
    local crash_input

    crash_input="$(path_after_heading "Failing input:" "$output")"
    if [[ -z "$crash_input" ]]; then
        crash_input="$(
            sed -n 's/^.*Test unit written to //p' "$output" | tail -n 1
        )"
    fi

    printf '%s' "$crash_input"
}

print_crash_report() {
    local thing="$1"
    local target="$2"
    local crash_input="$3"
    local minimized_input="$4"
    local output="$5"
    local tmin_output="$6"
    local input_to_use="$crash_input"

    if [[ -n "$minimized_input" ]]; then
        input_to_use="$minimized_input"
    fi

    printf '\n%s\n' "----- Crash report -----"
    printf '\nFuzz target: %s (cargo-fuzz target: %s)\n' "$thing" "$target"
    printf 'Original crashing input: %s\n' "$crash_input"
    if [[ -n "$minimized_input" ]]; then
        printf 'Minimized crashing input: %s\n' "$minimized_input"
    else
        printf '%s\n' "Minimization did not produce a new input; use the original."
    fi
    printf 'Fuzzer output: %s\n' "$output"
    printf 'Minimizer output: %s\n' "$tmin_output"
    printf '\nReproduce from crates/bigquerysql with:\n  '
    printf 'cargo +nightly fuzz run %q %q\n' "$target" "$input_to_use"
    printf '%s\n\n' "----- End crash report -----"
}

handle_crash() {
    local thing="$1"
    local target="$2"
    local output="$3"
    local crash_input
    local minimized_input=""
    local tmin_output="fuzz-$thing-tmin.txt"

    printf '\n%s\n' "----- Fuzzer output for $thing -----"
    cat "$output"
    printf '%s\n\n' "----- End fuzzer output for $thing -----"

    crash_input="$(crash_input_from "$output")"
    if [[ -z "$crash_input" ]]; then
        echo "Fuzzing failed for $thing, but no crash input was reported."
        echo "See $output for details."
        return
    fi

    echo "Crashing input: $crash_input"
    echo "Minimizing crashing input for $thing.."
    if cargo +nightly fuzz tmin "$target" "$crash_input" \
        >"$tmin_output" 2>&1; then
        minimized_input="$(path_after_heading "Minimized artifact:" "$tmin_output")"
        if [[ -n "$minimized_input" ]]; then
            echo "Minimized input: $minimized_input"
        else
            echo "Minimization completed, but no new minimized input was reported."
        fi
    else
        echo "Could not minimize the crashing input; see $tmin_output for details."
        cat "$tmin_output"
    fi

    print_crash_report \
        "$thing" "$target" "$crash_input" "$minimized_input" \
        "$output" "$tmin_output"
}

pids=()
things=()
targets=()
outputs=()

for thing in analyzer parser; do
    target="$thing"
    output="fuzz-$thing.txt"

    echo "Running fuzzing against $thing ($time seconds).."
    cargo +nightly fuzz run "$target" -- "-max_total_time=$time" \
        >"$output" 2>&1 &
    pids+=("$!")
    things+=("$thing")
    targets+=("$target")
    outputs+=("$output")
done

status=0
failed=()
for i in "${!pids[@]}"; do
    if wait "${pids[$i]}"; then
        echo "Done - nothing found for ${things[$i]}"
    else
        if [[ -n "$(crash_input_from "${outputs[$i]}")" ]]; then
            echo "Done - crash found for ${things[$i]}"
        else
            echo "Done - fuzzing failed for ${things[$i]}"
        fi
        failed+=("$i")
        status=1
    fi
done

for i in "${failed[@]}"; do
    handle_crash "${things[$i]}" "${targets[$i]}" "${outputs[$i]}"
done

exit "$status"
