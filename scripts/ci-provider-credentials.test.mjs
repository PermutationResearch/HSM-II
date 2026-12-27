import assert from "node:assert/strict";
import { mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync, existsSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { spawnSync } from "node:child_process";
import test from "node:test";

const workflow = readFileSync(
  process.env.HSM_CI_WORKFLOW_FIXTURE ??
    new URL("../.github/workflows/ci-cognitive-infra.yml", import.meta.url),
  "utf8",
);
const credentials = [
  "OPENAI_API_KEY",
  "ANTHROPIC_API_KEY",
  "XAI_API_KEY",
  "OPENROUTER_API_KEY",
  "OLLAMA_URL",
];

function commandFor(name) {
  const start = workflow.indexOf(`- name: ${name}\n`);
  assert.notEqual(start, -1, `missing workflow step: ${name}`);
  const lines = workflow.slice(start).split("\n");
  const run = lines.findIndex((line) => /^\s+run: \|\s*$/.test(line));
  assert.ok(run > 0, `missing shell command: ${name}`);
  const body = [];
  for (const line of lines.slice(run + 1)) {
    if (line.trim() && !line.startsWith("          ")) break;
    body.push(line.slice(10));
  }
  return body.join("\n");
}

function runStep(kind, provider, configured, externalExit = 0) {
  const directory = mkdtempSync(join(tmpdir(), "hsm-ci-provider-"));
  try {
    mkdirSync(join(directory, "scripts"));
    const probe =
      'printf "provider invoked\\n" >> "$CI_PROVIDER_TRACE"\nexit "$CI_PROVIDER_EXIT"\n';
    for (const script of ["smoke_e2e.sh", "context_benchmark.sh"]) {
      writeFileSync(join(directory, "scripts", script), probe);
    }
    writeFileSync(
      join(directory, "scripts/ci-budget.mjs"),
      readFileSync(new URL("./ci-budget.mjs", import.meta.url)),
    );
    const trace = join(directory, "provider-trace");
    const env = {
      ...process.env,
      CI_PROVIDER_TRACE: trace,
      CI_PROVIDER_EXIT: String(externalExit),
      CI_TIMING_FILE: join(directory, "timings.jsonl"),
    };
    for (const key of credentials) delete env[key];
    if (configured) env[configured] = "fixture-configured-value";
    const name =
      kind === "smoke"
        ? "Provider smoke (${{ matrix.provider }})"
        : "Context assembly benchmark (${{ matrix.provider }})";
    const command = commandFor(name)
      .replaceAll("${{ matrix.provider }}", provider)
      .replaceAll("${{ github.event_name == 'pull_request' && '60' || '150' }}", "60");
    const result = spawnSync("bash", ["-c", command], { cwd: directory, env, encoding: "utf8" });
    assert.ifError(result.error);
    return {
      status: result.status,
      output: result.stdout + result.stderr,
      invoked: existsSync(trace),
    };
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
}

for (const [provider, credential] of [
  ["openai", "OPENAI_API_KEY"],
  ["anthropic", "ANTHROPIC_API_KEY"],
  ["xai", "XAI_API_KEY"],
  ["openrouter", "OPENROUTER_API_KEY"],
  ["ollama", "OLLAMA_URL"],
]) {
  test(`${provider} smoke fails when its credential is missing`, () => {
    const result = runStep("smoke", provider);
    assert.equal(result.status, 1, result.output);
    assert.ok(result.output.includes(credential), result.output);
    assert.equal(result.invoked, false, "missing configuration must not invoke a paid provider");
  });
  test(`${provider} smoke runs when configured`, () => {
    const result = runStep("smoke", provider, credential);
    assert.equal(result.status, 0, result.output);
    assert.equal(result.invoked, true);
  });
}

for (const [provider, credential] of [
  ["openai", "OPENAI_API_KEY"],
  ["anthropic", "ANTHROPIC_API_KEY"],
  ["ollama", "OLLAMA_URL"],
]) {
  test(`${provider} context benchmark fails when its credential is missing`, () => {
    const result = runStep("context", provider);
    assert.equal(result.status, 1, result.output);
    assert.ok(result.output.includes(credential), result.output);
    assert.equal(result.invoked, false);
  });
  test(`${provider} context benchmark runs when configured`, () => {
    const result = runStep("context", provider, credential);
    assert.equal(result.status, 0, result.output);
    assert.equal(result.invoked, true);
  });
}

for (const kind of ["smoke", "context"]) {
  test(`${kind} preserves a local inference failure`, () => {
    const result = runStep(kind, "ollama", "OLLAMA_URL", 17);
    assert.equal(result.status, 17, result.output);
    assert.equal(result.invoked, true);
  });
  test(`${kind} preserves an external failure`, () => {
    const result = runStep(kind, "openai", "OPENAI_API_KEY", 17);
    assert.equal(result.status, 17, result.output);
    assert.equal(result.invoked, true);
  });
}
