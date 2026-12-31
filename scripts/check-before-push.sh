#!/bin/sh
# The commit hooks over everything this branch changed, plus checks too slow
# for every commit. .githooks/pre-push runs it; run it by hand any time:
#
#   bash scripts/check-before-push.sh          # hooks + secrets + security review + golden trajectories + contracts + ontology checks + typechecks + touched tests
#   bash scripts/check-before-push.sh --rust   # also cargo check --lib (gated)
#   bash scripts/check-before-push.sh --company-brain   # macOS release verification
#
# HSM_PUSH_BASE overrides the comparison base (default origin/main).
# HSM_PUSH_COMMIT checks another commit than HEAD (the pre-push hook sets it to
# each pushed commit); that commit's own checks then run in a temporary
# worktree of it, because every check below reads the working tree.

run_rust=0
run_brain=0
for argument do
  case "$argument" in
    --rust) run_rust=1 ;;
    --company-brain) run_brain=1 ;;
    *) printf 'check-before-push: unknown argument %s\n' "$argument" >&2; exit 2 ;;
  esac
done

# Git exports GIT_DIR and friends to hooks. The test suites below build scratch
# repositories, and with GIT_DIR inherited their `git init` rewrote this
# repository's shared config (core.bare = true) on 2026-10-17, breaking every
# checkout. Every check here works from the current directory instead.
unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_PREFIX GIT_COMMON_DIR GIT_OBJECT_DIRECTORY \
  GIT_ALTERNATE_OBJECT_DIRECTORIES GIT_NAMESPACE GIT_CEILING_DIRECTORIES

# shellcheck source=scripts/local-tool-path.sh
. "$(dirname "$0")/local-tool-path.sh"
hsm_local_tool_path pre-commit bun

root=$(git rev-parse --show-toplevel) || exit 1
cd "$root" || exit 1

