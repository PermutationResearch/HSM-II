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

function runInstaller(profile) {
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
    { cwd: root, encoding: "utf8", env: modelFreeEnv },
  );
  return { installDir, result };
}

function runStartedInstaller(profile) {
  const installDir = mkdtempSync(join(tmpdir(), "company-os-companion-started-"));
  const fakeBin = join(installDir, "fake-bin");
  mkdirSync(fakeBin);
  for (const [name, source] of [
    ["docker", "#!/usr/bin/env bash\nexit 0\n"],
    ["curl", "#!/usr/bin/env bash\nprintf '{\"postgres_ok\":true}\\n'\n"],
  ]) {
    const path = join(fakeBin, name);
    writeFileSync(path, source, "utf8");
    chmodSync(path, 0o755);
  }
  const result = spawnSync(
    "bash",
    [installer, "--dir", installDir, "--profile", profile, "--no-open"],
    {
      cwd: root,
      encoding: "utf8",
      env: { ...process.env, PATH: `${fakeBin}:${process.env.PATH ?? ""}` },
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
  assert.match(workflow, /image_version: \$\{\{ steps\.meta\.outputs\.version \}\}/);
  assert.match(workflow, /needs\.manifest\.outputs\.image_version/);
  assert.doesNotMatch(workflow, /COMPANY_OS_IMAGE:.*github\.ref_name/);
  assert.match(workflow, /publish-mcp:\n[\s\S]*needs: \[smoke\]/);
  assert.match(workflow, /if: startsWith\(github\.ref, 'refs\/tags\/v'\)/);
  assert.match(workflow, /expected_version="\$\{GITHUB_REF_NAME#v\}"/);
  assert.match(workflow, /npm publish --provenance/);
  assert.ok(actionRefs.length > 0);
  for (const actionRef of actionRefs) {
    assert.match(actionRef, /@[0-9a-f]{40}$/, `release action must be pinned: ${actionRef}`);
  }
  assert.match(workflow, /publish-mcp:[\s\S]*?permissions:[\s\S]*?id-token:\s*write/);
  assert.doesNotMatch(workflow.slice(0, workflow.indexOf("jobs:")), /id-token:\s*write/);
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
