#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

echo 'causal: provider broker grant, credential, model, isolation, and failure boundaries'
bash "$ROOT/scripts/company-os-provider-broker.test.sh"

echo 'causal: Company OS authorization, policy, admission, receipt, and settlement boundaries'
(
  cd "$ROOT/external/company-os-desktop"
  RUSTC_WRAPPER= cargo test -p zeron-harness --lib
)

echo 'causal: ACP execution, refusal, interruption, and persistent-session behavior'
(
  cd "$ROOT/external/company-os-desktop"
  RUSTC_WRAPPER= cargo test -p zeron-harness --test acp
)

echo 'supporting contract (wiring evidence, not causal evidence)'
node "$ROOT/scripts/runtime-composition-contract.test.mjs"

echo 'Company OS -> OMP -> Codex causal verification passed'
