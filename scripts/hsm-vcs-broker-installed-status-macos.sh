#!/bin/bash
set -euo pipefail

[[ "$(uname -s)" == "Darwin" ]] || {
  echo "macOS is required" >&2
  exit 69
}
[[ "$(id -u)" -eq 0 ]] || {
  echo "root is required to inspect private broker state" >&2
  exit 77
}

broker_user="_hsm_vcs_broker"
service_root="/Library/Application Support/HSM/VcsBroker"

/usr/bin/id "$broker_user"

for item in \
  "$service_root" \
  "$service_root/config" \
  "$service_root/secrets" \
  "$service_root/vault" \
  "$service_root/vault/repositories" \
  "$service_root/vault/staging" \
  "$service_root/vault/published" \
  "$service_root/vault/rewinds" \
  "$service_root/vault/executables" \
  "$service_root/run" \
  "$service_root/config/broker.json" \
  "$service_root/secrets/database-url" \
  "$service_root/run/broker.sock" \
  "/usr/local/libexec/hsm-vcs-broker" \
  "/usr/local/libexec/hsm-vcs-broker-jj-source" \
  "/usr/local/libexec/hsm-vcs-broker-launch" \
  "/Library/LaunchDaemons/com.hsm.vcs-broker.plist"
do
  if [[ -e "$item" || -S "$item" ]]; then
    /usr/bin/stat -f '%N|type=%HT|mode=%Lp|uid=%u|gid=%g|dev=%d|ino=%i|bytes=%z' "$item"
  else
    echo "$item|missing"
  fi
done

/bin/launchctl print system/com.hsm-vcs-broker 2>&1 |
  /usr/bin/grep -E 'path =|state =|program =|pid =|runs =|last exit code|last terminating signal' || true
