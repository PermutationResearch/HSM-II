#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
fixture="$(mktemp -d "${TMPDIR:-/tmp}/company-os-launcher-test.XXXXXX")"

cleanup() {
  rm -rf -- "$fixture"
}
trap cleanup EXIT

mkdir -p "$fixture/bin" "$fixture/Company OS.app/Contents/MacOS"

cat >"$fixture/bin/curl" <<'SH'
#!/usr/bin/env bash
url="${!#}"
if [[ "${HSM_TEST_API_ONLY:-0}" == "1" && "$url" == */api/agent-chat-runtime ]]; then
  exit 1
fi
exit 0
SH

cat >"$fixture/bin/open" <<'SH'
#!/usr/bin/env bash
printf '%s\n' "$*" >>"${HSM_TEST_OPEN_ARGS:?}"
SH

cat >"$fixture/Company OS.app/Contents/MacOS/company-os-desktop" <<'SH'
#!/usr/bin/env bash
exit 0
SH

cat >"$fixture/bin/cargo" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
printf '%s|%s\n' "$PWD" "$*" >>"${HSM_TEST_CARGO_LOG:?}"
mkdir -p "${CARGO_TARGET_DIR:?}/debug"
case " $* " in
  *company-os-desktop*)
    printf '#!/usr/bin/env bash\nexit 0\n' >"$CARGO_TARGET_DIR/debug/company-os-desktop"
    chmod +x "$CARGO_TARGET_DIR/debug/company-os-desktop"
    ;;
  *hsm_console*)
    printf '#!/usr/bin/env bash\nexit 0\n' >"$CARGO_TARGET_DIR/debug/hsm_console"
    chmod +x "$CARGO_TARGET_DIR/debug/hsm_console"
    ;;
esac
SH

cat >"$fixture/source-installer" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
printf '%s|%s|%s\n' \
  "${COMPANY_OS_DESKTOP_BINARY:?}" \
  "${COMPANY_OS_CONSOLE_BINARY:?}" \
  "${COMPANY_OS_USER_APPLICATIONS:?}" >"${HSM_TEST_SOURCE_INSTALLER_ARGS:?}"
app="$COMPANY_OS_USER_APPLICATIONS/Company OS.app"
mkdir -p "$app/Contents/MacOS"
cp "$COMPANY_OS_DESKTOP_BINARY" "$app/Contents/MacOS/company-os-desktop"
SH

chmod +x "$fixture/bin/curl" "$fixture/bin/open" \
  "$fixture/bin/cargo" "$fixture/source-installer" \
  "$fixture/Company OS.app/Contents/MacOS/company-os-desktop"

web_output="$(
  PATH="$fixture/bin:$PATH" \
  HSM_AGENTCHAT_START_POSTGRES=0 \
  HSM_AGENTCHAT_STAY_RESIDENT=0 \
  HSM_AGENTCHAT_PROBE_TIMEOUT_SECS=1 \
  HSM_AGENTCHAT_STACK_LOG="$fixture/web.log" \
  HSM_COMPANY_CONSOLE_PORT=45102 \
  HSM_CONSOLE_PORT=45101 \
  HSM_TEST_OPEN_ARGS="$fixture/web-open.args" \
  "$ROOT/company-os" up
)"
expected_web_url="http://127.0.0.1:45102/workspace/start"
[[ "$web_output" == "company-os: $expected_web_url" ]] || {
  printf 'expected exactly one web URL, got: %s\n' "$web_output" >&2
  exit 1
}
[[ "$(<"$fixture/web-open.args")" == "$expected_web_url" ]] || {
  printf 'web launcher did not open the canonical workspace URL\n' >&2
  exit 1
}

desktop_output="$(
  PATH="$fixture/bin:$PATH" \
  HSM_COMPANY_OS_DESKTOP_APP="$fixture/Company OS.app" \
  HSM_COMPANY_OS_DESKTOP_LOG="$fixture/desktop.log" \
  HSM_COMPANY_CONSOLE_PORT=45202 \
  HSM_CONSOLE_PORT=45201 \
  HSM_TEST_OPEN_ARGS="$fixture/desktop-open.args" \
  "$ROOT/company-os" desktop
)"
expected_desktop_url="http://127.0.0.1:45202/workspace/start"
[[ "$desktop_output" == "company-os: $expected_desktop_url" ]] || {
  printf 'expected exactly one desktop URL, got: %s\n' "$desktop_output" >&2
  exit 1
}
[[ "$(sed -n '1p' "$fixture/desktop-open.args")" == "$fixture/Company OS.app" \
  && "$(sed -n '2p' "$fixture/desktop-open.args")" == "$expected_desktop_url" ]] || {
  printf 'desktop launcher did not focus the exact Company OS.app bundle and open the Workspace\n' >&2
  exit 1
}

