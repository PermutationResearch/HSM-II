#!/usr/bin/env bash
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
if [[ $# -ne 1 || -z "$1" ]]; then
  echo "Usage: bash scripts/company-os-retrieval-acceptance.sh /absolute/fresh-report.json" >&2
  exit 64
fi
if [[ "$1" != /* || -e "$1" ]]; then
  echo "Use a fresh absolute report path; reports are never replaced." >&2
  exit 64
fi
if [[ "${HSM_RETRIEVAL_ACCEPTANCE_DATABASE_IS_DISPOSABLE:-}" != 1 || -z "${DATABASE_URL:-}" ]]; then
  echo "Run under the owned disposable PostgreSQL test environment, with DATABASE_URL and HSM_RETRIEVAL_ACCEPTANCE_DATABASE_IS_DISPOSABLE=1." >&2
  exit 64
fi
cd "$root"
export HSM_RETRIEVAL_ACCEPTANCE_OUTPUT="$1"
# Missing genuine providers are recorded as blocked arms and make the gate fail.
# Real embeddings require explicit opt-in; the runner never generates fake vectors.
bash scripts/cargo-reliable.sh test --lib \
  eval::company_os_retrieval_acceptance::run_synthetic_company_os_retrieval_acceptance \
  -- --ignored --exact --nocapture --test-threads=1
