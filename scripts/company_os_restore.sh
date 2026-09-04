#!/usr/bin/env bash
# Restore a canonical Company OS role graph and plain SQL dump into an empty DB.
#
# Compatibility surface only. The emptiness and role-conflict guards, the role
# verification, and the ordering that makes a restore refuse rather than
# half-apply live in crates/company-os-db-cli. Restore is approval-gated and
# keyed-idempotent in the command registry: the shell `--yes` flag was accepted
# and discarded, so an operator confirmation is now a ledger-verified approval
# bound to this exact input, and a caller-supplied idempotency key claims the
# run so two concurrent restores cannot both proceed.
#
# Usage:
#   HSM_COMMAND_APPROVAL_ID=<uuid> HSM_COMMAND_IDEMPOTENCY_KEY=<key> \
#     bash scripts/company_os_restore.sh --input backup.sql --target "$URL"
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"
exec cargo run --quiet -p company-os-command-runner -- dispatch \
  --legacy-path scripts/company_os_restore.sh -- restore "$@"
