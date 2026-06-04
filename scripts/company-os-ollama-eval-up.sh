#!/usr/bin/env bash
# Deprecated alias — use scripts/company-os-harness.sh (same unified Ollama eval profile).
# Kept for muscle memory: company-os-ollama-eval-up.sh → company-os-harness.sh
set -euo pipefail
REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
exec bash "$REPO_ROOT/scripts/company-os-harness.sh" "${1:-up}"
