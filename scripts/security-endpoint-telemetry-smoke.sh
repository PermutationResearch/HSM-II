#!/usr/bin/env bash
# Detect optional endpoint-security telemetry tools and write a Task OS evidence marker.
# This script never installs, starts, stops, or reconfigures endpoint monitors.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

OUTPUT="runs/security/endpoint-telemetry-smoke.json"
REQUIRE=0

while [[ "$#" -gt 0 ]]; do
  case "$1" in
    --output)
      OUTPUT="${2:?missing --output path}"
      shift 2
      ;;
    --require)
      REQUIRE=1
      shift
      ;;
    *)
      echo "usage: bash scripts/security-endpoint-telemetry-smoke.sh [--output PATH] [--require]" >&2
      exit 2
      ;;
  esac
done

UNAME="$(uname -s 2>/dev/null || echo unknown)"
case "$UNAME" in
  Darwin) PLATFORM="darwin" ;;
  Linux) PLATFORM="linux" ;;
  *) PLATFORM="unsupported" ;;
esac

TOOL_ROWS=()
PRIMARY_AVAILABLE=0

json_bool() {
  if [[ "$1" == "1" ]]; then
    printf 'true'
  else
    printf 'false'
  fi
}

add_tool() {
  local id="$1"
  local command_name="$2"
  local role="$3"
  local note="$4"
  local present=0

  if command -v "$command_name" >/dev/null 2>&1; then
    present=1
    if [[ "$role" == "primary" ]]; then
      PRIMARY_AVAILABLE=1
    fi
  fi

  TOOL_ROWS+=("{\"id\":\"$id\",\"command\":\"$command_name\",\"role\":\"$role\",\"present\":$(json_bool "$present"),\"note\":\"$note\"}")
}

case "$PLATFORM" in
  darwin)
    add_tool "osquery" "osqueryi" "primary" "Queryable macOS process/file/network telemetry when event tables are configured."
    add_tool "santa" "santactl" "primary" "Binary authorization and monitoring backed by macOS Endpoint Security."
    add_tool "unified-log" "log" "supplemental" "Native unified logging for app and service diagnostics."
    add_tool "system-extensions" "systemextensionsctl" "supplemental" "Lists installed system extensions, including Endpoint Security clients."
    ;;
  linux)
    add_tool "osquery" "osqueryi" "primary" "Queryable Linux process/file/network telemetry when event tables are configured."
    add_tool "sysmon-for-linux" "sysmon" "primary" "Microsoft Sysmon-style Linux activity logging when installed and configured."
    add_tool "auditd" "auditctl" "primary" "Linux audit capability for syscall and file watch telemetry."
    add_tool "falco" "falco" "primary" "Runtime syscall/eBPF security events when installed with required privileges."
    add_tool "journal" "journalctl" "supplemental" "System service logs useful for correlating task execution."
    ;;
  *)
    add_tool "unsupported-platform" "uname" "supplemental" "Endpoint telemetry smoke currently supports macOS and Linux in this POSIX script."
    ;;
esac

STATUS="missing"
PASSED=1
if [[ "$PRIMARY_AVAILABLE" == "1" ]]; then
  STATUS="available"
elif [[ "$PLATFORM" == "unsupported" ]]; then
  STATUS="unsupported"
fi

if [[ "$REQUIRE" == "1" && "$PRIMARY_AVAILABLE" != "1" ]]; then
  PASSED=0
fi

mkdir -p "$(dirname "$OUTPUT")"
{
  printf '{\n'
  printf '  "schema": "company-os.endpoint-telemetry-smoke.v1",\n'
  printf '  "passed": %s,\n' "$(json_bool "$PASSED")"
  printf '  "generatedAt": "%s",\n' "$(date -u +"%Y-%m-%dT%H:%M:%SZ")"
  printf '  "platform": {"kind": "%s", "uname": "%s"},\n' "$PLATFORM" "$UNAME"
  printf '  "telemetryState": "%s",\n' "$STATUS"
  printf '  "requirePrimary": %s,\n' "$(json_bool "$REQUIRE")"
  printf '  "tools": [\n'
  for i in "${!TOOL_ROWS[@]}"; do
    suffix=","
    if [[ "$i" -eq $((${#TOOL_ROWS[@]} - 1)) ]]; then
      suffix=""
    fi
    printf '    %s%s\n' "${TOOL_ROWS[$i]}" "$suffix"
  done
  printf '  ]\n'
  printf '}\n'
} > "$OUTPUT"

cat "$OUTPUT"

if [[ "$PASSED" != "1" ]]; then
  exit 1
fi
