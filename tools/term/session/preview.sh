#!/bin/sh
# Install next to the preview bundle and its guarded bin/ wrappers.
set -eu
umask 077
p=$(CDPATH='' cd -P "$(dirname "$0")" && pwd)
app="$p/Blood Chat 59.app"
bin="$app/Contents/MacOS"
root=${BLOOD_CHAT_HOME:-"$HOME/.cache/bterm-pr297-omp"}
project=${BLOOD_CHAT_PROJECT:-"$HOME/surface-public"}
[ -d "$project" ] || project=$HOME
export PATH="$p/bin:$HOME/.local/bin:$PATH"
export CODE_AGENT_BIN="$p/bin/blood-agent" OMP_BIN="$p/bin/omp"
export HSM_TERM_DIR="$root/terminal" HSM_KEEP_DIR="$root/keep"
unset HSM_TERM_SOCKET
mkdir -p "$HSM_TERM_DIR" "$HSM_KEEP_DIR"

case ${1:-open} in
    open)
        # Explicit commands suppress both kept-process discovery and layout restore.
        # Use one on an empty profile only. Reuse the app if already running.
        if [ -S "$HSM_TERM_DIR/control.sock" ] && "$bin/bterm" ctl ls >/dev/null 2>&1; then
            exec open "$app"
        fi
        set --
        live=$("$bin/keep" list --json)
        if [ "$live" = '[]' ] && [ ! -s "$HSM_TERM_DIR/layout.json" ]; then
            set -- --cmd "$CODE_AGENT_BIN"
        fi
        set -- --cols 144 --rows 40 --dir "$project" "$@"
        if [ -r "$HOME/.config/bterm/omp.toml" ]; then
            set -- --config "$HOME/.config/bterm/omp.toml" "$@"
        fi
        # LaunchServices needs explicit values for the new native process.
        exec open -n --env "BLOOD_OMP_OPTIMIZE=${BLOOD_OMP_OPTIMIZE:-1}" --env "BLOOD_OMP_TOOL_POLICY=${BLOOD_OMP_TOOL_POLICY:-auto}" \
            --env "BTERM_CHAT_WINDOW=1" --env "CODE_AGENT_BIN=$CODE_AGENT_BIN" --env "OMP_BIN=$OMP_BIN" \
            --env "HSM_TERM_DIR=$HSM_TERM_DIR" --env "HSM_KEEP_DIR=$HSM_KEEP_DIR" \
            --env "PATH=$PATH" "$app" --args "$@"
        ;;
    status) exec "$bin/keep" list ;;
    sessions) exec "$bin/bterm" ctl session list ;;
    reopen) exec "$bin/bterm" ctl reopen ;;
    new) exec "$bin/bterm" ctl new-tab --dir "$project" -- "$CODE_AGENT_BIN" ;;
    resume) exec "$bin/bterm" ctl new-tab --dir "$project" -- "$CODE_AGENT_BIN" --resume last ;;
    detach) exec "$bin/bterm" ctl quit ;;
    pair)
        if [ "$#" != 2 ]; then echo "Use pair HOST:PORT on a trusted network." >&2; exit 2; fi
        case "$2" in
            ''|0.0.0.0:*|:*|'[::]:'*|'*:'*) echo 'Choose a specific address.' >&2; exit 2 ;;
        esac
        exec "$bin/keep" serve --pair --listen "$2"
        ;;
    devices) exec "$bin/keep" mobile devices ;;
    revoke)
        [ "$#" = 2 ] && [ -n "$2" ] || exit 2
        exec "$bin/keep" mobile revoke "$2"
        ;;
    *) echo 'Use open, status, sessions, new, resume, reopen, detach, pair HOST:PORT, devices or revoke ID.' >&2; exit 2 ;;
esac