api_only_output="$(
  PATH="$fixture/bin:$PATH" \
  HSM_TEST_API_ONLY=1 \
  HSM_COMPANY_OS_DESKTOP_APP="$fixture/Company OS.app" \
  HSM_COMPANY_OS_DESKTOP_LOG="$fixture/desktop-api-only.log" \
  HSM_COMPANY_CONSOLE_PORT=45302 \
  HSM_CONSOLE_PORT=45301 \
  HSM_COMPANY_API_BASE=http://127.0.0.1:45311 \
  HSM_TEST_OPEN_ARGS="$fixture/desktop-api-only-open.args" \
  "$ROOT/company-os" desktop --no-open
)"
expected_api_only_url="http://127.0.0.1:45311/api/company/health"
[[ "$api_only_output" == "company-os: $expected_api_only_url" ]] || {
  printf 'desktop must attach to a healthy API even without the web console, got: %s\n' "$api_only_output" >&2
  exit 1
}

source_applications="$fixture/source-applications"
source_target="$fixture/source-target"
source_output="$(
  PATH="$fixture/bin:$PATH" \
  HSM_COMPANY_OS_DESKTOP_APP="$fixture/missing.app" \
  HSM_COMPANY_OS_DESKTOP_ALLOW_UNSUPPORTED_PLATFORM=1 \
  COMPANY_OS_USER_APPLICATIONS="$source_applications" \
  HSM_COMPANY_OS_DESKTOP_SOURCE_INSTALLER="$fixture/source-installer" \
  HSM_COMPANY_OS_DESKTOP_TARGET_DIR="$source_target" \
  HSM_COMPANY_OS_DESKTOP_LOG="$fixture/source-desktop.log" \
  HSM_COMPANY_CONSOLE_PORT=45402 \
  HSM_CONSOLE_PORT=45401 \
  HSM_TEST_CARGO_LOG="$fixture/cargo.log" \
  HSM_TEST_SOURCE_INSTALLER_ARGS="$fixture/source-installer.args" \
  HSM_TEST_OPEN_ARGS="$fixture/source-open.args" \
  "$ROOT/company-os" desktop
)"
expected_source_url="http://127.0.0.1:45402/workspace/start"
[[ "$source_output" == "company-os: $expected_source_url" ]] || {
  printf 'source desktop launcher must print exactly one workspace URL, got: %s\n' "$source_output" >&2
  exit 1
}
grep -Fq "$ROOT/external/company-os-desktop|build --locked --package company-os-desktop" "$fixture/cargo.log" || {
  printf 'source desktop launcher did not build Zeron in its pinned workspace\n' >&2
  exit 1
}
[[ "$(<"$fixture/source-installer.args")" == "$source_target/debug/company-os-desktop|$source_target/debug/hsm_console|$source_applications" ]] || {
  printf 'source desktop launcher did not package the built Zeron app and managed runtime\n' >&2
  exit 1
}
[[ "$(sed -n '1p' "$fixture/source-open.args")" == "$source_applications/Company OS.app" \
  && "$(sed -n '2p' "$fixture/source-open.args")" == "$expected_source_url" ]] || {
  printf 'source desktop launcher did not open its packaged Zeron app\n' >&2
  exit 1
}

mcp_help_output="$("$ROOT/company-os" mcp --help)"
[[ "$mcp_help_output" == *"Company OS MCP"* \
  && "$mcp_help_output" == *"companyos mcp [COMMAND]"* \
  && "$mcp_help_output" == *"companyos mcp connectors list"* ]] || {
  printf 'public launcher did not forward MCP help to the operator CLI: %s\n' "$mcp_help_output" >&2
  exit 1
}

# Operator verbs reach the operator CLI: its own usage error (exit 2), not the
# launcher's "unknown command". Neither call needs a running host.
set +e
task_output="$("$ROOT/company-os" task bogus 2>&1)"
task_status=$?
run_pause_output="$("$ROOT/company-os" run pause 2>&1)"
set -e
[[ "$task_status" == "2" && "$task_output" == *"task expects list, show"* ]] || {
  printf 'public launcher did not forward task to the operator CLI (%s): %s\n' "$task_status" "$task_output" >&2
  exit 1
}
[[ "$run_pause_output" == *"run pause expects 1 positional argument"* ]] || {
  printf 'public launcher did not forward run pause to the operator CLI: %s\n' "$run_pause_output" >&2
  exit 1
}

