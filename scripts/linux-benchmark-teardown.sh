#!/usr/bin/env bash
# linux-benchmark-teardown.sh [--revert-isolation-at-boot]: restore what linux-benchmark-setup.sh
# changed. Needs sudo. A boot restores it too, except for the isolation of the CPU, which is meant to
# stay: the option removes that from the configuration of GRUB, for the next boot.

# shellcheck source=scripts/linux-benchmark-common.sh
. "$(dirname "$0")/linux-benchmark-common.sh"

case "$*" in
"") ;;
--revert-isolation-at-boot)
    root rm -f "${BOOT_ISOLATION_FILE}"
    root update-grub
    echo "REBOOT to end the isolation"
    ;;
*) die "usage: $0 [--revert-isolation-at-boot]" ;;
esac

if [[ -e ${STATE_FILE} ]]; then
    while read -r file value; do
        [[ ${file} == cpu ]] || write_root "${file}" <<<"${value}" || warn "could not restore ${file}"
    done <"${STATE_FILE}"
    root rm "${STATE_FILE}"
fi
echo "restored"
