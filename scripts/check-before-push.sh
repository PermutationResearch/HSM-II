#!/bin/sh
# The commit hooks over everything this branch changed, plus checks too slow
# for every commit. .githooks/pre-push runs it; run it by hand any time:
#
#   bash scripts/check-before-push.sh          # hooks + secrets + golden trajectories + ontology checks + TypeScript typechecks
#   bash scripts/check-before-push.sh --rust   # also cargo check --lib (gated)
#
# HSM_PUSH_BASE overrides the comparison base (default origin/main).

run_rust=0
for argument do
  case "$argument" in
    --rust) run_rust=1 ;;
    *) printf 'check-before-push: unknown argument %s\n' "$argument" >&2; exit 2 ;;
  esac
done

root=$(git rev-parse --show-toplevel) || exit 1
cd "$root" || exit 1

base_ref=${HSM_PUSH_BASE:-origin/main}
base=$(git merge-base HEAD "$base_ref") || {
  printf 'check-before-push: no merge-base between HEAD and %s\n' "$base_ref" >&2
  exit 1
}

status=0
step() { printf '\n== %s\n' "$1"; }

step "pre-commit hooks on files changed since $base_ref"
sh scripts/check-before-commit.sh --range "$base" || status=1

step "gitleaks on commits since $base_ref"
gitleaks git --log-opts="$base..HEAD" --redact --no-banner || status=1

if [ -n "$(git diff --name-only "$base" HEAD -- web/company-console)" ]; then
  step "console typecheck (tsc --noEmit)"
  (cd web/company-console && node node_modules/typescript/bin/tsc --noEmit) || status=1
fi

step "golden trajectory replay (offline, eval-packs/golden)"
# Recorded tool trajectories against their golden packs: no network, no model
# calls. Needs PyYAML and httpx; a linked worktree reuses the main checkout's venv.
common_root=$(dirname "$(git rev-parse --path-format=absolute --git-common-dir)")
meta_python=
for candidate in "${HSM_META_HARNESS_PYTHON:-}" "$root/.venv-meta-harness/bin/python3" \
  "$common_root/.venv-meta-harness/bin/python3" python3; do
  [ -n "$candidate" ] || continue
  if "$candidate" -c 'import yaml, httpx' >/dev/null 2>&1; then
    meta_python=$candidate
    break
  fi
done
if [ -z "$meta_python" ]; then
  printf 'No Python with PyYAML and httpx. Install: python3 -m venv .venv-meta-harness && .venv-meta-harness/bin/pip install -r scripts/meta-harness/requirements.txt\n' >&2
  status=1
else
  "$meta_python" scripts/meta-harness/replay_golden_trajectories.py || status=1
fi

if [ -n "$(git diff --name-only "$base" HEAD -- docs/company-os/hsm-ii-*-v1.* docs/company-os/eval-pack-and-scoring-contract.md \
  scripts/ontology scripts/company-os-failure-report.mjs scripts/company-os-failure-report.test.mjs \
  tests/fixtures/memory_export.jsonld scripts/meta-harness/failure_taxonomy.py crates/company-os-run-diagnostics/src/lib.rs \
  src/company_os/self_improvement.rs src/company_os/trace2skill_bridge.rs src/company_os/native_api.rs \
  src/personal/enhanced_agent.rs)" ]; then
  step "ontology: SHACL shapes and failure class mappings"
  node --test scripts/company-os-failure-report.test.mjs || status=1
  if command -v uv >/dev/null 2>&1; then
    uv run scripts/ontology/validate_jsonld.py || status=1
  else
    printf 'uv is missing, so the SHACL checks cannot run. Install: brew install uv\n' >&2
    status=1
  fi
fi

for service_dir in services/*/; do
  service=${service_dir%/}
  [ -f "$service/tsconfig.json" ] || continue
  [ -n "$(git diff --name-only "$base" HEAD -- "$service")" ] || continue
  step "$service typecheck (tsc --noEmit)"
  if [ ! -f "$service/node_modules/typescript/bin/tsc" ]; then
    printf '%s has no node_modules. Install it: npm --prefix %s ci\n' "$service" "$service" >&2
    status=1
    continue
  fi
  (cd "$service" && node node_modules/typescript/bin/tsc --noEmit) || status=1
done

if [ "$run_rust" = 1 ]; then
  step "cargo check --lib"
  # One Rust build at a time, and only with 4 GiB free: concurrent builds have
  # pushed swap onto / and wedged every session on this machine.
  free_kib=$(df -k / | awk 'NR == 2 { print $4 }')
  if pgrep -f 'rustc --crate-name' >/dev/null 2>&1; then
    printf 'Skipped: another Rust build is running. Re-run when it finishes.\n' >&2
    status=1
  elif [ "$free_kib" -lt 4194304 ]; then
    printf 'Skipped: %s MiB free on /, need 4096.\n' "$((free_kib / 1024))" >&2
    status=1
  else
    CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-2} bash scripts/cargo-reliable.sh check --lib || status=1
  fi
fi

if [ "$status" -ne 0 ]; then
  printf '\ncheck-before-push: FAILED (see above)\n' >&2
else
  printf '\ncheck-before-push: all checks passed\n'
fi
exit "$status"
