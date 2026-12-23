import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import test from "node:test";

const root = resolve(import.meta.dirname, "..");
const read = (path) => readFileSync(resolve(root, path), "utf8");

function topLevelWorkflowSection(source, heading, nextHeading) {
  const start = source.indexOf(`${heading}:`);
  assert.notEqual(start, -1, `workflow is missing ${heading}`);
  const end = source.indexOf(`${nextHeading}:`, start + heading.length + 1);
  return source.slice(start, end === -1 ? source.length : end);
}

test("Company OS runs unfiltered on main and preserves PR boundary filters", () => {
  const workflow = read(".github/workflows/company-os.yml");
  const push = topLevelWorkflowSection(workflow, "  push", "  pull_request");
  const pullRequest = topLevelWorkflowSection(workflow, "  pull_request", "  workflow_dispatch");
  assert.match(push, /branches: \[main[,\]]/, "main must trigger Company OS validation");
  assert.doesNotMatch(push, /\bpaths(?:-ignore)?:/, "main changes must never be path-filtered");
  assert.match(workflow, /^  merge_group:/m, "merge queue revisions need the same validation");
  for (const [name, section] of [["pull_request", pullRequest]]) {
    for (const path of [
      "Cargo.toml",
      "Cargo.lock",
      "crates/**",
      "native/**",
      ".claude/skills/hermes-main/**",
      ".claude/skills/hermes-optional/**",
      "tests/fixtures/hermes-mlops/**",
      "config/company-os-imported-skill-functional-fixtures.v1.json",
      "config/company-os-runtime-grant-classifications.json",
      "scripts/company-skill-functional-fixture-runner.mjs",
      "scripts/company-brain-proof.sh",
      "scripts/meta-harness/company_os_local_lora.py",
      "scripts/meta-harness/test_company_os_local_lora.py",
      "scripts/imported-hermes-skill-proof.mjs",
      "scripts/check-skill-catalog.mjs",
      "scripts/check-skill-catalog.test.mjs",
      "web/company-console-desktop/**",
      "web_interface/**",
      "**/Makefile",
      "**/Makefile.*",
      "**/*.mk",
      "**/CMakeLists.txt",
      "**/*.cmake",
      "**/*.tf",
      "**/.terraform.lock.hcl",
      "**/*.graphql",
      "**/*.graphqls",
      "**/*.gql",
      "**/*.yaml",
      "**/*.yml",
    ]) {
      assert.ok(section.includes(`- "${path}"`), `${name} paths must include ${path}`);
    }
  }
});

test("future DSL files trigger fail-closed validators", () => {
  const workflow = read(".github/workflows/company-os.yml");
  const installer = read("scripts/install-sensitive-dsl-validators.sh");
  const dispatcher = read("scripts/validate-sensitive-dsls.mjs");
  assert.match(workflow, /bash scripts\/install-sensitive-dsl-validators\.sh/);
  assert.match(workflow, /node scripts\/validate-sensitive-dsls\.mjs --all/);
  for (const command of [
    "checkmake",
    "cmake-lint",
    "terraform",
    "helm",
    "kustomize",
    "kubeconform",
    "hsm-graphql-validate",
  ]) {
    assert.ok(dispatcher.includes(`\"${command}\"`), `dispatcher must invoke ${command}`);
  }
  assert.match(dispatcher, /required validator.*is not installed/);
  assert.match(dispatcher, /has no schema mapping/);
  assert.match(installer, /terraform\/1\.9\.8/);
  assert.match(installer, /helm-v3\.16\.4/);
  assert.match(installer, /kustomize%2Fv5\.5\.0/);
  assert.match(installer, /kubeconform\/releases\/download\/v0\.6\.7/);
  assert.match(installer, /checkmake-0\.2\.2\.linux\.amd64/);
  assert.match(installer, /graphql@16\.11\.0/);
  assert.match(installer, /sha256sum -c/);
});

test("the maintenance workflow runs against the Company OS Postgres service", () => {
  const workflow = read(".github/workflows/company-os.yml");
  const job = topLevelWorkflowSection(workflow, "  postgres-sacred-loops", "  docker-image");
  assert.match(job, /image: pgvector\/pgvector:pg16/);
  assert.match(job, /^        run: bash scripts\/company-brain-proof\.sh --contracts$/m);
  assert.match(job, /run: cargo run --locked --example company_os_sacred_loops_ci/);
  assert.match(
    job,
    /DATABASE_URL: .*\/_sqlx_test_sacred_loops\n +run: \|\n +node --test scripts\/company-os-runtime-grants-check\.test\.mjs\n +node scripts\/company-os-runtime-grants-check\.mjs\n +psql -Xq -v ON_ERROR_STOP=1 "\$DATABASE_URL" -f tests\/runtime_grants_tenant_isolation\.sql$/m,
  );
});

