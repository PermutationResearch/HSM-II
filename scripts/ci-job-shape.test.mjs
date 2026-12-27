import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import test from "node:test";

const jobs = [
  [
    "company-os",
    process.env.HSM_CI_JOB_SHAPE_WORKFLOW ??
      new URL("../.github/workflows/company-os.yml", import.meta.url),
  ],
  [
    "full-suite",
    process.env.HSM_CI_JOB_SHAPE_FULL_WORKFLOW ??
      new URL("../.github/workflows/full-suite.yml", import.meta.url),
  ],
].flatMap(([workflow, path]) => {
  const source = readFileSync(path, "utf8");
  const jobsSource = source.slice(source.indexOf("\njobs:\n") + 7);
  const boundaries = [...jobsSource.matchAll(/^  ([\w-]+):\s*$/gm)];
  return boundaries.map((entry, index) => ({
    workflow,
    id: `${workflow}:${entry[1]}`,
    body: jobsSource.slice(entry.index, boundaries[index + 1]?.index ?? jobsSource.length),
  }));
});

function command(value) {
  // A budget wrapper must preserve the actual public command/cwd inventory.
  return value?.replace(/^node (?:\.\.\/)*scripts\/ci-budget\.mjs\b.*? -- /, "");
}

function stepCommand(body) {
  const run = body.match(/^        run: (.+)$/m)?.[1];
  if (run !== "|") return command(run);
  // A setup block can launch the built Console before the budgeted test.
  // Count only a final top-level invocation, never a comment or nested branch.
  const block = body.split(/^        run: \|\n/m)[1]?.split(/^(?!          |$)/m)[0];
  return command(
    block
      ?.trimEnd()
      .split("\n")
      .at(-1)
      ?.match(/^          (?:"\$\{launcher\[@\]\}" )?(node .+)$/)?.[1],
  );
}

test("job shape reads a terminal block command without counting commented or conditional runs", () => {
  const runner = "node scripts/ci-suite-inventory.mjs run --suite example";
  const block = "        run: |\n          set -e\n          ";
  assert.equal(stepCommand(block + "node scripts/ci-budget.mjs --seconds 60 -- " + runner), runner);
  assert.equal(stepCommand(block + "# " + runner), undefined);
  assert.equal(
    stepCommand(block + "if false; then\n            " + runner + "\n          fi"),
    undefined,
  );
});

function steps(job) {
  const starts = [...job.body.matchAll(/^      - /gm)];
  return starts.map((entry, index) => {
    const body = job.body.slice(entry.index, starts[index + 1]?.index ?? job.body.length);
    return {
      body,
      run: stepCommand(body),
      directory: body.match(/^        working-directory: (.+)$/m)?.[1] ?? ".",
      condition: body.match(/^(?:        |      - )if: (.+)$/m)?.[1],
    };
  });
}

function jobFor(command, directory = ".") {
  const found = jobs.flatMap((job) =>
    steps(job)
      .filter((step) => step.run === command && step.directory === directory)
      .map(() => job),
  );
  assert.equal(found.length, 1, `one job must run ${directory}: ${command}`);
  return found[0];
}

const contracts = () => jobFor("bash scripts/install-sensitive-dsl-validators.sh");
const rust = () => jobFor("cargo metadata --no-deps --format-version 1");
const types = () => jobFor("bun run typecheck", "web/company-console");
const build = () => jobFor("bun run build", "web/company-console");
const consumers = () => jobs.find((job) => job.id === "full-suite:suites");
const policies = () => jobFor("bun run test", "web/company-console");
const desktop = () => jobFor("npm run compile", "web/company-console-desktop");

test("five Company OS lanes and the production renderer remain independent", () => {
  const independent = [contracts(), rust(), types(), policies(), desktop()];
  const lanes = [...independent, build()];
  assert.equal(
    new Set(lanes.map((job) => job.id)).size,
    6,
    "independent checks must not share a serial job",
  );
  for (const job of independent) {
    assert.equal(job.workflow, "company-os");
    assert.doesNotMatch(job.body, /^    needs:/m, `${job.id} must not wait for an unrelated lane`);
    assert.doesNotMatch(
      job.body,
      /^    if:/m,
      `${job.id} must run on every selected workflow event`,
    );
  }
  assert.equal(build().id, "full-suite:console-renderer");
  assert.doesNotMatch(build().body, /^    needs:/m);
  assert.match(
    consumers().body,
    /^    needs: \[inventory, admission-console, console-renderer\]$/m,
    "the browser suite requires both the current admission backend and production renderer",
  );
  assert.doesNotMatch(build().body, /^    if:/m);
});

