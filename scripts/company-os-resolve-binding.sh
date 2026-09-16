#!/usr/bin/env bash
set -euo pipefail

# Compatibility path only. Protected binding selection and validation live in
# the typed credentials adapter; the shared command runner owns the receipt.
ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)"
# shellcheck source=scripts/company-os-command-bootstrap.sh
source "$ROOT/scripts/company-os-command-bootstrap.sh"
cd "$ROOT"
company_os_exec_typed_command scripts/company-os-resolve-binding.sh resolve-binding "$@"
