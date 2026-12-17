#!/usr/bin/env bash
# Use a disposable local PostgreSQL test administrator and a local Qwen2 base.
# The Rust workflow creates an isolated SQLx database and two temporary adapters.
set -euo pipefail
cd "$(dirname "$0")/.."
export RUST_MIN_STACK=16777216
export HSM_REPUTATION_ENABLED=0 HSM_MEMORY_EMBED_ENABLED=0 HSM_MEMORY_RERANK_BUILTIN=0
unset HSM_MEMORY_RERANK_URL
export HF_HUB_OFFLINE=1 HF_HUB_DISABLE_TELEMETRY=1
workflow=company_os::training_datasets::brain_proof::company_brain_maintenance_workflow
contracts() {
  python3 -B -m unittest discover -s scripts/meta-harness -p test_company_os_local_lora.py
}
if [[ $# -gt 1 ]]; then echo "Expected at most one proof mode" >&2; exit 2; fi
case "${1:-}" in
  --contracts)
    : "${DATABASE_URL:?Set DATABASE_URL to the disposable PostgreSQL test service}"
    unset HSM_BRAIN_PROOF_BASE
    contracts
    bash scripts/cargo-reliable.sh test --lib --locked "$workflow" -- --exact
    bash scripts/cargo-reliable.sh test --lib --locked company_os::model_releases::evidence::
    bash scripts/cargo-reliable.sh test --lib --locked release_http_tests::
    exit 0
    ;;
  --certify) ;;
  "") : "${DATABASE_URL:?Set DATABASE_URL for the local SQLx test server}" ;;
  *) echo "Expected --certify, --contracts or no mode" >&2; exit 2 ;;
esac
: "${HSM_BRAIN_PROOF_BASE:?Set HSM_BRAIN_PROOF_BASE to a local Qwen2 directory}"
: "${HSM_COMPANY_MODEL_RELEASE_PYTHON:?Set the absolute path of Python with MLX and mlx-lm 0.29.1}"
export HSM_BRAIN_PROOF_BASE HSM_COMPANY_MODEL_RELEASE_PYTHON
export HSM_COMPANY_MODEL_RELEASE_RUNNER="$PWD/scripts/meta-harness/company_os_local_lora.py"
test -x /usr/bin/sandbox-exec || { echo "The MLX proof requires macOS sandbox-exec" >&2; exit 1; }
test -x "$HSM_COMPANY_MODEL_RELEASE_PYTHON"
test -d "$HSM_BRAIN_PROOF_BASE"
if [[ "${1:-}" == --certify ]]; then
  : "${HSM_AGENT_CHAT_MODEL:?Select an installed local Ollama model for the offline browser}"
  for tool in initdb pg_ctl postgres psql node ollama; do
    command -v "$tool" >/dev/null || { echo "Missing $tool" >&2; exit 1; }
  done
  unset DATABASE_URL HSM_COMPANY_OS_DATABASE_URL PGHOSTADDR PGSERVICE PGOPTIONS
  export CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_BUILD_JOBS=1
  bash scripts/cargo-reliable.sh build --locked --offline --example application_kernel_chat_test_server
  bash scripts/company-os-offline.sh --certify
  work=$(mktemp -d /private/tmp/hsm-maintenance.XXXXXXXX)
  cleanup() {
    if [[ -s "$work/db/postmaster.pid" ]]; then
      pg_ctl -D "$work/db" -m fast -w stop || exit 1
    fi
    rm -rf -- "$work"
  }
  trap cleanup EXIT
  trap 'exit 130' INT TERM
  initdb -D "$work/db" -U postgres --auth-local=trust --auth-host=reject --locale=C -E UTF8 >/dev/null
  pg_ctl -D "$work/db" -l "$work/postgres.log" -o "-k $work -c listen_addresses='' -p 5432" -w start
  export PGHOST="$work" PGPORT=5432 PGUSER=postgres PGDATABASE=postgres
  export DATABASE_URL="postgresql://postgres@localhost:5432/postgres?host=$work"
fi
contracts
bash scripts/cargo-reliable.sh test --lib --locked --offline "$workflow" -- --exact --nocapture
