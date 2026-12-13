#!/usr/bin/env bash
# Use a disposable local PostgreSQL test administrator and a local Qwen2 base.
# The Rust workflow creates an isolated SQLx database and two temporary adapters.
set -euo pipefail
cd "$(dirname "$0")/.."
: "${DATABASE_URL:?Set DATABASE_URL for the local SQLx test server}"
: "${HSM_BRAIN_PROOF_BASE:?Set HSM_BRAIN_PROOF_BASE to a local Qwen2 directory}"
: "${HSM_COMPANY_MODEL_RELEASE_PYTHON:?Set the absolute path of Python with MLX and mlx-lm 0.29.1}"
export HSM_BRAIN_PROOF_BASE HSM_COMPANY_MODEL_RELEASE_PYTHON
export HSM_COMPANY_MODEL_RELEASE_RUNNER="$PWD/scripts/meta-harness/company_os_local_lora.py"
export HF_HUB_OFFLINE=1 HF_HUB_DISABLE_TELEMETRY=1
# The SQL retrieval and coaching fixture must not contact ambient model servers.
export HSM_REPUTATION_ENABLED=0 HSM_MEMORY_EMBED_ENABLED=0
test -x /usr/bin/sandbox-exec || { echo "The MLX proof requires macOS sandbox-exec" >&2; exit 1; }
test -x "$HSM_COMPANY_MODEL_RELEASE_PYTHON"
test -d "$HSM_BRAIN_PROOF_BASE"
python3 -B -m unittest discover -s scripts/meta-harness -p test_company_os_local_lora.py
bash scripts/cargo-reliable.sh test --lib --locked --offline company_brain_maintenance_workflow -- --nocapture
