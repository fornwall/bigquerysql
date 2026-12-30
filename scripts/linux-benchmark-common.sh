#!/usr/bin/env bash
# What the benchmark scripts share; sourcing it changes nothing.

set -e -u -o pipefail

SYS_CPU=/sys/devices/system/cpu
# What setup changed, for teardown to restore. /run is empty after a boot, as are the changes.
# shellcheck disable=SC2034  # used by the scripts that source this file
STATE_FILE=/run/bigquerysql-benchmark-env.state
# shellcheck disable=SC2034
BOOT_ISOLATION_FILE=/etc/default/grub.d/99-benchmark-isolation.cfg

die() {
    printf 'error: %s\n' "$*" >&2
    exit 1
}

warn() {
    printf 'warning: %s\n' "$*" >&2
}

root() {
    if [[ ${EUID} -eq 0 ]]; then "$@"; else sudo "$@"; fi
}

write_root() {
    root tee "$1" >/dev/null
}

need_tools() {
    local tool
    for tool in "$@"; do
        command -v "${tool}" >/dev/null ||
            die "${tool} is missing; Ubuntu has it in linux-tools-common, linux-perf, util-linux or grub2-common"
    done
}

# expand_cpus 2,16-18: one CPU a line.
expand_cpus() {
    local part
    for part in ${1//,/ }; do seq "${part%-*}" "${part#*-}"; done
}

# The CPUs that share the core of CPU $1, itself included.
core_of() {
    expand_cpus "$(cat "${SYS_CPU}/cpu$1/topology/thread_siblings_list")"
}

# lists_all isolated 2 18: whether the CPUs are all in the kernel's list of that name.
lists_all() {
    local listed cpu
    listed=$(expand_cpus "$(cat "${SYS_CPU}/$1")")
    shift
    for cpu in "$@"; do grep -qx "${cpu}" <<<"${listed}" || return 1; done
}
