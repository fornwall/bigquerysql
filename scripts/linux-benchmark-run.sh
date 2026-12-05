#!/usr/bin/env bash
# Run a command pinned, without ASLR, and reject CPU migration.

set -e -u -o pipefail

SCRIPT_DIR=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
# shellcheck source=scripts/linux-benchmark-common.sh
. "${SCRIPT_DIR}/linux-benchmark-common.sh"

usage() {
    cat <<EOF
Usage: ${0##*/} [--events LIST] <command> [args...]

Runs <command> pinned to the CPU reserved by linux-benchmark-setup.sh, with
ASLR disabled, under 'perf stat'.

  --events LIST   perf events (default: cpu-migrations).

Examples:
  ${0##*/} ./target/release/deps/lexparse-abc123
  ${0##*/} --events cpu-migrations,instructions,cycles ./bench --only select_typical

Check cpu-migrations is 0 in the output. If it is not, the run is void: the
process moved between CPUs and its cache and clock changed underneath it.

This script changes no system state, so it needs no teardown between calls:
run it as many times as you like against a single linux-benchmark-setup.sh.

For an A/B comparison use linux-benchmark-ab.py, which drives this script:

  linux-benchmark-ab.py 18 out.json base=/tmp/base pr=/tmp/pr base_aa=/tmp/base
  linux-benchmark-report.py out.json

It runs the arms alternately for many rounds, rotating so each takes each
position equally often, and aborts on any run this script would call void.
Pass the baseline twice, as above: that A/A arm measures the noise floor
directly, and a difference not comfortably outside it is not a result.
EOF
}

events="cpu-migrations"
while [[ $# -gt 0 ]]; do
    case $1 in
    --events)
        [[ $# -ge 2 ]] || die "--events needs a value"
        events=$2
        shift 2
        ;;
    -h | --help)
        usage
        exit 0
        ;;
    --)
        shift
        break
        ;;
    -*) die "unknown option: $1 (try --help)" ;;
    *) break ;;
    esac
done

[[ $# -ge 1 ]] || {
    usage >&2
    exit 1
}

need_tool setarch util-linux
need_tool taskset util-linux
need_tool perf linux-perf
need_tool systemctl systemd
check_tools

[[ -e ${STATE_FILE} ]] ||
    die "benchmark environment is not set up — run: ${SCRIPT_DIR##*/}/linux-benchmark-setup.sh"

BENCH_CPU=$(grep -m1 '^BENCH_CPU=' "${STATE_FILE}" | cut -d= -f2-) ||
    die "${STATE_FILE} is malformed — run linux-benchmark-teardown.sh --force and set up again"
[[ -n ${BENCH_CPU} ]] || die "${STATE_FILE} records no BENCH_CPU"

# Suspend or another tool can invalidate setup.
problems=()

for sib in $(siblings_of "${BENCH_CPU}"); do
    online_file="${SYS_CPU}/cpu${sib}/online"
    if [[ -e ${online_file} ]] && [[ $(cat "${online_file}") != "0" ]]; then
        problems+=("SMT sibling cpu${sib} is online — it competes for cpu${BENCH_CPU}'s core")
    fi
done

if [[ $(grep -m1 '^CONFINED=' "${STATE_FILE}" | cut -d= -f2-) == "0" ]] &&
    ! grep -qx "${BENCH_CPU}" <<<"$(isolated_cpus)"; then
    problems+=("setup relied on boot isolation, but cpu${BENCH_CPU} is no longer in ${SYS_CPU}/isolated")
fi

gov_file="${SYS_CPU}/cpu${BENCH_CPU}/cpufreq/scaling_governor"
if [[ -e ${gov_file} ]] && [[ $(cat "${gov_file}") != "performance" ]]; then
    problems+=("cpu${BENCH_CPU} governor is $(cat "${gov_file}"), not performance")
fi

if [[ -e ${SYS_CPU}/cpufreq/boost ]] && [[ $(cat "${SYS_CPU}/cpufreq/boost") != "0" ]]; then
    problems+=("boost is enabled — clock will vary with temperature")
elif [[ -e ${SYS_CPU}/intel_pstate/no_turbo ]] && [[ $(cat "${SYS_CPU}/intel_pstate/no_turbo") != "1" ]]; then
    problems+=("turbo is enabled — clock will vary with temperature")
fi

if [[ ${#problems[@]} -gt 0 ]]; then
    {
        printf 'error: the benchmark environment has drifted since setup:\n'
        printf '  * %s\n' "${problems[@]}"
        printf '\nRe-establish it:\n'
        printf '    scripts/linux-benchmark-teardown.sh && scripts/linux-benchmark-setup.sh\n'
    } >&2
    exit 1
fi

if taskset -c "${BENCH_CPU}" true 2>/dev/null; then
    exec setarch -R taskset -c "${BENCH_CPU}" \
        perf stat -e "${events}" -- "$@"
fi

# Use a sibling slice because cgroup v2 cannot expand a parent's CPU set.
require_root
exec run_root systemd-run \
    --quiet --pty --wait --collect \
    --slice="${BENCH_SLICE}" \
    --unit="smallquery-bench-$$" \
    -p "AllowedCPUs=${BENCH_CPU}" \
    -p "User=$(id -un)" \
    -p "Group=$(id -gn)" \
    -p "WorkingDirectory=${PWD}" \
    -- setarch -R taskset -c "${BENCH_CPU}" perf stat -e "${events}" -- "$@"
