#!/usr/bin/env bash
# linux-benchmark-run.sh COMMAND [ARGS...]: run a command under `perf stat` on the CPU that
# linux-benchmark-setup.sh prepared, without address randomization. Needs no root.
#
# A run whose count of cpu-migrations is not 0 is void: its cache and its clock changed on the way.
# $EVENTS adds counters, such as `instructions,cycles`. To compare binaries use linux-benchmark-ab.py.

# shellcheck source=scripts/linux-benchmark-common.sh
. "$(dirname "$0")/linux-benchmark-common.sh"

[[ $# -ge 1 ]] || die "usage: $0 COMMAND [ARGS...]"
need_tools setarch taskset perf
[[ -e ${STATE_FILE} ]] || die "run linux-benchmark-setup.sh first"
read -r _ cpu <"${STATE_FILE}"

# A suspend or another tool may have changed what setup did.
again="run linux-benchmark-teardown.sh and linux-benchmark-setup.sh again"
[[ $(core_of "${cpu}") == "${cpu}" ]] || die "the SMT sibling of cpu${cpu} is online: ${again}"
[[ $(cat "${SYS_CPU}/cpu${cpu}/cpufreq/scaling_governor") == performance ]] || die "another governor is set: ${again}"
[[ $(cat "${SYS_CPU}/cpufreq/boost" 2>/dev/null || echo 0) == 0 &&
    $(cat "${SYS_CPU}/intel_pstate/no_turbo" 2>/dev/null || echo 1) == 1 ]] || die "boost is on: ${again}"

exec setarch -R taskset -c "${cpu}" perf stat -e "cpu-migrations${EVENTS:+,${EVENTS}}" -- "$@"
