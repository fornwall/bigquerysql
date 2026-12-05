#!/bin/sh
# Enforce the validation and background-work rules in AGENTS.md.
# Exit 2 refuses the tool call and returns the diagnostic to the caller.
set -u

command -v jq >/dev/null 2>&1 || exit 0   # fail open rather than block everything

input=$(cat)
cmd=$(printf '%s' "$input" | jq -r '.tool_input.command // ""')
background=$(printf '%s' "$input" | jq -r '.tool_input.run_in_background // false')

# `cargo check` in command position, past any leading VAR=value assignments.
if printf '%s' "$cmd" | grep -Eq '(^|[;&|]|&&)[[:space:]]*([A-Za-z_][A-Za-z0-9_]*=[^[:space:]]*[[:space:]]+)*cargo[[:space:]]+check([[:space:]]|$)'; then
    echo "Blocked: cargo check duplicates compilation already performed by clippy. Run scripts/gate.sh. See AGENTS.md, Validation." >&2
    exit 2
fi

# Background commands report completion without a foreground poll loop.
if [ "$background" != "true" ] &&
    printf '%s' "$cmd" | grep -Eq '(^|[;&|[:space:]])(until|while)[[:space:]]' &&
    printf '%s' "$cmd" | grep -Eq '(^|[;&|[:space:]])sleep[[:space:]]'; then
    echo "Blocked: a foreground poll loop. Use the background command's completion notification. If polling a condition is necessary, set run_in_background: true. See AGENTS.md, Validation." >&2
    exit 2
fi

if [ "$background" != "true" ] &&
    printf '%s' "$cmd" | grep -Eq '(^|[;&|[:space:]])sleep[[:space:]]+[0-9]{2,}'; then
    echo "Blocked: a long foreground sleep. Run the work in the background and wait for its completion notification. See AGENTS.md, Validation." >&2
    exit 2
fi

exit 0