test("console artifact packaging and verification consume the same production build", () => {
  const commands = steps(consumers());
  const buildIndex = commands.findIndex((step) =>
    step.body.includes("Verify and unpack Console renderer"),
  );
  const packageIndex = commands.findIndex(
    (step) => step.run === "node scripts/package-oss-surface.mjs package",
  );
  const verifyIndex = commands.findIndex((step) => step.run === "bun run verify:oss");
  const archiveIndex = commands.findIndex(
    (step) =>
      step.run ===
      'tar -cf - -C web/company-console/dist company-os-console-oss | zstd -T0 -1 -o "$RUNNER_TEMP/company-os-console-oss.tar.zst"',
  );
  const uploadIndex = commands.findIndex((step) => /name: company-os-console-oss/.test(step.body));
  assert.ok(
    buildIndex >= 0 &&
      buildIndex < packageIndex &&
      packageIndex < verifyIndex &&
      verifyIndex < archiveIndex &&
      archiveIndex < uploadIndex,
    "artifact must be packaged and verified after unpacking the production build, then archived and uploaded",
  );
  assert.match(commands[archiveIndex].body, /shell: bash/);
  assert.match(commands[uploadIndex].body, /compression-level: 0/);
  assert.match(commands[uploadIndex].body, /name: company-os-console-oss/);
  assert.ok(
    commands[uploadIndex].body.includes(
      "path: ${{ runner.temp }}/company-os-console-oss.tar.zst\n",
    ),
  );
  assert.match(commands[uploadIndex].body, /if-no-files-found: error/);
  const testsIndex = commands.findIndex((step) =>
    /ci-suite-inventory\.mjs run\b/.test(step.run ?? ""),
  );
  assert.ok(
    buildIndex < testsIndex,
    "the orphan tests must consume this same real production build",
  );
  for (const index of [buildIndex, packageIndex, verifyIndex, archiveIndex, uploadIndex]) {
    const condition = commands[index].condition;
    assert.ok(condition, "Console artifacts must be restricted to the orphan matrix entry");
    const expression = condition.replace(/^\$\{\{\s*|\s*\}\}$/g, "");
    for (const id of [
      "node:console-orphans",
      "node:scripts",
      "package:web/company-console",
      "rust:workspace",
    ]) {
      assert.equal(
        Function("matrix", `return (${expression});`)({ suite: { id } }),
        id === "node:console-orphans",
      );
    }
  }
});

