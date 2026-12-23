#!/usr/bin/env bash
# company-os-device-identity-mirror.sh — let a Keychain-blind local console sign in as this Mac.
#
# A console started outside your login session (detached, background, or
# sandboxed) cannot read the login Keychain, so "Continue on this device"
# fails with "macOS Keychain could not store the Company OS device identity".
# In development the console falls back to a private file. This copies the
# device identity you already authorized from the Keychain into that file
# (mode 0600), then replays the local sign-in to prove it works.
#
# Run it from your own terminal, where the login Keychain is reachable:
#   bash scripts/company-os-device-identity-mirror.sh
set -euo pipefail

service="com.hsmii.company-os.device-identity"
home="${HSM_COMPANY_OS_AUTH_HOME:-$HOME/.hsmii}"
target="$home/company-os-device-identity.json"
console="${COMPANY_OS_CONSOLE_URL:-http://localhost:3050}"

if ! raw="$(/usr/bin/security find-generic-password -s "$service" -a primary -w 2>/dev/null)"; then
  echo "No Company OS device identity in the login Keychain; sign in once from a console started in your login session." >&2
  exit 1
fi

# The key travels on stdin, never in argv where ps could show it.
device_id="$(printf '%s' "$raw" | node -e '
  let s = ""; process.stdin.on("data", (d) => (s += d)).on("end", () => {
    const v = JSON.parse(s);
    const uuid = /^[0-9a-f-]{36}$/i;
    if (v.schema !== "hsm.company_os.device_identity.v1" || !uuid.test(v.deviceId) || !uuid.test(v.humanIdentityId) || !v.privateKeyPkcs8Base64) {
      console.error("Keychain item is not a Company OS device identity"); process.exit(1);
    }
    console.log(v.deviceId);
  });')"

umask 077
mkdir -p "$home"
chmod 700 "$home"
if [[ -f "$target" ]] && [[ "$(cat "$target")" == "$raw" ]]; then
  echo "Already mirrored: device $device_id"
else
  if [[ -e "$target" ]]; then
    stale="$home/company-os-device-identity.stale-$(date +%s).json"
    mv "$target" "$stale"
    echo "Moved the previous file aside: $stale"
  fi
  tmp="$(mktemp "$home/.device-identity.XXXXXX")"
  printf '%s' "$raw" >"$tmp"
  chmod 600 "$tmp"
  mv "$tmp" "$target"
  echo "Mirrored device $device_id to $target"
fi

jar="$(mktemp)"
trap 'rm -f "$jar"' EXIT
curl -sf -m 10 -c "$jar" -o /dev/null -X POST -H 'content-type: application/json' -H "origin: $console" \
  --data '{"mode":"local_device"}' "$console/api/operator-session" \
  || { echo "The console at $console refused local operator sign-in; is it running? Local sign-in needs a console started with HSM_OPERATOR_AUTH_OPEN=1 and no OPERATOR_SECRET; otherwise sign in with the operator key from ${HSM_OPERATOR_SECRET_FILE:-$home/company-os-operator.secret}." >&2; exit 1; }
status="$(curl -s -m 30 -b "$jar" -o "$jar.body" -w '%{http_code}' -X POST -H 'content-type: application/json' \
  -H "origin: $console" --data '{}' "$console/api/human-session")"
if [[ "$status" == "200" ]]; then
  echo "Local sign-in works. Open $console/operator-login and choose Continue on this device."
else
  echo "Local sign-in still fails (HTTP $status): $(cat "$jar.body")" >&2
  rm -f "$jar.body"
  exit 1
fi
rm -f "$jar.body"
