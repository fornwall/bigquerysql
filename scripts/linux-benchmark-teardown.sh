#!/usr/bin/env bash
# Restore state recorded by linux-benchmark-setup.sh. Safe to repeat.

set -e -u -o pipefail

SCRIPT_DIR=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
# shellcheck source=scripts/linux-benchmark-common.sh
. "${SCRIPT_DIR}/linux-benchmark-common.sh"

usage() {
    cat <<EOF
Usage: ${0##*/} [--force] [--revert-isolation-at-boot]

Reverses linux-benchmark-setup.sh. Needs root (via sudo).

  --revert-isolation-at-boot
            Also remove ${BOOT_ISOLATION_FILE}
            and run update-grub, undoing the boot-time CPU isolation. A REBOOT
            is needed for the removal to take effect.

            Not done by default: the isolation is set up once and meant to
            survive, and teardown is not needed between individual runs.

  --force   Undo without a state file: re-online every offline CPU, restore the
            'powersave' governor and re-enable boost, and revert the systemd
            slice properties. Use only if ${STATE_FILE} was lost, and check the
            result — this restores common defaults, not necessarily *your*
            previous settings.

Rebooting clears runtime settings. Boot-time CPU isolation persists until
removed with --revert-isolation-at-boot and another reboot.
EOF
}

force=0
revert_boot=0
while [[ $# -gt 0 ]]; do
    case $1 in
    --force)
        force=1
        shift
        ;;
    --revert-isolation-at-boot)
        revert_boot=1
        shift
        ;;
    -h | --help)
        usage
        exit 0
        ;;
    *) die "unknown argument: $1 (try --help)" ;;
    esac
done

need_tool cpupower linux-tools-common
need_tool systemctl systemd
check_tools

if [[ ${revert_boot} -eq 1 ]]; then
    if [[ -e ${BOOT_ISOLATION_FILE} ]]; then
        need_tool update-grub grub2-common
        check_tools
        require_root
        run_root rm -f "${BOOT_ISOLATION_FILE}"
        info "removed ${BOOT_ISOLATION_FILE}"
        run_root update-grub ||
            die "update-grub failed. The file is gone but /boot/grub/grub.cfg still carries the parameters, so the isolation is still in effect."
        info "ran update-grub"
        info ""
        info "*** REBOOT REQUIRED *** before the isolated CPUs rejoin the scheduler."
        info ""
    else
        info "${BOOT_ISOLATION_FILE} does not exist; no boot isolation to revert."
    fi
fi

if [[ ! -e ${STATE_FILE} ]] && [[ ${force} -eq 0 ]]; then
    info "nothing to undo: ${STATE_FILE} does not exist."
    info "(if setup ran and the state file was lost, re-run with --force)"
    exit 0
fi

require_root

restore_slices() {
    local slices=("$@")
    for slice in "${slices[@]}"; do
        # `revert` drops the runtime drop-in set by `set-property --runtime`.
        run_root systemctl revert "${slice}" >/dev/null 2>&1 ||
            warn "could not revert properties on ${slice}"
    done
    info "restored ${slices[*]} to unrestricted CPUs"
}

if [[ -e ${STATE_FILE} ]]; then
    # Slices first, so a later failure still leaves the machine un-confined.
    slices_line=$(grep -m1 '^SLICES=' "${STATE_FILE}" | cut -d= -f2- || true)
    if [[ -n ${slices_line} ]]; then
        # shellcheck disable=SC2086  # deliberate split into separate unit names
        restore_slices ${slices_line}
    fi

    boost_file=$(grep -m1 '^BOOST_FILE=' "${STATE_FILE}" | cut -d= -f2- || true)
    boost_prev=$(grep -m1 '^BOOST_PREV=' "${STATE_FILE}" | cut -d= -f2- || true)
    if [[ -n ${boost_file} ]] && [[ -n ${boost_prev} ]] && [[ -e ${boost_file} ]]; then
        write_sysfs "${boost_prev}" "${boost_file}"
        info "restored ${boost_file} = ${boost_prev}"
    fi

    # Online before governors: an offline CPU has no cpufreq to restore into.
    offlined=$(grep -m1 '^OFFLINED=' "${STATE_FILE}" | cut -d= -f2- || true)
    for cpu in ${offlined}; do
        online_file="${SYS_CPU}/cpu${cpu}/online"
        [[ -e ${online_file} ]] || continue
        write_sysfs 1 "${online_file}"
        info "cpu${cpu} back online"
    done

    while IFS= read -r line; do
        cpu=${line#GOV:}
        cpu=${cpu%%=*}
        value=${line#*=}
        gov_file="${SYS_CPU}/cpu${cpu}/cpufreq/scaling_governor"
        [[ -e ${gov_file} ]] || continue
        [[ -n ${value} ]] || continue
        write_sysfs "${value}" "${gov_file}" 2>/dev/null ||
            warn "could not restore governor on cpu${cpu}"
    done < <(grep '^GOV:' "${STATE_FILE}" || true)

    while IFS= read -r line; do
        cpu=${line#EPP:}
        cpu=${cpu%%=*}
        value=${line#*=}
        epp_file="${SYS_CPU}/cpu${cpu}/cpufreq/energy_performance_preference"
        [[ -e ${epp_file} ]] || continue
        [[ -n ${value} ]] || continue
        write_sysfs "${value}" "${epp_file}" 2>/dev/null ||
            warn "could not restore EPP on cpu${cpu}"
    done < <(grep '^EPP:' "${STATE_FILE}" || true)

    info "restored governor and energy_performance_preference"
    run_root rm -f "${STATE_FILE}"
else
    # --force: no record, so restore common defaults and say so loudly.
    warn "no state file — restoring defaults, which may not match your previous settings"
    restore_slices "${BENCH_SLICES[@]}"

    for online_file in "${SYS_CPU}"/cpu*/online; do
        [[ -e ${online_file} ]] || continue
        [[ $(cat "${online_file}") == "0" ]] || continue
        write_sysfs 1 "${online_file}"
        info "${online_file%/online} back online"
    done

    if [[ -e ${SYS_CPU}/cpufreq/boost ]]; then
        write_sysfs 1 "${SYS_CPU}/cpufreq/boost"
    elif [[ -e ${SYS_CPU}/intel_pstate/no_turbo ]]; then
        write_sysfs 0 "${SYS_CPU}/intel_pstate/no_turbo"
    fi
    run_root cpupower frequency-set -g powersave >/dev/null 2>&1 ||
        warn "could not restore the powersave governor"
    info "restored defaults: boost on, powersave governor, all CPUs online"
fi

run_root systemctl stop "${BENCH_SLICE}" >/dev/null 2>&1 || true

info ""
info "Teardown complete."
