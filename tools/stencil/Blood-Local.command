#!/bin/sh
# Direct network access for Terminal and descendants is limited to local IPC.
set -eu
umask 077
app="$HOME/Applications/Blood Terminal.app"
bin="$app/Contents/MacOS"
test -x "$bin/bterm" || { echo "Blood Terminal is missing" >&2; exit 1; }
/usr/bin/codesign --verify --deep --strict "$app"
# Use separate control sockets so this launch cannot attach to an existing
# general-purpose Terminal or Keep process.
export HSM_TERM_DIR="$HOME/.local/state/blood-local"
export HSM_KEEP_DIR="$HOME/.local/state/keep-local"
export BLOOD_CALLS=off BLOOD_OFFLINE=1 BLOOD_TOOLCHAIN_AUTO=0
export OTEL_SDK_DISABLED=true PI_AUTO_QA=0 PI_AUTO_QA_PUSH=0 PI_PERF_SAMPLING=0
unset OTEL_EXPORTER_OTLP_ENDPOINT OTEL_EXPORTER_OTLP_TRACES_ENDPOINT
unset BLOOD_KNOWLEDGE_URL BLOOD_OMP_OPTIMIZE BLOOD_ROAM_NODE BLOOD_ROAM_DIR
unset NODE_OPTIONS NODE_V8_COVERAGE NODE_DEBUG
export PATH="/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin:$HOME/.local/bin"
exec /usr/bin/sandbox-exec -p '(version 1)
(allow default)
(deny network*)
(allow network* (local unix-socket) (remote unix-socket))
(deny mach-lookup (global-name "com.apple.mDNSResponder"))' "$bin/bterm" "$@"