target=${HSM_PUSH_COMMIT:-HEAD}
target_sha=$(git rev-parse --verify --quiet "$target^{commit}") || {
  printf 'check-before-push: %s is not a commit\n' "$target" >&2
  exit 2
}
if [ "$target_sha" != "$(git rev-parse --verify --quiet 'HEAD^{commit}')" ]; then
  scratch=$(mktemp -d "${TMPDIR:-/tmp}/hsm-push-check.XXXXXX") || exit 1
  tree="$scratch/tree"
  links=
  cleanup() {
    for link in $links; do rm -f "$link"; done
    git -C "$root" worktree remove --force "$tree" >/dev/null 2>&1
    rm -rf "$scratch"
  }
  trap cleanup EXIT
  trap 'exit 130' INT TERM
  printf 'check-before-push: %s is not checked out here; checking it in a temporary worktree\n' \
    "$target_sha"
  git worktree add --quiet --detach "$tree" "$target_sha" || exit 1
  if [ ! -f "$tree/scripts/check-before-push.sh" ]; then
    # Same policy as scripts/hooks/git-hook-dispatch.sh for a branch cut
    # before the local check gate.
    printf '%s\n' \
      "check-before-push: $target_sha predates the local check gate, so its push checks are skipped." \
      'check-before-push: Merge origin/main into it to get them. Do not use --no-verify.' >&2
    exit 0
  fi
  # Typechecks and test suites need installed packages, which a fresh worktree
  # lacks. Borrow this checkout's, one package at a time: the console, every
  # service, and every folder with a tracked package.json, so a nested package
  # such as web/research/core/json-runtime is found too.
  packages=$(git -C "$tree" ls-files -- '*package.json' | sed -n 's#/package\.json$##p')
  for package_dir in web/company-console/ services/*/ $packages; do
    package=${package_dir%/}
    if [ -d "$root/$package/node_modules" ] && [ -d "$tree/$package" ] &&
      [ ! -e "$tree/$package/node_modules" ]; then
      ln -s "$root/$package/node_modules" "$tree/$package/node_modules" &&
        links="$links $tree/$package/node_modules"
    fi
  done
  (cd "$tree" && HSM_PUSH_COMMIT='' sh scripts/check-before-push.sh "$@")
  exit $?
fi

base_ref=${HSM_PUSH_BASE:-origin/main}
base=$(git merge-base HEAD "$base_ref") || {
  printf 'check-before-push: no merge-base between HEAD and %s\n' "$base_ref" >&2
  exit 1
}

status=0
step() { printf '\n== %s\n' "$1"; }

step "pre-commit hooks on files changed since $base_ref"
sh scripts/check-before-commit.sh --range "$base" || status=1
node scripts/check-format.mjs --base "$base" || status=1

step "gitleaks on commits since $base_ref"
gitleaks git --log-opts="$base..HEAD" --redact --no-banner || status=1

if [ -n "$(git diff --name-only "$base" HEAD -- tools scripts/ci-suite-inventory.mjs)" ]; then
  step "Blood port regression checks"
  node --test --test-concurrency=1 tools/ci/*.test.mjs tools/knowledge/omp/*.test.mjs \
    tools/agent/managed-mac/*.test.mjs tools/term/limits_scope.test.mjs || status=1
fi

step "offline security review since $base_ref"
node scripts/security-review.mjs "$base" HEAD || status=1

if [ -n "$(git diff --name-only "$base" HEAD -- web/company-console .bun-version)" ]; then
  step "console typecheck (bun check)"
  (cd web/company-console && bun check --no-script) || status=1
fi

# A console test that npm test does not run is not coverage. The allowlist of
# older orphans may only shrink.
if [ -n "$(git diff --name-only "$base" HEAD -- web/company-console scripts/console-orphan-tests.mjs \
  scripts/console-orphan-tests.allowlist scripts/console-orphan-tests.test.mjs)" ]; then
  step "console tests outside npm test"
  node scripts/console-orphan-tests.mjs || status=1
  node --test scripts/console-orphan-tests.test.mjs || status=1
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

# Product families stay behind Cargo features; the core chain never merges a
# family module (docs/company-os/PLUGIN_RING.md). Node only, well under 1 s;
# it runs when the branch touches a file the contract reads.
if [ -n "$(git diff --name-only "$base" HEAD -- Cargo.toml src config/company-os-plugin-ring.v1.json \
  infrastructure/docker/Dockerfile scripts/company-os-up.sh scripts/plugin-ring-contract.test.mjs)" ]; then
  step "plugin-ring contract"
  node --test scripts/plugin-ring-contract.test.mjs || status=1
fi

# The ledger column guard re-derives its ledgers from migrations/, and its tests
# lock in that only the three historical incidents are flagged.
if [ -n "$(git diff --name-only "$base" HEAD -- migrations scripts/ledger-column-guard.mjs \
  scripts/ledger-column-guard.test.mjs)" ]; then
  step "ledger column guard tests"
  node --test scripts/ledger-column-guard.test.mjs || status=1
fi

# The agent command blocks (.cass/traumas.jsonl) and the hook that applies them.
if [ -n "$(git diff --name-only "$base" HEAD -- .codex/hooks .cass)" ]; then
  step "agent hook tests (.codex/hooks)"
  python3 -m unittest discover -s .codex/hooks -p 'test_*.py' || status=1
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
  manager=$(node - "$service" <<'NODE'
const { existsSync, readFileSync } = require('node:fs');
const directory = process.argv[2];
try {
  const pkg = JSON.parse(readFileSync(`${directory}/package.json`, 'utf8'));
  if (typeof pkg.scripts?.typecheck !== 'string' || !pkg.scripts.typecheck.trim()) {
    throw new Error('a package-owned typecheck script is required');
  }
  if (pkg.packageManager && !/^(bun|npm)@/.test(pkg.packageManager)) {
    throw new Error(`unsupported package manager ${pkg.packageManager}`);
  }
  const has = (name) => existsSync(`${directory}/${name}`);
  const bunOnlyLock = (has('bun.lock') || has('bun.lockb')) &&
    !has('package-lock.json') && !has('npm-shrinkwrap.json');
  console.log(pkg.packageManager?.startsWith('bun@') || (!pkg.packageManager && bunOnlyLock) ? 'bun' : 'npm');
} catch (error) {
  console.error(`${directory}: ${error.message}`);
  process.exitCode = 1;
}
NODE
  ) || { status=1; continue; }
  step "$service typecheck ($manager run typecheck)"
  if [ ! -d "$service/node_modules" ]; then
    if [ "$manager" = bun ]; then
      printf '%s has no node_modules. Install it: bun install --cwd %s --frozen-lockfile\n' "$service" "$service" >&2
    else
      printf '%s has no node_modules. Install it: npm --prefix %s ci\n' "$service" "$service" >&2
    fi
    status=1
    continue
  fi
  (cd "$service" && "$manager" run typecheck) || status=1
done

# The research chat's package tests (about 15 s), when the branch touched it.
if [ -n "$(git diff --name-only "$base" HEAD -- web/research web/market-desk/research)" ]; then
  step "[research] package tests (web/research/tests)"
  # Resolve the package, not just its folder: an empty or broken install fails here too.
  if (cd web/research/core/json-runtime && node --input-type=module -e "await import('@json-render/core')") >/dev/null 2>&1; then
    node --test --test-concurrency=4 web/research/tests/*.test.mjs || status=1
  else
    printf '%s\n' 'The research package dependencies are not installed, so its tests cannot run.' \
      '  Install them: npm --prefix web/research/core/json-runtime ci' >&2
    status=1
  fi
fi

# Track the standalone research MCP schema even when only its host wiring changed.
if [ -n "$(git diff --name-only "$base" HEAD -- web/research web/market-desk/research web/market-desk/research-mcp.mjs web/market-desk/tests/schema-budget.test.mjs)" ]; then
  step "[research] MCP schema byte baseline"
  node --test web/market-desk/tests/schema-budget.test.mjs || status=1
fi

# The test suite of every services/* package the branch touched.
touched_services=
for service_dir in services/*/; do
  service=${service_dir%/}
  [ -n "$(git diff --name-only "$base" HEAD -- "$service")" ] && touched_services="$touched_services $service"
done
if [ -n "$touched_services" ]; then
  # shellcheck disable=SC2086 # one word per service directory; none has a space
  sh scripts/service-tests.sh $touched_services || status=1
fi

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

if [ "$run_brain" = 1 ]; then
  step "Company OS maintenance workflow, local releases and offline browser"
  bash scripts/company-brain-proof.sh --certify || status=1
fi

if [ "$status" -ne 0 ]; then
  printf '\ncheck-before-push: FAILED (see above)\n' >&2
else
  printf '\ncheck-before-push: all checks passed\n'
fi
exit "$status"
