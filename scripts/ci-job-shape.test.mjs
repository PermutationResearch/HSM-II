import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";

const source = readFileSync(
  process.env.HSM_CI_JOB_SHAPE_WORKFLOW ??
    new URL("../.github/workflows/company-os.yml", import.meta.url),
  "utf8",
);
const jobsSource = source.slice(source.indexOf("\njobs:\n") + 7);
const boundaries = [...jobsSource.matchAll(/^  ([\w-]+):\s*$/gm)];
const jobs = boundaries.map((entry, index) => ({
  id: entry[1],
  body: jobsSource.slice(entry.index, boundaries[index + 1]?.index ?? jobsSource.length),
}));

function steps(job) {
  const starts = [...job.body.matchAll(/^      - /gm)];
  return starts.map((entry, index) => {
    const body = job.body.slice(entry.index, starts[index + 1]?.index ?? job.body.length);
    return {
      body,
      run: body.match(/^        run: (.+)$/m)?.[1],
      directory: body.match(/^        working-directory: (.+)$/m)?.[1] ?? ".",
    };
  });
}

function jobFor(command, directory = ".") {
  const found = jobs.filter((job) =>
    steps(job).some((step) => step.run === command && step.directory === directory),
  );
  assert.equal(found.length, 1, `one job must run ${directory}: ${command}`);
  return found[0];
}

const contracts = () => jobFor("bash scripts/install-sensitive-dsl-validators.sh");
const rust = () => jobFor("cargo metadata --no-deps --format-version 1");
const types = () => jobFor("bun run typecheck", "web/company-console");
const build = () => jobFor("bun run build", "web/company-console");
const policies = () => jobFor("bun run test", "web/company-console");
const desktop = () => jobFor("npm run compile", "web/company-console-desktop");

test("contracts, Rust, types, build, policies and desktop can start independently", () => {
  const lanes = [contracts(), rust(), types(), build(), policies(), desktop()];
  assert.equal(
    new Set(lanes.map((job) => job.id)).size,
    6,
    "independent checks must not share a serial job",
  );
  for (const job of lanes) {
    assert.doesNotMatch(job.body, /^    needs:/m, `${job.id} must not wait for an unrelated lane`);
    assert.doesNotMatch(
      job.body,
      /^    if:/m,
      `${job.id} must run on every selected workflow event`,
    );
  }
});

test("console artifact packaging and verification consume the same production build", () => {
  const lane = build();
  const commands = steps(lane);
  const buildIndex = commands.findIndex((step) => step.run === "bun run build");
  const packageIndex = commands.findIndex(
    (step) => step.run === "node scripts/package-oss-surface.mjs package",
  );
  const verifyIndex = commands.findIndex((step) => step.run === "bun run verify:oss");
  const uploadIndex = commands.findIndex((step) =>
    /uses: actions\/upload-artifact@/.test(step.body),
  );
  assert.ok(
    buildIndex >= 0 &&
      buildIndex < packageIndex &&
      packageIndex < verifyIndex &&
      verifyIndex < uploadIndex,
    "artifact must be packaged and verified after this job's build, then uploaded",
  );
  assert.match(commands[uploadIndex].body, /name: company-os-console-oss/);
  assert.match(
    commands[uploadIndex].body,
    /path: web\/company-console\/dist\/company-os-console-oss\//,
  );
  assert.match(commands[uploadIndex].body, /if-no-files-found: error/);
});

