#!/usr/bin/env bash
# linux-benchmark-setup.sh [CPU]: prepare one CPU, 2 by default, for benchmarks with little noise.
# Needs sudo.
#
# The CPU and its SMT sibling have to be isolated from the scheduler at boot. If they are not, this
# writes that into the configuration of GRUB and exits with status 2: reboot, then run it again. It
# then takes the sibling offline, sets the performance governor and turns boost off, all of which
# linux-benchmark-teardown.sh undoes, as does a boot.
#
# On a chip whose dies have unlike L3 caches, as AMD's X3D, the CPU chooses the die. Prefer the
# larger cache, unless the change to measure is about cache behaviour.

# shellcheck source=scripts/linux-benchmark-common.sh
. "$(dirname "$0")/linux-benchmark-common.sh"

cpu=${1:-2}
[[ ${cpu} =~ ^[0-9]+$ && -d ${SYS_CPU}/cpu${cpu} ]] || die "no CPU ${cpu}; usage: $0 [CPU]"
[[ ${cpu} -ne 0 ]] || warn "cpu0 has work of the kernel that no other CPU takes over; prefer another one"
[[ ! -e ${STATE_FILE} ]] || die "set up already; run linux-benchmark-teardown.sh first"
need_tools cpupower taskset setarch perf
offline=$(cat "${SYS_CPU}/offline")
[[ -z ${offline} ]] || die "bring the CPUs ${offline} online first: an offline CPU does not tell its sibling"

mapfile -t core < <(core_of "${cpu}")
if ! lists_all isolated "${core[@]}"; then
    cpus=$(IFS=,; echo "${core[*]}")
    parameters="isolcpus=domain,managed_irq,${cpus} nohz_full=${cpus} rcu_nocbs=${cpus}"
    [[ -d ${BOOT_ISOLATION_FILE%/*} ]] || die "no GRUB here: have your boot loader pass '${parameters}' to the kernel"
    need_tools update-grub
    write_root "${BOOT_ISOLATION_FILE}" <<EOF
# Written by scripts/linux-benchmark-setup.sh of bigquerysql. To undo it, run
# scripts/linux-benchmark-teardown.sh --revert-isolation-at-boot and reboot.
GRUB_CMDLINE_LINUX_DEFAULT="\$GRUB_CMDLINE_LINUX_DEFAULT ${parameters}"
EOF
    root update-grub
    echo "REBOOT, then run this again: ${BOOT_ISOLATION_FILE} isolates the CPUs ${cpus} from the next boot on."
    exit 2
fi
lists_all nohz_full "${core[@]}" || warn "cpu${cpu} is not in nohz_full, so the timer still interrupts it"

boost=${SYS_CPU}/cpufreq/boost off=0
[[ -e ${boost} ]] || boost=${SYS_CPU}/intel_pstate/no_turbo off=1
settings=("${SYS_CPU}"/cpu*/cpufreq/{scaling_governor,energy_performance_preference})
if [[ -e ${boost} ]]; then settings+=("${boost}"); else warn "no control of boost: the clock will vary"; fi

# Written before the first change: each line is a file and what it held. An offline CPU has no governor,
# so its return comes first.
{
    echo "cpu ${cpu}"
    for sibling in "${core[@]}"; do
        [[ ${sibling} -eq ${cpu} ]] || echo "${SYS_CPU}/cpu${sibling}/online 1"
    done
    for file in "${settings[@]}"; do
        [[ ! -e ${file} ]] || echo "${file} $(cat "${file}")"
    done
} | write_root "${STATE_FILE}"

root cpupower frequency-set -g performance >/dev/null
for file in "${SYS_CPU}"/cpu*/cpufreq/energy_performance_preference; do
    [[ ! -e ${file} ]] || write_root "${file}" <<<performance
done
[[ ! -e ${boost} ]] || write_root "${boost}" <<<"${off}"
for sibling in "${core[@]}"; do
    [[ ${sibling} -eq ${cpu} ]] || write_root "${SYS_CPU}/cpu${sibling}/online" <<<0
done
echo "cpu${cpu} is ready, with $(cat "${SYS_CPU}/cpu${cpu}/cache/index3/size") of L3: scripts/linux-benchmark-run.sh COMMAND"
