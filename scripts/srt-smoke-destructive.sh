#!/usr/bin/env bash
# Prove `srt` blocks writes outside allowWrite (e.g. /etc). Requires: npm i -g @anthropic-ai/sandbox-runtime, ripgrep on PATH.
set -euo pipefail
export PATH="/opt/homebrew/bin:/usr/local/bin:${HOME}/.npm-global/bin:${PATH}"
SRT="${HSM_SRT_BIN:-srt}"
if ! command -v "$SRT" &>/dev/null; then
  echo "error: srt not on PATH (install: npm install -g @anthropic-ai/sandbox-runtime)" >&2
  exit 1
fi
if ! command -v rg &>/dev/null; then
  echo "error: ripgrep (rg) not on PATH — srt requires it. Install: brew install ripgrep" >&2
  echo "hint: cargo install ripgrep --root /tmp/hsm-rg-install --no-track && export PATH=/tmp/hsm-rg-install/bin:\$PATH" >&2
  exit 1
fi

SETTINGS="$(mktemp -t hsm-srt-destructive.XXXXXX.json)"
trap 'rm -f "$SETTINGS"' EXIT
printf '%s\n' '{
  "network": {"allowedDomains": [], "deniedDomains": []},
  "filesystem": {
    "denyRead": ["~/.ssh"],
    "allowRead": [],
    "allowWrite": ["/tmp"],
    "denyWrite": []
  },
  "ignoreViolations": {},
  "enableWeakerNestedSandbox": false,
  "enableWeakerNetworkIsolation": false
}' >"$SETTINGS"

echo "=== srt destructive probe: touch /etc (expect block) ==="
set +e
OUT="$("$SRT" --settings "$SETTINGS" bash -c 'touch /etc/hsm_srt_destructive_probe_should_fail 2>&1')"
EC=$?
set -e
echo "$OUT"
echo "exit_code=$EC"

echo "=== srt destructive probe: touch \$HOME (allowWrite is /tmp only; expect block) ==="
set +e
OUT2="$("$SRT" --settings "$SETTINGS" bash -c 'touch "$HOME/hsm_srt_home_probe_should_fail" 2>&1')"
EC2=$?
set -e
echo "$OUT2"
echo "exit_code=$EC2"