# Unknown verbs are the operator CLI's usage error: exit 2 and one JSON line
# on stderr with kind, message, and a help hint.
set +e
unknown_output="$(HSM_AGENTCHAT_STACK_LOG="$fixture/unknown.log" "$ROOT/company-os" unknown 2>&1 >/dev/null)"
unknown_status=$?
set -e
[[ "$unknown_status" == "2" ]] || {
  printf 'unknown public command returned %s, expected 2\n' "$unknown_status" >&2
  exit 1
}
[[ "$unknown_output" == *'"kind":"usage"'* && "$unknown_output" == *'"message":"unknown command unknown"'* ]] || {
  printf 'unknown public command did not use the usage-error contract: %s\n' "$unknown_output" >&2
  exit 1
}

# An unknown option is still the launcher's own failure/log contract.
set +e
option_output="$(HSM_AGENTCHAT_STACK_LOG="$fixture/option.log" "$ROOT/company-os" --bogus 2>&1)"
option_status=$?
set -e
[[ "$option_status" == "2" && "$option_output" == $'company-os failed: unknown option --bogus\nlog: '"$fixture/option.log" ]] || {
  printf 'unknown launcher option did not use the failure/log contract (%s): %s\n' "$option_status" "$option_output" >&2
  exit 1
}

# The operator CLI never hands a verb back to the launcher (no loop).
set +e
COMPANY_OS_FROM_CLI=1 "$ROOT/company-os" unknown >/dev/null 2>&1
loop_status=$?
set -e
[[ "$loop_status" == "2" ]] || {
  printf 'a verb handed back from the operator CLI must fail, got %s\n' "$loop_status" >&2
  exit 1
}

# `stack status` is the canonical spelling of the frozen `status` contract.
set +e
stack_output="$(HSM_AGENTCHAT_STACK_LOG="$fixture/stack.log" HSM_COMPANY_CONSOLE_PORT=45502 HSM_CONSOLE_PORT=45501 "$ROOT/company-os" stack status 2>&1)"
stack_status=$?
legacy_output="$(HSM_AGENTCHAT_STACK_LOG="$fixture/stack.log" HSM_COMPANY_CONSOLE_PORT=45502 HSM_CONSOLE_PORT=45501 "$ROOT/company-os" status 2>&1)"
legacy_status=$?
set -e
[[ "$stack_status" == "$legacy_status" && "$stack_output" == "$legacy_output" ]] || {
  printf 'stack status and status must be the same command (%s/%s): %s | %s\n' "$stack_status" "$legacy_status" "$stack_output" "$legacy_output" >&2
  exit 1
}

# Help never compiles: pack and registry run through cargo, but their help must
# not (a help request once waited in the machine-wide build queue).
help_cargo_log="$fixture/help-cargo.log"
: >"$help_cargo_log"
for verb in pack registry; do
  for flag in --help -h help; do
    set +e
    help_output="$(PATH="$fixture/bin:$PATH" HSM_TEST_CARGO_LOG="$help_cargo_log" CARGO_TARGET_DIR="$fixture/help-target" "$ROOT/company-os" "$verb" "$flag" 2>&1)"
    help_status=$?
    set -e
    [[ "$help_status" == "0" && "$help_output" == "Usage: company-os $verb"* ]] || {
      printf '%s %s did not print static help (%s): %s\n' "$verb" "$flag" "$help_status" "$help_output" >&2
      exit 1
    }
  done
done
[[ ! -s "$help_cargo_log" ]] || {
  printf 'pack/registry help invoked cargo: %s\n' "$(<"$help_cargo_log")" >&2
  exit 1
}

# `stack --help` (anywhere in the stack args) is stack help, not a usage error
# or the AgentChat launcher's own usage.
for args in "stack --help" "stack status --help" "stack -h"; do
  set +e
  # shellcheck disable=SC2086
  stack_help="$("$ROOT/company-os" $args 2>&1)"
  stack_help_status=$?
  set -e
  [[ "$stack_help_status" == "0" && "$stack_help" == "Usage: company-os stack VERB"* ]] || {
    printf '%s did not print stack help (%s): %s\n' "$args" "$stack_help_status" "$stack_help" >&2
    exit 1
  }
done

# --version is the operator CLI's, not an unknown launcher option.
for flag in --version -V; do
  set +e
  version_output="$("$ROOT/company-os" "$flag" 2>&1)"
  version_status=$?
  set -e
  [[ "$version_status" == "0" && "$version_output" =~ ^[0-9]+\.[0-9]+\.[0-9]+ ]] || {
    printf '%s did not print the CLI version (%s): %s\n' "$flag" "$version_status" "$version_output" >&2
    exit 1
  }
done

echo 'Company OS public launcher: PASS'
