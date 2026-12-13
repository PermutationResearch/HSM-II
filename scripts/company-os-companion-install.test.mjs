import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { chmodSync, mkdtempSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import test from "node:test";

const root = resolve(import.meta.dirname, "..");
const installer = join(root, "install.sh");
const imageWorkflow = join(root, ".github", "workflows", "company-os-image.yml");
const agentRuntime = join(root, "src", "company_os", "agent_runtime.rs");
const httpWorker = join(root, "src", "company_os", "http_worker.rs");
const firstRunCheck = join(root, "scripts", "company-os-first-run-check.sh");
const rootReadme = join(root, "README.md");

const immutableImage =
  "ghcr.io/permutationresearch/company-os@sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

function installFakeRuntime(installDir) {
  const fakeBin = join(installDir, "fake-bin");
  mkdirSync(fakeBin, { recursive: true });
  for (const [name, source] of [
    [
      "docker",
      `#!/usr/bin/env bash\nif [[ "\${1:-}" == "image" && "\${2:-}" == "inspect" ]]; then\n  printf '%s\\n' '${immutableImage}'\nfi\nexit 0\n`,
    ],
    ["curl", "#!/usr/bin/env bash\nprintf '{\"postgres_ok\":true}\\n'\n"],
  ]) {
    const path = join(fakeBin, name);
    writeFileSync(path, source, "utf8");
    chmodSync(path, 0o755);
  }
  return fakeBin;
}

function runInstaller(profile, envOverrides = {}) {
  const installDir = mkdtempSync(join(tmpdir(), "company-os-companion-install-"));
  const {
    OPENROUTER_API_KEY: _openRouterKey,
    DEFAULT_LLM_MODEL: _defaultModel,
    HSM_AGENT_CHAT_MODEL: _agentChatModel,
    ...modelFreeEnv
  } = process.env;
  const result = spawnSync(
    "bash",
    [installer, "--dir", installDir, "--profile", profile, "--no-start", "--no-open"],
    {
      cwd: root,
      encoding: "utf8",
      env: { ...modelFreeEnv, COMPANY_OS_IMAGE: immutableImage, ...envOverrides },
    },
  );
  return { installDir, result };
}

function runStartedInstaller(profile, envOverrides = {}) {
  const installDir = mkdtempSync(join(tmpdir(), "company-os-companion-started-"));
  const fakeBin = installFakeRuntime(installDir);
  const result = spawnSync(
    "bash",
    [installer, "--dir", installDir, "--profile", profile, "--no-open"],
    {
      cwd: root,
      encoding: "utf8",
      env: { ...process.env, ...envOverrides, PATH: `${fakeBin}:${process.env.PATH ?? ""}` },
    },
  );
  return { installDir, result };
}

test("companion install is explicitly model-free", () => {
  const { installDir, result } = runInstaller("companion");
  assert.equal(result.status, 0, result.stderr);

  const env = readFileSync(join(installDir, ".env"), "utf8");
  assert.match(env, /^COMPANY_OS_PROFILE=companion$/m);
  assert.match(env, /^HSM_COMPANY_OS_COMPANION=1$/m);
  assert.match(env, /^HSM_OPTIONAL_BACKGROUND_WORKERS=0$/m);
  assert.match(env, /^HSM_MEMORY_EMBED_ENABLED=0$/m);
  assert.doesNotMatch(env, /^(?:OPENROUTER_API_KEY|DEFAULT_LLM_MODEL|HSM_AGENT_CHAT_MODEL)=/m);
});

test("companion startup describes host-managed execution without requesting a model key", () => {
  const { result } = runStartedInstaller("companion");
  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stdout, /host-managed/i);
  assert.match(result.stdout, /Claude Code or Codex supplies its own model/i);
  assert.doesNotMatch(result.stdout, /degraded mode/i);
  assert.doesNotMatch(result.stdout, /OPENROUTER_API_KEY|add a key/i);

  const readme = readFileSync(rootReadme, "utf8");
  assert.match(readme, /companion.*host.*supplies its own model/is);
  assert.doesNotMatch(readme, /Agents need a model provider to execute work/);
});

test("full install enables workers without silently selecting a model", () => {
  const { installDir, result } = runInstaller("full");
  assert.equal(result.status, 0, result.stderr);

  const env = readFileSync(join(installDir, ".env"), "utf8");
  assert.match(env, /^COMPANY_OS_PROFILE=full$/m);
  assert.match(env, /^HSM_COMPANY_OS_COMPANION=0$/m);
  assert.match(env, /^HSM_OPTIONAL_BACKGROUND_WORKERS=1$/m);
  assert.match(env, /^HSM_MEMORY_EMBED_ENABLED=1$/m);
  assert.doesNotMatch(env, /gpt-4o-mini|gpt-oss-120b/);
});