test("each Node lane retains its runtime and installs its own package prerequisites", () => {
  for (const job of [contracts(), rust(), types(), build(), policies(), desktop()]) {
    const setup = steps(job).find((step) => /uses: actions\/setup-node@/.test(step.body));
    assert.ok(setup, `${job.id} needs a Node runtime`);
    const version = setup.body.match(/node-version: ["']?(\d+(?:\.\d+)*)["']?/m)?.[1];
    assert.ok(
      Number(version?.split(".")[0]) >= 22,
      `${job.id} requires the existing Node 22+ runtime`,
    );
    assert.match(job.body, /uses: actions\/checkout@/);
  }
  for (const [job, directory, command] of [
    [types(), "web/company-console", "bun run typecheck"],
    [policies(), "web/company-console", "bun run test"],
    [desktop(), "web/company-console-desktop", "npm run compile"],
  ]) {
    const commands = steps(job);
    const install = commands.findIndex((step) =>
      directory === "web/company-console"
        ? /uses: \.\/\.github\/actions\/node-dependencies/.test(step.body) &&
          step.body.includes(`directory: ${directory}`)
        : step.run === "npm ci" && step.directory === directory,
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

test("the orphan lane prepares frozen dependencies before build and verifies its actual build artifact before tests", () => {
  const producer = steps(build());
  const install = producer.findIndex(
    (step) =>
      step.body.includes("uses: ./.github/actions/node-dependencies") &&
      step.body.includes("directory: web/company-console"),
  );
  const compile = producer.findIndex((step) => step.run === "bun run build");
  const archive = producer.findIndex((step) => step.body.includes("id: archive"));
  assert.ok(install >= 0 && install < compile && compile < archive);
  const commands = steps(consumers());
  const setupIndex = commands.findIndex((step) =>
    /ci-prepare-suite\.mjs.*--phase setup\b/.test(step.run ?? ""),
  );
  const buildIndex = commands.findIndex((step) =>
    step.body.includes("Verify and unpack Console renderer"),
  );
  const verifyIndex = commands.findIndex((step) =>
    /ci-prepare-suite\.mjs.*--phase verify\b/.test(step.run ?? ""),
  );
  const testIndex = commands.findIndex((step) =>
    /ci-suite-inventory\.mjs run\b/.test(step.run ?? ""),
  );
  assert.ok(
    setupIndex >= 0 &&
      setupIndex < buildIndex &&
      buildIndex < verifyIndex &&
      verifyIndex < testIndex,
  );
  const root = fileURLToPath(new URL("..", import.meta.url));
  const env = Object.fromEntries(
    Object.entries(process.env).filter(
      ([key]) =>
        !key.startsWith("GIT_") &&
        !["NODE_OPTIONS", "NODE_TEST_CONTEXT", "CI_DEPENDENCIES_CACHED"].includes(key),
    ),
  );
  const plan = (phase) => {
    const child = spawnSync(
      process.execPath,
      [
        "scripts/ci-prepare-suite.mjs",
        "--suite",
        "node:console-orphans",
        "--phase",
        phase,
        "--plan",
      ],
      { cwd: root, env, encoding: "utf8" },
    );
    assert.ifError(child.error);
    assert.equal(child.status, 0, child.stderr);
    return JSON.parse(child.stdout);
  };
  const setup = plan("setup");
  assert.ok(
    setup.commands.some(
      ({ runner, args, cwd }) =>
        runner === "bun" &&
        cwd === "web/company-console" &&
        JSON.stringify(args) === JSON.stringify(["install", "--frozen-lockfile"]),
    ),
  );
  assert.ok(setup.commands.every(({ phase }) => phase === "setup"));
  assert.ok(
    !setup.commands.some(({ check }) => check === "artifact"),
    "setup cannot require an artifact that has not been built",
  );
  const verify = plan("verify");
  assert.ok(
    verify.commands.some(
      ({ check, path }) => check === "artifact" && path === "web/company-console/.next/BUILD_ID",
    ),
  );
  assert.ok(
    plan("build").commands.every(
      ({ args, cwd }) =>
        cwd !== "web/company-console" || JSON.stringify(args) !== JSON.stringify(["run", "build"]),
    ),
    "the public workflow build must not be duplicated in helper preparation",
  );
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
    "node --test scripts/company-os-mutation-auth-inventory.test.mjs scripts/mutation-auth-gate.test.mjs scripts/mutation-auth-classes.test.mjs scripts/mutation-auth-human.test.mjs scripts/mutation-auth-human-locks.test.mjs scripts/mutation-auth-issuers.test.mjs scripts/mutation-auth-proofs.test.mjs",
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
  const catalog = jobFor("node scripts/ci-catalog-fixtures.mjs");
  assert.equal(catalog.id, "company-os:static-contracts");
  const check = "node scripts/check-skill-catalog.mjs";
  assert.equal(jobFor(check, "${{ steps.catalog.outputs.root }}").id, catalog.id);
  assert.ok(
    catalog.body.indexOf("node scripts/ci-catalog-fixtures.mjs") < catalog.body.indexOf(check),
  );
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

test("the Hermes proof runs with its declared Python tools in the same job", () => {
  const proof = "node scripts/imported-hermes-skill-proof.mjs --check";
  const sequence = steps(jobFor(proof));
  const check = sequence.findIndex((step) => step.run === proof);
  const python = sequence.findIndex(
    (step) =>
      /uses: actions\/setup-python@/.test(step.body) && /python-version: "3\.12"/.test(step.body),
  );
  const install = sequence.findIndex(
    (step) =>
      step.run?.replace(/^["']|["']$/g, "") ===
      "python3.12 -m pip install pyfiglet==1.0.4 Pillow==11.3.0 --only-binary=:all:",
  );
  assert.ok(
    python >= 0 && python < install && install < check,
    "provision the offline fixture tools before comparing evidence",
  );
  for (const i of [python, install, check]) {
    assert.equal(sequence[i].condition, undefined);
    assert.doesNotMatch(sequence[i].body, /continue-on-error:/);
  }
});
