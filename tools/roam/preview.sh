#!/usr/bin/env bash
# A separate local preview. No installation or system URL handler changes.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
bin="$here/build"
export BLOOD_ROAM_DIR="$here"
export PATH="$bin:$PATH"
if [[ -x "$bin/node" && -z ${BLOOD_ROAM_NODE:-} ]]; then export BLOOD_ROAM_NODE="$bin/node"; fi
node="${BLOOD_ROAM_NODE:-node}"
export HSM_TERM_DIR="${HSM_ROAM_STATE:-$HOME/.local/state/blood-roam}/term"
export HSM_KEEP_DIR="${HSM_ROAM_STATE:-$HOME/.local/state/blood-roam}/keep"

case ${1:-} in
  pair)
    shift
    exec "$node" "$here/pair.mjs" "$@"
    ;;
  test)
    cd "$here"
    export BTERM="$bin/bterm"
    exec "$node" --test --test-timeout=120000 ./*.test.mjs
    ;;
  open|local)
    name=roam
    if [[ $1 == local ]]; then name=roam-local; fi
    if [[ $# -ne 2 || ! $2 =~ ^[a-zA-Z0-9_][a-zA-Z0-9_.-]{0,79}$ ]]; then
      echo 'Expected a local profile name' >&2
      exit 2
    fi
    if "$bin/bterm" ctl ls >/dev/null 2>&1; then
      exec "$bin/bterm" ctl open "bterm://chat/$name/$2"
    fi
    export BLOOD_ROAM_LOOK="$bin/look"
    options=()
    if [[ ${BLOOD_ROAM_HEADLESS:-0} == 1 ]]; then options+=(--headless); fi
    exec "$bin/bterm" ${options[@]+"${options[@]}"} --cmd "exec \"\$BLOOD_ROAM_LOOK\" chat $name --load $2"
    ;;
  *)
    echo 'Usage: preview.sh pair PROFILE SESSION CONVERSATION < device-link | open PROFILE | local SESSION | test' >&2
    exit 2
    ;;
esac
