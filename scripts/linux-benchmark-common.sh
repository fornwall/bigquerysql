#!/usr/bin/env bash
# Read-only helpers sourced by the benchmark scripts.

# Avoid cpu0; select a cache die deliberately on asymmetric CPUs.
BENCH_CPU="${BENCH_CPU:-2}"

# Volatile record used to restore the machine exactly. The names come from
# smallquery, a sibling project that runs the same harness, so one setup serves
# both.
# shellcheck disable=SC2034  # used by the scripts that source this file
STATE_FILE="${SMALLQUERY_BENCH_STATE:-/run/smallquery-benchmark-env.state}"

SYS_CPU="/sys/devices/system/cpu"

die() {
    printf 'error: %s\n' "$*" >&2
    exit 1
}

warn() {
    printf 'warning: %s\n' "$*" >&2
}

info() {
    printf '%s\n' "$*"
}

run_root() {
    if [[ ${EUID} -eq 0 ]]; then
        "$@"
    else
        sudo "$@"
    fi
}

write_sysfs() {
    local value=$1 file=$2
    printf '%s\n' "${value}" | run_root tee "${file}" >/dev/null
}

require_root() {
    if [[ ${EUID} -eq 0 ]]; then
        return
    fi
    command -v sudo >/dev/null 2>&1 ||
        die "this needs root and 'sudo' is not installed. Re-run as root, or: apt install sudo"
    sudo -v || die "could not obtain root via sudo — re-run as root, or grant sudo rights"
}

_missing_tools=()
_missing_hints=()
need_tool() {
    local tool=$1 package=$2
    if ! command -v "${tool}" >/dev/null 2>&1; then
        _missing_tools+=("${tool}")
        _missing_hints+=("${package}")
    fi
}

check_tools() {
    if [[ ${#_missing_tools[@]} -eq 0 ]]; then
        return
    fi
    {
        printf 'error: missing required tool(s): %s\n\n' "${_missing_tools[*]}"
        printf 'On Ubuntu 26.04, install with:\n\n'
        local pkgs
        # shellcheck disable=SC2207  # word splitting is what dedupes here
        pkgs=($(printf '%s\n' "${_missing_hints[@]}" | sort -u))
        printf '    sudo apt install %s\n\n' "${pkgs[*]}"
        printf 'Notes:\n'
        printf '  * perf is kernel-versioned: if "linux-perf" does not provide a\n'
        # shellcheck disable=SC2016  # printed as literal text for the user to run
        printf '    matching binary, use "linux-tools-$(uname -r)" instead.\n'
        printf '  * cpupower ships in "linux-tools-common".\n'
        printf '  * setarch and taskset ship in "util-linux", normally already present.\n'
    } >&2
    exit 1
}

# Keep the trailing newline: `read` drops an unterminated final entry.
expand_cpu_list() {
    local list=$1
    [[ -n ${list} ]] || return 0
    printf '%s\n' "${list}" | tr ',' '\n' | while IFS= read -r part; do
        [[ -n ${part} ]] || continue
        case "${part}" in
        *-*) seq "${part%-*}" "${part#*-}" ;;
        *) printf '%s\n' "${part}" ;;
        esac
    done
}

siblings_of() {
    local cpu=$1 list
    list=$(cat "${SYS_CPU}/cpu${cpu}/topology/thread_siblings_list" 2>/dev/null) ||
        die "cannot read topology for cpu${cpu} — does it exist?"
    expand_cpu_list "${list}" | grep -vx "${cpu}" || true
}

isolated_cpus() {
    expand_cpu_list "$(cat "${SYS_CPU}/isolated" 2>/dev/null || true)"
}

nohz_full_cpus() {
    expand_cpu_list "$(cat "${SYS_CPU}/nohz_full" 2>/dev/null || true)"
}

cpus_all_in() {
    local haystack=$1 cpu
    shift
    for cpu in "$@"; do
        printf '%s\n' "${haystack}" | grep -qx "${cpu}" || return 1
    done
}

all_cpus() {
    local list
    list=$(cat "${SYS_CPU}/possible") || die "cannot read ${SYS_CPU}/possible"
    expand_cpu_list "${list}"
}

other_cpus_csv() {
    local cpu=$1 excluded
    excluded=$( (printf '%s\n' "${cpu}"; siblings_of "${cpu}") | sort -u)
    all_cpus | grep -vxF -f <(printf '%s\n' "${excluded}") | paste -sd,
}

# shellcheck disable=SC2034  # used by the scripts that source this file
BENCH_SLICES=(user.slice system.slice init.scope)

# A root child because cgroup v2 cannot expand a parent's CPU set.
# shellcheck disable=SC2034  # used by the scripts that source this file
BENCH_SLICE="smallquery-benchmark.slice"

# shellcheck disable=SC2034  # used by the scripts that source this file
BOOT_ISOLATION_FILE="/etc/default/grub.d/99-benchmark-isolation.cfg"

boot_isolation_config() {
    local cpus=$1
    cat <<EOF
# Benchmark CPU isolation, written by scripts/linux-benchmark-setup.sh.
#
# After adding, changing, or removing this file, run 'sudo update-grub' and reboot.
#
# Remove it with: scripts/linux-benchmark-teardown.sh --revert-isolation-at-boot
#
GRUB_CMDLINE_LINUX_DEFAULT="\$GRUB_CMDLINE_LINUX_DEFAULT isolcpus=domain,managed_irq,${cpus} nohz_full=${cpus} rcu_nocbs=${cpus}"
EOF
}

l3_of() {
    local cpu=$1
    cat "${SYS_CPU}/cpu${cpu}/cache/index3/size" 2>/dev/null || printf 'unknown'
}

l3_shared_by() {
    local cpu=$1
    cat "${SYS_CPU}/cpu${cpu}/cache/index3/shared_cpu_list" 2>/dev/null || printf 'unknown'
}
