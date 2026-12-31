#!/bin/sh
# Install as PREVIEW/bin/omp beside a preview with one pinned OMP image.
set -eu
bin=$(CDPATH='' cd -P "$(dirname "$0")" && pwd)
guard="$bin/../omp-blood-privacy"
installed="$HOME/.local/share/omp-blood-privacy"
export OMP_BIN="$bin/omp" PATH="$bin:$PATH"

pinned_image() {
    if [ "$#" -ne 1 ] || [ ! -f "$1" ]; then
        echo 'Expected one pinned OMP image in the preview.' >&2
        exit 1
    fi
    printf '%s\n' "${1##*/}"
}

image=$(pinned_image "$guard"/originals/omp-*)
# New shell tabs may run the installed agent with the preview's OMP_BIN.
# Let the matching guard validate its own kernel marker and session.
case "${OMP_BLOOD_RUN:-}" in
    "$installed"/run/session-*) guard=$installed ;;
esac
# The shared OMP daemon does not inherit this chat's guard or tool socket.
if [ -n "${OMP_BLOOD_RUN:-}" ] && { [ "${1:-}" = "--print" ] || [ "${1:-} ${2:-}" = "--mode rpc" ]; }; then
    export PI_CONFIG_FILES="${PI_CONFIG_FILES:+$PI_CONFIG_FILES:}$bin/blood-omp.yml"
fi
exec /usr/bin/python3 -I "$guard/guard.py" "$image" "$@"
