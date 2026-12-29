#!/usr/bin/env bash
# Prepare a quiet CPU; teardown restores the recorded state. Always run A/A.

set -e -u -o pipefail

SCRIPT_DIR=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
# shellcheck source=scripts/linux-benchmark-common.sh
. "${SCRIPT_DIR}/linux-benchmark-common.sh"

usage() {
    cat <<EOF
Usage: ${0##*/} [--cpu N]

Prepares this machine for low-noise benchmarking. Needs root (via sudo).

The benchmark CPU must be isolated at boot (isolcpus=). When it is not, setup
installs the boot configuration and exits 2 for a reboot (see below).
linux-benchmark-run.sh needs no root.

  --cpu N   Pin benchmarking to CPU N (default: ${BENCH_CPU}; also \$BENCH_CPU).

Choosing N: on a chip with asymmetric L3 (AMD X3D) it picks a die, and this
script prints which one and its cache size. Prefer the larger cache, except
when the absolute number is the point or the change under test is itself about
cache behaviour.

Exit status 2 means the boot configuration was installed and a REBOOT is
required before benchmarking; nothing else was changed.

Undo with linux-benchmark-teardown.sh (add --revert-isolation-at-boot to also
remove the GRUB drop-in). Nothing except that drop-in survives a reboot.
EOF
}

while [[ $# -gt 0 ]]; do
    case $1 in
    --cpu)
        [[ $# -ge 2 ]] || die "--cpu needs a value"
        BENCH_CPU=$2
        shift 2
        ;;
    -h | --help)
        usage
        exit 0
        ;;
    *) die "unknown argument: $1 (try --help)" ;;
    esac
done

[[ ${BENCH_CPU} =~ ^[0-9]+$ ]] || die "--cpu takes a number, got: ${BENCH_CPU}"
[[ -d ${SYS_CPU}/cpu${BENCH_CPU} ]] ||
    die "cpu${BENCH_CPU} does not exist here (this machine has $(nproc --all) CPUs). Pass --cpu N."
[[ ${BENCH_CPU} -ne 0 ]] || warn "cpu0 carries kernel work that cannot be moved off it; prefer another CPU"

need_tool cpupower linux-tools-common
need_tool taskset util-linux
need_tool setarch util-linux
need_tool perf linux-perf
check_tools

if [[ -e ${STATE_FILE} ]]; then
    die "${STATE_FILE} exists — setup already ran. Run linux-benchmark-teardown.sh first."
fi

siblings=$(siblings_of "${BENCH_CPU}")
isolated=$(isolated_cpus)

# shellcheck disable=SC2086  # siblings is a deliberate word-split list
if ! cpus_all_in "${isolated}" "${BENCH_CPU}" ${siblings}; then
    # Offline CPUs hide topology needed to isolate both SMT siblings.
    offline_now=$(cat "${SYS_CPU}/offline" 2>/dev/null || true)
    [[ -z ${offline_now} ]] ||
        die "cpu(s) ${offline_now} are offline, and an offline CPU exposes no topology, so cpu${BENCH_CPU}'s SMT sibling cannot be determined. Run linux-benchmark-teardown.sh first, then re-run this."

    cpu_list=$(printf '%s' "${BENCH_CPU}${siblings:+,}${siblings// /,}")

    need_tool update-grub grub2-common
    check_tools
    [[ -d /etc/default/grub.d ]] ||
        die "no /etc/default/grub.d, so this machine does not boot via GRUB. Add 'isolcpus=domain,managed_irq,${cpu_list} nohz_full=${cpu_list} rcu_nocbs=${cpu_list}' to the kernel command line however your bootloader takes it."

    require_root
    desired=$(boot_isolation_config "${cpu_list}")
    if [[ -e ${BOOT_ISOLATION_FILE} ]] && [[ $(cat "${BOOT_ISOLATION_FILE}") == "${desired}" ]]; then
        info "${BOOT_ISOLATION_FILE} already asks for cpus ${cpu_list}."
    else
        printf '%s\n' "${desired}" | run_root tee "${BOOT_ISOLATION_FILE}" >/dev/null
        run_root chmod 0644 "${BOOT_ISOLATION_FILE}"
        info "wrote ${BOOT_ISOLATION_FILE} (isolcpus, nohz_full, rcu_nocbs for cpus ${cpu_list})"
        run_root update-grub ||
            die "update-grub failed. ${BOOT_ISOLATION_FILE} is written but is not yet in /boot/grub/grub.cfg, so it will not take effect."
        info "ran update-grub"
    fi
    info ""
    info "*** REBOOT REQUIRED ***"
    info "cpu${BENCH_CPU} (and its sibling) will be isolated from the next boot."
    info "Nothing else has been changed — the machine is in its normal state"
    info "until then. Re-run this script after rebooting."
    info ""
    info "To undo: scripts/linux-benchmark-teardown.sh --revert-isolation-at-boot"
    exit 2
fi
# shellcheck disable=SC2086
cpus_all_in "$(nohz_full_cpus)" "${BENCH_CPU}" ${siblings} ||
    warn "cpu${BENCH_CPU} is isolated but not in nohz_full — the 1000 Hz tick still fires on it"

require_root

info "benchmark CPU : cpu${BENCH_CPU}  (L3 $(l3_of "${BENCH_CPU}"), shared with $(l3_shared_by "${BENCH_CPU}"))"
info "SMT siblings  : ${siblings:-none} (will be taken offline)"
info ""

# What teardown restores.
state=$(mktemp)
trap 'rm -f "${state}"' EXIT
printf 'BENCH_CPU=%s\n' "${BENCH_CPU}" >>"${state}"

# Record per-CPU frequency state before offlining makes it unreadable.
record_freq_state() {
    local key=$1 filename=$2 file cpu value
    for file in "${SYS_CPU}"/cpu*/cpufreq/"${filename}"; do
        [[ -e ${file} ]] || continue
        value=$(cat "${file}" 2>/dev/null) || continue
        [[ -n ${value} ]] || continue
        cpu=${file#"${SYS_CPU}"/cpu}
        cpu=${cpu%%/*}
        printf '%s:%s=%s\n' "${key}" "${cpu}" "${value}"
    done
}
record_freq_state GOV scaling_governor >>"${state}"
record_freq_state EPP energy_performance_preference >>"${state}"

offlined=()
for sib in ${siblings}; do
    online_file="${SYS_CPU}/cpu${sib}/online"
    if [[ ! -w ${online_file} ]] && [[ ! -e ${online_file} ]]; then
        warn "cpu${sib} cannot be taken offline (no ${online_file}); SMT contention remains"
        continue
    fi
    if [[ $(cat "${online_file}") == "0" ]]; then
        info "cpu${sib} already offline"
        continue
    fi
    write_sysfs 0 "${online_file}"
    offlined+=("${sib}")
    info "cpu${sib} offline"
done
printf 'OFFLINED=%s\n' "${offlined[*]-}" >>"${state}"

run_root cpupower frequency-set -g performance >/dev/null ||
    die "could not set the performance governor (is it in scaling_available_governors?)"
info "governor: performance"

epp_set=0
for epp_file in "${SYS_CPU}"/cpu*/cpufreq/energy_performance_preference; do
    [[ -e ${epp_file} ]] || continue
    if write_sysfs performance "${epp_file}" 2>/dev/null; then
        epp_set=1
    fi
done
[[ ${epp_set} -eq 1 ]] && info "energy_performance_preference: performance"

if [[ -e ${SYS_CPU}/cpufreq/boost ]]; then
    printf 'BOOST_FILE=%s\nBOOST_PREV=%s\n' \
        "${SYS_CPU}/cpufreq/boost" "$(cat "${SYS_CPU}/cpufreq/boost")" >>"${state}"
    write_sysfs 0 "${SYS_CPU}/cpufreq/boost"
    info "boost: off"
elif [[ -e ${SYS_CPU}/intel_pstate/no_turbo ]]; then
    printf 'BOOST_FILE=%s\nBOOST_PREV=%s\n' \
        "${SYS_CPU}/intel_pstate/no_turbo" "$(cat "${SYS_CPU}/intel_pstate/no_turbo")" >>"${state}"
    write_sysfs 1 "${SYS_CPU}/intel_pstate/no_turbo"
    info "turbo: off"
else
    warn "no boost/turbo control found — frequency will be less deterministic"
fi

run_root cp "${state}" "${STATE_FILE}"
run_root chmod 0644 "${STATE_FILE}"

info ""
info "Setup complete. Benchmark with:"
info "    scripts/linux-benchmark-run.sh <command>"
info "Undo with:"
info "    scripts/linux-benchmark-teardown.sh"
