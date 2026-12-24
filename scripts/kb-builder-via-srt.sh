#!/usr/bin/env bash
# Run kb_builder in the build sandbox with no network (see scripts/srt-run.sh).
#
# Usage: bash scripts/kb-builder-via-srt.sh [ARGS...]
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd -P)"
cd "$ROOT"

KB_DIR="${HSM_KB_DIR:-$ROOT/kb}"
CF_DIR="${HSM_COMPANY_FILES_DIR:-$ROOT/company-files}"
export HSM_SRT_ALLOWED_DOMAINS=""
export HSM_SRT_EXTRA_ALLOW_WRITE="${KB_DIR},${CF_DIR},${CARGO_TARGET_DIR:-$ROOT/target}"

exec bash scripts/srt-run.sh cargo run --bin kb_builder -- "$@"