test("companion Compose resolves without choosing a model", (t) => {
  const composeAvailable = spawnSync("docker", ["compose", "version"], {
    encoding: "utf8",
  });
  if (composeAvailable.status !== 0) {
    t.skip("Docker Compose is not installed");
    return;
  }

  const { installDir, result } = runInstaller("companion");
  assert.equal(result.status, 0, result.stderr);

  const compose = spawnSync(
    "docker",
    [
      "compose",
      "--env-file",
      join(installDir, ".env"),
      "-f",
      join(installDir, "docker-compose.company-os.yml"),
      "config",
    ],
    { cwd: installDir, encoding: "utf8" },
  );
  assert.equal(compose.status, 0, compose.stderr);
  assert.match(compose.stdout, /COMPANY_OS_PROFILE: companion/);
  assert.match(compose.stdout, /HSM_COMPANY_OS_COMPANION: "1"/);
  assert.match(compose.stdout, /HSM_OPTIONAL_BACKGROUND_WORKERS: "0"/);
  assert.match(compose.stdout, /HSM_MEMORY_EMBED_ENABLED: "0"/);
  assert.doesNotMatch(compose.stdout, /gpt-4o-mini|gpt-oss-120b/);
});

test("image release makes the package public and proves an anonymous install", () => {
  const workflow = readFileSync(imageWorkflow, "utf8");
  const actionRefs = [...workflow.matchAll(/uses:\s*([^\s#]+)/g)].map((match) => match[1]);
  const visibilityStep = workflow.indexOf("Make package anonymously pullable");
  const publicPatch = workflow.indexOf("-f visibility=public", visibilityStep);
  const logoutStep = workflow.indexOf("Remove registry credentials before install");
  const installStep = workflow.indexOf("Install from the published image");

  assert.notEqual(visibilityStep, -1);
  assert.notEqual(publicPatch, -1);
  assert.notEqual(logoutStep, -1);
  assert.notEqual(installStep, -1);
  assert.ok(visibilityStep < logoutStep);
  assert.ok(logoutStep < installStep);
  assert.match(workflow, /docker logout \$\{\{ env\.REGISTRY \}\}/);
  assert.match(workflow, /image_digest: \$\{\{ steps\.[a-z_-]+\.outputs\.[a-z_-]+ \}\}/);
  assert.match(workflow, /COMPANY_OS_IMAGE:.*@\$\{\{ needs\.manifest\.outputs\.image_digest \}\}/);
  assert.match(workflow, /sbom:\s*true/);
  assert.match(workflow, /provenance:\s*mode=max/);
  assert.doesNotMatch(workflow, /COMPANY_OS_IMAGE:.*github\.ref_name/);
  assert.match(workflow, /publish-mcp:\n[\s\S]*needs: \[smoke, secured-smoke\]/);
  assert.match(workflow, /if: startsWith\(github\.ref, 'refs\/tags\/v'\)/);
  assert.match(workflow, /expected_version="\$\{GITHUB_REF_NAME#v\}"/);
  assert.match(workflow, /npm publish --provenance/);
  assert.ok(actionRefs.length > 0);
  for (const actionRef of actionRefs) {
    // A local reusable workflow is pinned to the caller's exact source commit.
    if (actionRef === "./.github/workflows/company-os-credential-boundary.yml") continue;
    assert.match(actionRef, /@[0-9a-f]{40}$/, `release action must be pinned: ${actionRef}`);
  }
  assert.match(workflow, /publish-mcp:[\s\S]*?permissions:[\s\S]*?id-token:\s*write/);
  assert.doesNotMatch(workflow.slice(0, workflow.indexOf("jobs:")), /id-token:\s*write/);
});

test("production no-start installs require an immutable image reference", () => {
  const mutable = runInstaller("companion", {
    COMPANY_OS_IMAGE: "ghcr.io/permutationresearch/company-os:latest",
  });
  assert.notEqual(mutable.result.status, 0);
  assert.match(mutable.result.stderr, /immutable.*sha256|digest/i);

  const immutable = runInstaller("companion", { COMPANY_OS_IMAGE: immutableImage });
  assert.equal(immutable.result.status, 0, immutable.result.stderr);
  assert.match(
    readFileSync(join(immutable.installDir, ".env"), "utf8"),
    new RegExp(`^COMPANY_OS_IMAGE=${immutableImage}$`, "m"),
  );
});

test("started production installs migrate a stored tag to its resolved digest", () => {
  const initial = runInstaller("companion");
  assert.equal(initial.result.status, 0, initial.result.stderr);
  const envPath = join(initial.installDir, ".env");
  writeFileSync(
    envPath,
    readFileSync(envPath, "utf8").replace(
      immutableImage,
      "ghcr.io/permutationresearch/company-os:latest",
    ),
    { encoding: "utf8", mode: 0o600 },
  );
  chmodSync(envPath, 0o600);
  const fakeBin = installFakeRuntime(initial.installDir);
  const { COMPANY_OS_IMAGE: _image, ...withoutImage } = process.env;
  const result = spawnSync("bash", [installer, "--dir", initial.installDir, "--no-open"], {
    cwd: root,
    encoding: "utf8",
    env: { ...withoutImage, PATH: `${fakeBin}:${process.env.PATH ?? ""}` },
  });
  assert.equal(result.status, 0, result.stderr);
  assert.match(
    readFileSync(envPath, "utf8"),
    new RegExp(`^COMPANY_OS_IMAGE=${immutableImage}$`, "m"),
  );
});

test("development profile may use an explicit mutable local image", () => {
  const { result } = runInstaller("dev", { COMPANY_OS_IMAGE: "company-os:dev" });
  assert.equal(result.status, 0, result.stderr);
});

test("production Compose and Docker build inputs are digest pinned", () => {
  const compose = readFileSync(join(root, "docker-compose.company-os.yml"), "utf8");
  const dockerfile = readFileSync(join(root, "infrastructure", "docker", "Dockerfile"), "utf8");
  assert.doesNotMatch(compose, /company-os:latest/);
  assert.match(compose, /COMPANY_OS_IMAGE:\?[^}]+/);
  assert.match(compose, /pgvector\/pgvector:pg16@sha256:[a-f0-9]{64}/);
  for (const fromLine of dockerfile.match(/^FROM\s+.+$/gm) ?? []) {
    assert.match(
      fromLine,
      /@sha256:[a-f0-9]{64}(?:\s+AS\s+\S+)?$/i,
      `unpinned base image: ${fromLine}`,
    );
  }
  assert.match(dockerfile, /cargo build --locked --release --bin hsm_console/);
  assert.match(dockerfile, /ARG DEBIAN_SNAPSHOT=\d{8}T\d{6}Z/);
  assert.match(dockerfile, /snapshot\.debian\.org\/archive\/debian\/\%s/);
  assert.doesNotMatch(dockerfile, /^RUN apt-get update/m);
  assert.match(readFileSync(imageWorkflow, "utf8"), /git show -s --format=%ct/);
  assert.doesNotMatch(
    readFileSync(imageWorkflow, "utf8"),
    /SOURCE_DATE_EPOCH=\$\{\{ github\.event\.repository\.pushed_at/,
  );
});

test("the console image installs the checked-in Bun lock with the project's package manager", () => {
  const dockerfile = readFileSync(join(root, "infrastructure/docker/Dockerfile"), "utf8");
  const consoleDir = join(root, "web/company-console");
  const { packageManager } = JSON.parse(readFileSync(join(consoleDir, "package.json"), "utf8"));
  const version = readFileSync(join(root, ".bun-version"), "utf8").trim();
  assert.equal(packageManager, `bun@${version}`);
  assert.ok(readFileSync(join(consoleDir, "bun.lock"), "utf8").length > 0);
  assert.ok(
    dockerfile.includes(`FROM oven/bun:${version}-slim@sha256:`),
    "pin the console's Bun version",
  );
  assert.match(
    dockerfile,
    /^COPY web\/company-console\/package\.json web\/company-console\/bun\.lock \.\/\nRUN bun install --frozen-lockfile$/m,
  );
  assert.match(dockerfile, /^RUN bun run build$/m);
});

test("production API and Console containers enforce least-privilege resource boundaries", () => {
  const compose = readFileSync(join(root, "docker-compose.company-os.yml"), "utf8");
  for (const service of ["api", "console"]) {
    const start = compose.indexOf(`  ${service}:`);
    assert.notEqual(start, -1, `${service} service must exist`);
    const remainder = compose.slice(start + 3);
    const nextServiceOffset = remainder.search(/\n  [a-zA-Z0-9_-]+:/);
    const end = nextServiceOffset === -1 ? compose.length : start + 3 + nextServiceOffset;
    const block = compose.slice(start, end);
    assert.match(block, /^\s{4}read_only: true$/m, `${service} root filesystem must be read-only`);
    assert.match(block, /^\s{4}cap_drop: \[ALL\]$/m, `${service} must drop every Linux capability`);
    assert.match(
      block,
      /^\s{4}security_opt: \["no-new-privileges:true"\]$/m,
      `${service} must forbid privilege escalation`,
    );
    assert.match(
      block,
      /^\s{4}pids_limit: [1-9][0-9]*$/m,
      `${service} must have a finite PID ceiling`,
    );
    assert.match(
      block,
      /^\s{4}mem_limit: [1-9][0-9]*[mMgG]$/m,
      `${service} must have a finite memory ceiling`,
    );
    assert.match(
      block,
      /^\s{4}cpus: "[0-9]+(?:\.[0-9]+)?"$/m,
      `${service} must have a finite CPU ceiling`,
    );
    assert.match(
      block,
      /^\s{4}tmpfs:\n\s{6}- \/tmp:/m,
      `${service} must keep temporary writes off the image filesystem`,
    );
  }
});

test("companion runtime is host-managed rather than provider-shaped", () => {
  const status = readFileSync(agentRuntime, "utf8");
  const execution = readFileSync(httpWorker, "utf8");
  const acceptance = readFileSync(firstRunCheck, "utf8");

  assert.match(status, /HSM_COMPANY_OS_COMPANION/);
  assert.match(status, /"llm_providers": \[\]/);
  assert.match(status, /"execute_worker": false/);
  assert.match(execution, /companion_host_managed_execution/);
  assert.match(acceptance, /companion native model execution disabled/);
  assert.match(acceptance, /companion selects no Company OS model provider/);
});

const gatewayCeilings = [
  "HSM_GATEWAY_DEFAULT_DAILY_SPEND_CAP_USD",
  "HSM_GATEWAY_DEFAULT_MONTHLY_SPEND_CAP_USD",
  "HSM_GATEWAY_DEFAULT_MAX_THREAD_TURNS",
  "HSM_GATEWAY_DEFAULT_MAX_COMPLETION_TOKENS_PER_RUN",
];

function assertFiniteCeiling(text, name, label) {
  const match = text.match(new RegExp(`^${name}=(.*)$`, "m"));
  assert.ok(match, `${label}: ${name} must be written; an absent gateway ceiling is unbounded`);
  const value = Number(match[1]);
  assert.ok(
    Number.isFinite(value) && value > 0,
    `${label}: ${name} must be a finite positive number, got ${JSON.stringify(match[1])}`,
  );
}

test("every install profile writes finite model-gateway ceilings and Compose defaults them too", () => {
  for (const profile of ["companion", "full"]) {
    const { installDir, result } = runInstaller(profile);
    assert.equal(result.status, 0, result.stderr);
    const env = readFileSync(join(installDir, ".env"), "utf8");
    for (const name of gatewayCeilings) assertFiniteCeiling(env, name, `${profile} .env`);
    const price = env.match(/^HSM_LLM_PRICE_PER_1K_OUTPUT_TOKENS_USD=(.*)$/m);
    assert.ok(
      price && Number.isFinite(Number(price[1])) && Number(price[1]) >= 0,
      `${profile} .env must carry a finite output price; unset refuses paid work`,
    );
  }

  // The API service uses an explicit environment map, so a ceiling that is not
  // listed there never reaches the container no matter what .env says.
  const compose = readFileSync(join(root, "docker-compose.company-os.yml"), "utf8");
  assert.match(
    compose,
    /^\s+HSM_LLM_PRICE_PER_1K_OUTPUT_TOKENS_USD: \$\{HSM_LLM_PRICE_PER_1K_OUTPUT_TOKENS_USD:-[0-9.]+\}$/m,
    "Compose must pass a finite output price into the api service",
  );
  for (const name of gatewayCeilings) {
    const match = compose.match(new RegExp(`^\\s+${name}: \\$\\{${name}:-([0-9.]+)\\}$`, "m"));
    assert.ok(
      match,
      `docker-compose.company-os.yml must pass ${name} into the api service with a finite default`,
    );
    assert.ok(Number(match[1]) > 0, `${name} Compose default must be positive`);
  }
});