test("each Node lane retains its runtime and installs its own package prerequisites", () => {
  for (const job of [contracts(), rust(), types(), build(), policies(), desktop()]) {
    const setup = steps(job).find((step) => /uses: actions\/setup-node@/.test(step.body));
    assert.ok(setup, `${job.id} needs a Node runtime`);
    assert.match(setup.body, /node-version: "22"/);
    assert.match(job.body, /uses: actions\/checkout@/);
  }
  for (const [job, directory, command] of [
    [types(), "web/company-console", "bun run typecheck"],
    [build(), "web/company-console", "bun run build"],
    [policies(), "web/company-console", "bun run test"],
    [desktop(), "web/company-console-desktop", "npm run compile"],
  ]) {
    const commands = steps(job);
    const install = commands.findIndex(
      (step) =>
        step.run ===
          (directory === "web/company-console" ? "bun install --frozen-lockfile" : "npm ci") &&
        step.directory === directory,
    );
    const check = commands.findIndex(
      (step) => step.run === command && step.directory === directory,
    );
    assert.ok(
      install >= 0 && install < check,
      `${job.id} must install dependencies before executing ${command}`,
    );
  }
  assert.match(
    types().body,
    /submodules: recursive/,
    "SDK typechecking requires the checked-out submodule",
  );
  assert.match(rust().body, /uses: dtolnay\/rust-toolchain@/);
  assert.match(rust().body, /uses: Swatinem\/rust-cache@/);
});

test("all original validation commands remain reachable with their working directories", () => {
  // This is the pre-split job's public command inventory. Dependency installs
  // may repeat across isolated machines; none of its checks may disappear.
  const rootCommands = [
    "bash scripts/install-sensitive-dsl-validators.sh",
    "node scripts/validate-sensitive-dsls.mjs --all",
    "bash scripts/check-vendored-nanocodex.sh",
    "bash scripts/check-run-status-authority.sh",
    "bash scripts/check-task-state-authority.sh",
    "node scripts/check-sqlx-bind-arity.mjs",
    "node --test scripts/check-sqlx-bind-arity.test.mjs",
    "node scripts/company-os-mutation-auth-inventory.mjs --check",
    "node --test scripts/company-os-mutation-auth-inventory.test.mjs",
    "node scripts/company-os-mutation-receipt-coverage.mjs --check",
    "node --test scripts/company-os-mutation-receipt-coverage.test.mjs",
    "node scripts/product-spine-contract.mjs",
    "node --test scripts/product-spine-contract.test.mjs",
    "bash scripts/cargo-reliable.sh check -p hyper-stigmergy --lib --bins --features research-tools,paperclip-experiments --locked",
    "bash scripts/check-pinned-reads.sh",
    "node --test scripts/check-pinned-reads.test.mjs",
    "node scripts/architecture-sync.mjs --check",
    "node --test scripts/architecture-coverage.test.mjs",
    "node scripts/company-os-run-admission-audit.mjs --check",
    "node --test scripts/company-os-run-admission-audit.test.mjs",
    "node --test scripts/company-os-capability-graph.test.mjs",
    "bash scripts/check-lease-hot-eligibility.sh",
    "node --test scripts/check-scheduled-workflow-liveness.test.mjs",
    "node --test scripts/company-os-production-proofs.test.mjs",
    "bash scripts/company-os-pool-capacity-check.sh",
    "bash scripts/company-os-infra-contracts.sh",
    "node scripts/imported-hermes-skill-proof.mjs --check",
    "node scripts/check-skill-catalog.mjs",
    "cargo metadata --no-deps --format-version 1",
    "bash scripts/cargo-reliable.sh check --workspace --all-targets --locked",
    "bash scripts/cargo-reliable.sh check -p company_os_native --all-targets --locked",
    "node --test scripts/company-os-ci-coverage-contract.test.mjs",
    "node --test scripts/plugin-ring-contract.test.mjs",
    "node scripts/company-os-harness-constitution.mjs",
    "node --test scripts/company-os-harness-constitution.test.mjs",
    "bash scripts/company-os-truth.sh",
    "bash scripts/cargo-reliable.sh test -p hyper-stigmergy --test company_os_routes",
    "node scripts/company-os-typescript-safety.mjs",
    "bun check --no-script -p company-os-sdk/typescript/tsconfig.json",
  ];
  for (const command of rootCommands) jobFor(command);
  for (const command of [
    "bun run typecheck",
    "bun run build",
    "node scripts/package-oss-surface.mjs package",
    "bun run verify:oss",
    "bun run test",
  ]) {
    jobFor(command, "web/company-console");
  }
  jobFor("npm run compile", "web/company-console-desktop");
});
