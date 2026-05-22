#!/usr/bin/env bash
# Run kb_builder under Anthropic Sandbox Runtime (`srt`).
# Prereq: npm install -g @anthropic-ai/sandbox-runtime  →  `srt` on PATH
#
# Usage (from repo root):
#   bash scripts/kb-builder-via-srt.sh
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

SRT="${HSM_SRT_BIN:-srt}"
if ! command -v "$SRT" &>/dev/null; then
  echo "error: '$SRT' not found. Install: npm install -g @anthropic-ai/sandbox-runtime" >&2
  exit 1
fi

SETTINGS="$(mktemp -t hsm-kb-builder-srt.XXXXXX.json)"
trap 'rm -f "$SETTINGS"' EXIT

ABS_ROOT="$(pwd -P)"
TARGET_DIR="${CARGO_TARGET_DIR:-$ABS_ROOT/target}"
KB_DIR="${HSM_KB_DIR:-$ABS_ROOT/kb}"
CF_DIR="${HSM_COMPANY_FILES_DIR:-$ABS_ROOT/company-files}"

export ABS_ROOT TARGET_DIR KB_DIR CF_DIR SETTINGS
python3 -c '
import json, os
cfg = {
  "network": {"allowedDomains": [], "deniedDomains": []},
  "filesystem": {
    "denyRead": ["~/.ssh", "~/.aws", "~/.gnupg"],
    "allowRead": [],
    "allowWrite": [
      os.environ["ABS_ROOT"],
      os.environ["TARGET_DIR"],
      os.environ["KB_DIR"],
      os.environ["CF_DIR"],
      "/tmp",
    ],
    "denyWrite": [".env", ".env.local", ".git/config"],
  },
  "ignoreViolations": {},
  "enableWeakerNestedSandbox": False,
  "enableWeakerNetworkIsolation": False,
}
open(os.environ["SETTINGS"], "w").write(json.dumps(cfg, indent=2))
'

exec "$SRT" --settings "$SETTINGS" cargo run --bin kb_builder -- "$@"