test("the broker job prepares dependencies before entering the offline suite", () => {
  const job = read(".github/workflows/company-os-provider-broker.yml");
  assert.match(
    job,
    /run: cargo fetch --locked\b[\s\S]*run: bash scripts\/company-os-provider-broker\.test\.sh/,
  );
});

test("Linux installs ripgrep before either authority check", () => {
  const job = read(".github/workflows/company-os.yml").split("  static-contracts:")[1];
  assert.match(
    job,
    /apt-get install .*ripgrep\b[\s\S]*run: bash scripts\/check-run-status-authority\.sh[\s\S]*run: bash scripts\/check-task-state-authority\.sh/,
  );
});

test("the hosted-WASM graph checks have ripgrep on the Linux runner", () => {
  const workflow = read(".github/workflows/ci-cognitive-infra.yml");
  const job = topLevelWorkflowSection(
    workflow,
    "  minimal-native-agent",
    "  cognitive-build-features",
  );
  assert.match(
    job,
    /apt-get install .*ripgrep\b[\s\S]*run: bash scripts\/hsm-agent-wasm-fetch-gate\.sh/,
  );
});

test("the unfiltered library test job runs against Postgres", () => {
  const workflow = read(".github/workflows/ci-cognitive-infra.yml");
  const job = topLevelWorkflowSection(workflow, "  lib-tests", "  minimal-native-agent");
  assert.match(
    job,
    /run: cargo test --lib\s*$/m,
    "lib-tests must run the whole library suite, unfiltered",
  );
  assert.match(
    job,
    /image: pgvector\/pgvector:pg16/,
    "lib-tests needs a Postgres service: every #[sqlx::test] panics on a missing DATABASE_URL",
  );
  assert.match(
    job,
    /DATABASE_URL: postgres:\/\/hsm:hsm@127\.0\.0\.1:5432\/hsm_company_os/,
    "lib-tests must point #[sqlx::test] at its Postgres service",
  );
  assert.match(
    job,
    /RUST_MIN_STACK: "8388608"/,
    "fresh-dispatch tests overflow libtest's 2 MiB thread stack and abort the whole run",
  );
});

test("canonical workflows explicitly compile the workspace and native member", () => {
  const companyWorkflow = read(".github/workflows/company-os.yml");
  const cognitiveWorkflow = read(".github/workflows/ci-cognitive-infra.yml");
  for (const [name, source] of [
    ["Company OS", companyWorkflow],
    ["cognitive", cognitiveWorkflow],
  ]) {
    assert.match(
      source,
      /bash scripts\/cargo-reliable\.sh check --workspace --all-targets --locked/,
      `${name} workflow lost workspace coverage`,
    );
    assert.match(
      source,
      /bash scripts\/cargo-reliable\.sh check -p company_os_native --all-targets --locked/,
      `${name} workflow lost native coverage`,
    );
  }
});

test("desktop compile is lockfile-backed and headless", () => {
  const workflow = read(".github/workflows/company-os.yml");
  assert.match(workflow, /web\/company-console-desktop\/package-lock\.json/);
  assert.match(workflow, /working-directory: web\/company-console-desktop\s+run: npm ci/);
  assert.match(workflow, /working-directory: web\/company-console-desktop\s+run: npm run compile/);
  assert.match(
    read("web/company-console-desktop/package.json"),
    /"compile"\s*:\s*"tsc -p tsconfig\.json"/,
  );
  assert.ok(
    read("web/company-console-desktop/package-lock.json").length > 0,
    "desktop lockfile must be checked in",
  );
});

test("committed-tree proof checks every workspace target", () => {
  assert.match(
    read("scripts/check-committed-tree-compiles.sh"),
    /cargo check --workspace --all-targets --locked --quiet/,
  );
});

test("Company OS CI rejects stale imported Hermes skill proof", () => {
  assert.match(
    read(".github/workflows/company-os.yml"),
    /node scripts\/imported-hermes-skill-proof\.mjs --check/,
  );
});

test("Company OS CI rejects divergent portable skill mirrors", () => {
  assert.match(read(".github/workflows/company-os.yml"), /node scripts\/check-skill-catalog\.mjs/);
});
