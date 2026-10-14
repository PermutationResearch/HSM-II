#!/usr/bin/env bash
# Offline adapter acceptance; no customer database, Graph, or live Company OS calls.
set -euo pipefail

MAILOPS_PROOF_ROOT="${MAILOPS_PROOF_ROOT:-$HOME/Library/Application Support/GestionVeloraMailOps}"
if [[ ! -f "$MAILOPS_PROOF_ROOT/velora_mailops/tests/test_company_os_maintenance.py" ]]; then
  echo "FAIL canonical maintenance adapter/tests are missing from the MailOps checkout" >&2
  exit 2
fi
export PYTHONDONTWRITEBYTECODE=1
export PYTHONPATH="$MAILOPS_PROOF_ROOT${PYTHONPATH:+:$PYTHONPATH}"
cd "$MAILOPS_PROOF_ROOT"
python3 -m unittest \
  velora_mailops.tests.test_company_os_maintenance \
  velora_mailops.tests.test_mail_sync \
  velora_mailops.tests.test_approval_and_crm_settlement -v
