import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";

const workflowPath =
  process.env.HSM_CI_COGNITIVE_WORKFLOW ??
  fileURLToPath(new URL("../.github/workflows/ci-cognitive-infra.yml", import.meta.url));
const source = readFileSync(workflowPath, "utf8");
const parsed = spawnSync(
  process.env.HSM_CI_BUN ?? "bun",
  [
    "-e",
    "console.log(JSON.stringify(Bun.YAML.parse(await Bun.file(process.argv[1]).text())))",
    workflowPath,
  ],
  { encoding: "utf8" },
);
assert.equal(parsed.status, 0, parsed.stderr);
const workflow = JSON.parse(parsed.stdout);
const jobs = workflow.jobs;
const allVendors = ["openai", "anthropic", "xai", "openrouter"];
const producers = ["cognitive-build-features", "cognitive-build-default"];
const consumers = ["smoke-offline", "smoke-provider-matrix", "context-benchmark"];
const bounded = [...producers, "canonical-chat", ...consumers];
const required = [...producers, "canonical-chat", "provider-credentials", ...consumers];
test("the Ollama fallback must generate a reply before each live lane can pass", () => {
  const smoke = jobs["smoke-provider-matrix"];
  const preflight = jobs["provider-credentials"];
  for (const [job, mode] of [
    [preflight, "probe"],
    [smoke, "start"],
    [jobs["context-benchmark"], "context"],
  ]) {
    assert.equal(job.env.LOCAL_OLLAMA, "${{ matrix.provider == 'ollama' && !secrets.OLLAMA_URL }}");
    assert.equal(
      job.env.OLLAMA_URL,
      "${{ matrix.provider == 'ollama' && (secrets.OLLAMA_URL || 'http://127.0.0.1:11434') || '' }}",
    );
    const step = job.steps.find(
      (candidate) => candidate.run === `bash scripts/ci-local-ollama.sh ${mode}`,
    );
    assert.equal(step.if, "env.LOCAL_OLLAMA == 'true'");
    assert.ok(!step["continue-on-error"]);
    if (mode !== "probe") {
      assert.ok(
        job.steps.indexOf(step) <
          job.steps.indexOf(stepNamed(job, "Enforce complete setup budget")),
      );
      const stop = stepNamed(job, "Stop the runner-local Ollama service");
      assert.equal(stop.if, "always() && steps.local-ollama.outputs.pid != ''");
      assert.match(stop.run, /kill "\$SERVICE_PID"/);
    }
    const vendors = job === jobs["context-benchmark"] ? ["openai", "anthropic"] : allVendors;
    for (const provider of vendors) {
      const key = provider.toUpperCase() + "_API_KEY";
      assert.equal(
        job.env[key],
        "${{ matrix.provider == '" + provider + "' && secrets." + key + " || '' }}",
      );
    }
  }
});

test("Ollama smoke uses the model that passed the probe and preserves an external selection", () => {
  const bootstrap = readFileSync(new URL("ci-local-ollama.sh", import.meta.url), "utf8");
  const tag = "hsm-smoke:0.5b";
  assert.ok(bootstrap.includes(`probe|start) model=${tag}; limit=16`));
  assert.ok(bootstrap.includes("context) model=hsm-context:0.5b; limit=64"));
  assert.ok(bootstrap.includes('ollama create "$model"'));
  assert.ok(bootstrap.includes('reply.get("model") != sys.argv[1]'));
  assert.ok(bootstrap.includes('echo "OLLAMA_MODEL=$model" >>"${GITHUB_ENV:?}"'));
  const step = stepNamed(jobs["smoke-provider-matrix"], "Provider smoke (${{ matrix.provider }})");
  const script = step.run.replaceAll("${{ matrix.provider }}", "ollama");
  for (const model of [tag, "team-model:latest"]) {
    const result = shell(
      'node() { printf "%s %s %s" "$SMOKE_PROVIDER" "$OLLAMA_MODEL" "$SMOKE_RUN_LLM"; }\n' + script,
      { OLLAMA_MODEL: model, OLLAMA_URL: "http://127.0.0.1:11434" },
    );
    assert.equal(result.status, 0, result.stderr);
    assert.equal(result.stdout, `ollama ${model} 1`);
  }
});

test("the local Ollama bootstrap refuses a remote URL before downloading anything", (t) => {
  const script = fileURLToPath(new URL("ci-local-ollama.sh", import.meta.url));
  const result = spawnSync("bash", [script, "probe"], {
    env: {
      PATH: process.env.PATH,
      OLLAMA_URL: "https://remote.invalid",
      RUNNER_TEMP: temporary(t),
    },
    encoding: "utf8",
  });
  assert.equal(result.status, 1);
  assert.match(result.stderr, /expected the local Ollama URL|requires Linux x86_64/);
});

const budgetExpression = "${{ github.event_name == 'pull_request' && '60' || '150' }}";
const needs = (job) => (typeof job.needs === "string" ? [job.needs] : (job.needs ?? []));
const commands = (job) =>
  job.steps
    .filter((step) => step.run)
    .map((step) => step.run)
    .join("\n");
const stepNamed = (job, name) => {
  const step = job.steps.find((candidate) => candidate.name === name);
  assert.ok(step, `missing public workflow step ${name}`);
  return step;
};
function temporary(t) {
  const directory = mkdtempSync(join(tmpdir(), "ci-cognitive-sharing-"));
  t.after(() => rmSync(directory, { recursive: true, force: true }));
  return directory;
}
function shell(command, env = {}, cwd) {
  const clean = Object.fromEntries(
    Object.entries(process.env).filter(
      ([name]) => !name.startsWith("GIT_") && !["NODE_OPTIONS", "NODE_TEST_CONTEXT"].includes(name),
    ),
  );
  const result = spawnSync(
    "bash",
    ["-euo", "pipefail", "-c", command.replaceAll(budgetExpression, "60")],
    { cwd, env: { ...clean, ...env }, encoding: "utf8" },
  );
  assert.ifError(result.error);
  return result;
}

test("both exact Cargo feature compositions are parallel required producers", () => {
  for (const id of producers) {
    assert.ok(jobs[id], `missing compile producer ${id}`);
    assert.deepEqual(needs(jobs[id]), [], `${id} must not serialize the other compile variant`);
    assert.match(jobs[id]["runs-on"], /vars\.CI_RUNNER_LINUX_8_CORE/);
    assert.equal(jobs[id].if, undefined, `${id} cannot skip a revision`);
  }
  const expanded = commands(jobs[producers[0]]);
  const standard = commands(jobs[producers[1]]);
  assert.match(
    expanded,
    /cargo build[^\n]*--locked[^\n]*--features ollama-provider,tui-surfaces[^\n]*--bin hsm-eval --bin hsm_trace2skill/,
  );
  assert.match(standard, /cargo build[^\n]*--locked[^\n]*--bin hsm-eval --bin hsm_trace2skill/);
  assert.doesNotMatch(standard, /--features|--no-default-features|--release/);
  assert.match(
    standard,
    /cargo-reliable\.sh test --locked --test ci_smoke_world_fixture -- --include-ignored/,
  );
  for (const id of producers) {
    const cache = jobs[id].steps.find((step) => step.uses?.startsWith("Swatinem/rust-cache@"));
    assert.equal(cache.with["save-if"], "${{ github.ref == 'refs/heads/main' }}");
    assert.equal(cache.with["cache-on-failure"], true);
    assert.ok(
      cache.with["shared-key"].includes(id.endsWith("features") ? "ollama-tui" : "default"),
    );
  }
});

test("the producer actually seals a current-run executable tar after the synthetic fixture command", (t) => {
  const root = temporary(t);
  const scripts = join(root, "scripts");
  const bin = join(root, "bin");
  const runner = join(root, "runner");
  for (const path of [scripts, bin, runner]) mkdirSync(path);
  writeFileSync(join(root, ".gitignore"), "target/\nrunner/\ntrace\n");
  for (const name of ["ci-budget.mjs", "ci-cognitive-artifact.mjs"])
    writeFileSync(join(scripts, name), readFileSync(new URL(`./${name}`, import.meta.url)));
  writeFileSync(join(scripts, "cargo-reliable.sh"), 'exec cargo "$@"\n');
  writeFileSync(
    join(bin, "cargo"),
    `#!/usr/bin/env python3
import os, sys
from pathlib import Path
with open('trace','a') as f: f.write(' '.join(sys.argv[1:])+'\\n')
if sys.argv[1]=='test': Path(os.environ['HSM_SMOKE_WORLD_FIXTURE_OUT']).write_text('opaque fixture produced by external Rust seam')
if sys.argv[1]=='build':
    Path('target/debug').mkdir(parents=True, exist_ok=True)
    for name in ['hsm-eval','hsm_trace2skill']:
        p=Path('target/debug')/name; p.write_text('#!/bin/sh\\nexit 0\\n'); p.chmod(0o755)
`,
  );
  chmodSync(join(bin, "cargo"), 0o755);
  const gitEnv = Object.fromEntries(
    Object.entries(process.env).filter(([name]) => !name.startsWith("GIT_")),
  );
  const git = (...args) => execFileSync("git", args, { cwd: root, env: gitEnv, encoding: "utf8" });
  git("init", "-q");
  git("add", ".");
  git(
    "-c",
    "user.name=Fixture",
    "-c",
    "user.email=fixture@example.invalid",
    "commit",
    "-qm",
    "source",
  );
  const revision = git("rev-parse", "HEAD").trim();
  const job = jobs["cognitive-build-default"];
  const fixture = stepNamed(
    job,
    "Bootstrap, reload and apply a synthetic World through the actual CLI",
  );
  assert.equal(
    fixture.env.HSM_SMOKE_WORLD_FIXTURE_OUT,
    "${{ runner.temp }}/cognitive-default/world.bincode",
  );
  const build = stepNamed(
    job,
    "Build default-feature runtime binaries and seal the current-run payload",
  );
  const result = shell(
    `${fixture.run}\n${build.run}`,
    {
      PATH: `${bin}:${process.env.PATH}`,
      RUNNER_TEMP: runner,
      HSM_SMOKE_WORLD_FIXTURE_OUT: join(runner, "cognitive-default/world.bincode"),
      GITHUB_SHA: revision,
      GITHUB_RUN_ID: "42",
      GITHUB_RUN_ATTEMPT: "1",
      RUNNER_OS: "Linux",
      RUNNER_ARCH: "X64",
      CI_COGNITIVE_TOOLCHAIN: "rustc fixture",
      CI_COGNITIVE_TARGET: "x86_64-unknown-linux-gnu",
    },
    root,
  );
  assert.equal(result.status, 0, result.stdout + result.stderr);
  assert.deepEqual(readFileSync(join(root, "trace"), "utf8").trim().split("\n"), [
    "test --locked --test ci_smoke_world_fixture -- --include-ignored",
    "build -q --locked -p hyper-stigmergy --bin hsm-eval --bin hsm_trace2skill",
  ]);
  const archive = execFileSync("tar", ["-tvf", join(runner, "cognitive-default.tar")], {
    encoding: "utf8",
  });
  assert.match(archive, /rwx[^\n]*hsm-eval/);
  const manifest = JSON.parse(readFileSync(join(runner, "cognitive-default/manifest.json")));
  assert.equal(manifest.revision, revision);
  assert.equal(manifest.run, "42");
  assert.equal(manifest.attempt, "1");
  assert.equal(manifest.toolchain, "rustc fixture");
  assert.equal(manifest.target, "x86_64-unknown-linux-gnu");
  assert.equal(manifest.platform, "Linux/X64");
  assert.equal(manifest.profile, "dev");
  assert.deepEqual(manifest.features, ["default"]);
  assert.equal(job.outputs.toolchain, "${{ steps.toolchain.outputs.rustc }}");
  assert.equal(job.outputs.target, "${{ steps.toolchain.outputs.target }}");
  const upload = job.steps.find((step) => step.uses?.startsWith("actions/upload-artifact@"));
  assert.equal(
    upload.with.name,
    "cognitive-default-${{ github.run_id }}-${{ github.run_attempt }}",
  );
  assert.equal(upload.with["if-no-files-found"], "error");
});

test("the live plan selects real inference without keys and keeps every configured vendor", (t) => {
  const plan = jobs["provider-plan"];
  assert.deepEqual(needs(plan), []);
  assert.equal(plan.steps.length, 1);
  const step = plan.steps[0];
  assert.equal(step.id, "plan");
  assert.equal(
    step.env.REQUIRE_ALL,
    "${{ github.event_name == 'workflow_dispatch' || (github.event_name == 'push' && github.ref == 'refs/heads/main') }}",
  );
  for (const provider of allVendors) {
    const name = provider.toUpperCase();
    assert.equal(step.env["HAS_" + name], "${{ secrets." + name + "_API_KEY != '' }}");
  }
  for (const [job, output] of [
    ["provider-credentials", "smoke"],
    ["smoke-provider-matrix", "smoke"],
    ["context-benchmark", "context"],
  ]) {
    assert.equal(plan.outputs[output], "${{ steps.plan.outputs." + output + " }}");
    assert.equal(
      jobs[job].strategy.matrix.provider,
      "${{ fromJSON(needs.provider-plan.outputs." + output + ") }}",
    );
  }
  for (const [configured, strict, smoke, context] of [
    [[], false, ["ollama"], ["ollama"]],
    [["xai"], false, ["xai", "ollama"], ["ollama"]],
    [["anthropic", "openrouter"], false, ["anthropic", "openrouter", "ollama"], ["anthropic"]],
    [allVendors, false, [...allVendors, "ollama"], ["openai", "anthropic"]],
    [[], true, [...allVendors, "ollama"], ["openai", "anthropic"]],
  ]) {
    const root = temporary(t);
    const env = {
      GITHUB_OUTPUT: join(root, "output"),
      GITHUB_STEP_SUMMARY: join(root, "summary"),
      REQUIRE_ALL: String(strict),
    };
    for (const name of allVendors)
      env["HAS_" + name.toUpperCase()] = String(configured.includes(name));
    const result = shell(step.run, env, root);
    assert.equal(result.status, 0, result.stderr);
    assert.equal(
      readFileSync(env.GITHUB_OUTPUT, "utf8"),
      "smoke=" + JSON.stringify(smoke) + "\ncontext=" + JSON.stringify(context) + "\n",
    );
    assert.ok(readFileSync(env.GITHUB_STEP_SUMMARY, "utf8").includes(context.join(", ")));
  }
});

test("the local context benchmark uses the probed model with no fallback or replay", () => {
  const step = stepNamed(
    jobs["context-benchmark"],
    "Context assembly benchmark (${{ matrix.provider }})",
  );
  const script = step.run.replaceAll("${{ matrix.provider }}", "ollama");
  for (const model of ["hsm-context:0.5b", "team-model:latest"]) {
    const result = shell(
      'node() { printf "%s %s %s %s" "$HSM_LLM_PROVIDER_ORDER" "$DEFAULT_LLM_MODEL" "$HSM_LLM_MAX_RETRIES" "$HSM_EVAL_CACHE_DIR"; }\n' +
        script,
      { OLLAMA_MODEL: model, OLLAMA_URL: "http://127.0.0.1:11434" },
    );
    assert.equal(result.status, 0, result.stderr);
    assert.equal(result.stdout, `ollama ${model} 0 `);
  }
});

test("all runtime lanes consume only the same current-run default payload", () => {
  for (const id of consumers) {
    const job = jobs[id];
    const expected = ["cognitive-build-default"];
    if (id !== "smoke-offline") expected.push("provider-plan");
    assert.deepEqual(needs(job), expected);
    assert.equal(job.if, undefined);
    assert.equal(job["continue-on-error"], undefined);
    if (job.strategy) assert.equal(job.strategy["fail-fast"], false);
    assert.match(
      stepNamed(job, "Restore executable modes from the current-run payload").run,
      /echo "HSM_CI_COGNITIVE_ARTIFACT_DIR=\$RUNNER_TEMP\/cognitive-default" >> "\$GITHUB_ENV"/,
    );
    assert.equal(
      job.env.CI_COGNITIVE_TOOLCHAIN,
      "${{ needs.cognitive-build-default.outputs.toolchain }}",
    );
    assert.equal(
      job.env.CI_COGNITIVE_TARGET,
      "${{ needs.cognitive-build-default.outputs.target }}",
    );
    const download = job.steps.find((step) => step.uses?.startsWith("actions/download-artifact@"));
    assert.equal(
      download.with.name,
      "cognitive-default-${{ github.run_id }}-${{ github.run_attempt }}",
    );
    assert.equal(download.with["run-id"], undefined, "never fetch another run's binary");
    assert.ok(job.steps.every((step) => !/rust-toolchain|rust-cache/.test(step.uses ?? "")));
    assert.doesNotMatch(
      commands(job),
      /\bcargo\s|cargo-reliable|SMOKE_CHAT=1|continue-on-error|--changed|--affected/,
    );
    assert.match(commands(job), /tar --no-same-owner -xf/);
  }
});

test("canonical chat executes both maintained whole-target suites and propagates failure", (t) => {
  const job = jobs["canonical-chat"];
  assert.deepEqual(needs(job), []);
  const command = stepNamed(job, "Maintained runtime conformance and real CLI-process chat").run;
  const root = temporary(t);
  mkdirSync(join(root, "scripts"));
  writeFileSync(
    join(root, "scripts/ci-budget.mjs"),
    readFileSync(new URL("./ci-budget.mjs", import.meta.url)),
  );
  writeFileSync(
    join(root, "scripts/cargo-reliable.sh"),
    'echo "$*" >> "$TRACE"\nexit "${CASE_EXIT:-0}"\n',
  );
  const trace = join(root, "trace");
  const result = shell(command, { TRACE: trace }, root);
  assert.equal(result.status, 0, result.stderr);
  assert.deepEqual(readFileSync(trace, "utf8").trim().split("\n"), [
    "test --locked -p hsm-agent-runtime --test conformance -- --include-ignored",
    "test --locked -p hsm-agent-cli --test headless_streaming_json -- --include-ignored",
  ]);
  const failure = shell(command, { TRACE: trace, CASE_EXIT: "17" }, root);
  assert.equal(failure.status, 17, failure.stderr);
  assert.equal(
    readFileSync(trace, "utf8").trim().split("\n").length,
    3,
    "one failed invocation, no retry",
  );
});

test("cheap credential preflight runs before build completion and refuses every absent selected key", () => {
  const job = jobs["provider-credentials"];
  assert.deepEqual(needs(job), ["provider-plan"]);
  assert.equal(job.if, undefined);
  assert.equal(job.strategy["fail-fast"], false);
  const keys = [
    "OPENAI_API_KEY",
    "ANTHROPIC_API_KEY",
    "XAI_API_KEY",
    "OPENROUTER_API_KEY",
    "OLLAMA_URL",
  ];
  const empty = Object.fromEntries(keys.map((key) => [key, ""]));
  for (const [index, provider] of [...allVendors, "ollama"].entries()) {
    const command = job.steps[0].run.replaceAll("${{ matrix.provider }}", provider);
    assert.notEqual(shell(command, empty).status, 0, `${provider} missing credential was green`);
    assert.equal(shell(command, { ...empty, [keys[index]]: "fixture-key" }).status, 0);
  }
});

for (const [gate, requiredInputs] of [
  ["offline-correctness", [...producers, "canonical-chat", "smoke-offline"]],
  [
    "live-evaluations",
    ["provider-plan", "provider-credentials", "smoke-provider-matrix", "context-benchmark"],
  ],
  ["cognitive-runtime-gate", [...required, "offline-correctness", "live-evaluations"]],
])
  test(`${gate} refuses any failed, cancelled, skipped or empty prerequisite`, () => {
    const job = jobs[gate];
    assert.ok(job, gate);
    assert.deepEqual(
      Object.values(job.env).sort(),
      requiredInputs.map((id) => `\${{ needs.${id}.result }}`).sort(),
    );
    assert.equal(job.if, "always()");
    assert.deepEqual([...needs(job)].sort(), [...requiredInputs].sort());
    const env = Object.fromEntries(
      Object.entries(job.env).map(([name, expression]) => {
        assert.ok(
          requiredInputs.some((id) => expression === `\${{ needs.${id}.result }}`),
          expression,
        );
        return [name, "success"];
      }),
    );
    assert.equal(Object.keys(env).length, requiredInputs.length);
    const command = job.steps[0].run;
    assert.equal(shell(command, env).status, 0);
    for (const name of Object.keys(env))
      for (const result of ["failure", "cancelled", "skipped", ""]) {
        assert.notEqual(
          shell(command, { ...env, [name]: result }).status,
          0,
          `${name}=${result} must stay red`,
        );
      }
  });

test("all six setup/running budgets count complete elapsed time with strict boundaries", (t) => {
  const root = temporary(t);
  const date = join(root, "date");
  writeFileSync(date, "#!/bin/sh\necho 1000\n");
  chmodSync(date, 0o755);
  // The two jobs that compile the main crate need more than the shared budget.
  const compileLimits = {
    "cognitive-build-features": { minutes: 35, running: 1800 },
    "cognitive-build-default": { minutes: 12, running: 600 },
  };
  const limits = (id) => compileLimits[id] ?? { minutes: 4, running: 150 };
  for (const id of bounded) {
    const job = jobs[id];
    const limit = limits(id);
    assert.equal(job["timeout-minutes"], limit.minutes, id);
    const setup = stepNamed(job, "Enforce complete setup budget").run;
    const running = stepNamed(job, "Enforce total running budget").run;
    for (const elapsed of [59, 60, 61]) {
      const result = shell(setup, {
        PATH: `${root}:${process.env.PATH}`,
        CI_SETUP_STARTED: String(1000 - elapsed),
        GITHUB_ENV: join(root, "env"),
      });
      assert.equal(result.status === 0, elapsed < 60, `${id} setup ${elapsed}`);
    }
    for (const elapsed of [limit.running - 1, limit.running, limit.running + 1]) {
      const result = shell(running, {
        PATH: `${root}:${process.env.PATH}`,
        CI_RUNNING_STARTED: String(1000 - elapsed),
      });
      assert.equal(result.status === 0, elapsed < limit.running, `${id} running ${elapsed}`);
    }
    assert.ok(
      job.steps.some((step) =>
        new RegExp(`ci-budget\\.mjs --seconds (${limit.running}|\\$\\{\\{)`).test(step.run ?? ""),
      ),
      id,
    );
  }
  for (const id of ["canonical-chat", ...consumers])
    assert.ok(commands(jobs[id]).includes(budgetExpression), id);
});

test("actual job-start clocks refuse missing/failed/incomplete API evidence without retry", (t) => {
  assert.equal(workflow.permissions.actions, "read");
  const root = temporary(t);
  const preload = join(root, "fetch.mjs");
  writeFileSync(
    preload,
    `import { appendFileSync } from 'node:fs';
globalThis.fetch = async () => { appendFileSync(process.env.TRACE, 'request\\n'); return { ok: process.env.RESPONSE === 'ok', status: 403, json: async () => ({ total_count: Number(process.env.COUNT), jobs: process.env.COUNT === '0' ? [] : [{ name: process.env.CI_JOB_NAME, status: 'in_progress', started_at: '2026-11-17T00:00:00Z' }] }) }; };
`,
  );
  for (const id of bounded) {
    const job = jobs[id];
    const clock = job.steps[0];
    assert.equal(clock.name, "Start setup clock from the actual job start");
    assert.equal(clock.env.CI_JOB_NAME, job.name);
    for (const [response, count, passes] of [
      ["ok", "1", true],
      ["error", "1", false],
      ["ok", "0", false],
      ["ok", "101", false],
    ]) {
      const trace = join(root, `${id}-${response}-${count}`);
      const githubEnv = `${trace}.env`;
      const child = spawnSync("bash", ["-euo", "pipefail", "-c", clock.run], {
        encoding: "utf8",
        env: {
          ...process.env,
          NODE_OPTIONS: `--import=${preload}`,
          TRACE: trace,
          RESPONSE: response,
          COUNT: count,
          CI_JOB_NAME: job.name,
          GITHUB_ENV: githubEnv,
        },
      });
      assert.equal(child.status === 0, passes, `${id}: ${child.stderr}`);
      assert.equal(readFileSync(trace, "utf8"), "request\n");
      if (passes)
        assert.match(
          readFileSync(githubEnv, "utf8"),
          /CI_SETUP_STARTED=1794873600\nHSM_CARGO_TEST_JOBS=\d+\nCARGO_BUILD_JOBS=\d+\n/,
        );
    }
  }
});

test("full-event routing and unrelated validation lanes are preserved", () => {
  assert.ok("merge_group" in workflow.on);
  assert.ok("pull_request" in workflow.on);
  assert.ok(workflow.on.push.branches.includes("main"));
  assert.equal(workflow.on.push.paths, undefined);
  assert.ok(source.includes("github.run_id || github.ref"));
  for (const id of [
    "clippy",
    "workspace-compile",
    "lib-tests",
    "minimal-native-agent",
    "runtime-baseline",
    "asupersync-candidate",
    "nightly-lbug",
  ])
    assert.ok(jobs[id], id);
  assert.match(commands(jobs["nightly-lbug"]), /--no-default-features --features lbug,full/);
});

test("cognitive clocks bind the exact check run to its name, attempt and start time", (t) => {
  const root = temporary(t);
  const preload = join(root, "job-response.mjs");
  writeFileSync(
    preload,
    `
    import { appendFileSync } from 'node:fs';
    globalThis.fetch = async (url) => {
      appendFileSync(process.env.TRACE, url + '\\n');
      return { ok: true, json: async () => JSON.parse(process.env.JOB) };
    };
  `,
  );
  const clock = jobs[producers[0]].steps[0];
  for (const id of bounded) {
    const step = jobs[id].steps[0];
    assert.equal(step.env.CI_JOB_ID, "${{ job.check_run_id }}", id);
    assert.equal(step.run, clock.run, id);
  }
  const job = {
    id: 42,
    run_id: 173,
    run_attempt: 2,
    name: jobs[producers[0]].name,
    status: "in_progress",
    started_at: "2026-11-17T00:00:00Z",
  };
  const cases = [
    {},
    { id: 43 },
    { run_id: 174 },
    { run_attempt: 1 },
    { name: "other" },
    { status: "queued" },
    { started_at: null },
  ];
  for (const [i, change] of cases.entries()) {
    const trace = join(root, "trace-" + i);
    const githubEnv = trace + ".env";
    writeFileSync(githubEnv, "");
    const child = spawnSync("bash", ["-euo", "pipefail", "-c", clock.run], {
      encoding: "utf8",
      env: {
        ...process.env,
        NODE_OPTIONS: "--import=" + preload,
        GITHUB_API_URL: "https://api.github.com",
        GITHUB_REPOSITORY: "org/repo",
        GITHUB_RUN_ID: "173",
        GITHUB_RUN_ATTEMPT: "2",
        GITHUB_ENV: githubEnv,
        CI_JOB_ID: "42",
        CI_JOB_NAME: job.name,
        TRACE: trace,
        JOB: JSON.stringify({ ...job, ...change }),
      },
    });
    assert.equal(child.status === 0, i === 0, JSON.stringify(change) + child.stderr);
    assert.equal(
      readFileSync(trace, "utf8"),
      "https://api.github.com/repos/org/repo/actions/jobs/42\n",
    );
    const written = readFileSync(githubEnv, "utf8");
    if (i === 0) assert.match(written, /^CI_SETUP_STARTED=1794873600\n/);
    else assert.equal(written, "");
  }
});

test("Rust producers use the same runner Node as their setup clock", () => {
  for (const id of producers) {
    assert.ok(!jobs[id].steps.some((step) => step.uses?.startsWith("actions/setup-node@")), id);
    assert.match(jobs[id].steps[0].run, /\bnode\b/);
  }
});

test("Rust producers retain workspace and fixture inputs while excluding unrelated payloads", (t) => {
  const directory = mkdtempSync(join(tmpdir(), "cognitive-checkout-"));
  t.after(() => rmSync(directory, { recursive: true, force: true }));
  const git = (...args) => execFileSync("git", args, { cwd: directory, encoding: "utf8" });
  const requiredFiles = [
    "Cargo.toml",
    "Cargo.lock",
    ".cargo/config.toml",
    "build.rs",
    "src/lib.rs",
    "tests/ci_smoke_world_fixture.rs",
    "crates/company-os-core/Cargo.toml",
    "research/hsm-research/src/lib.rs",
    "migrations/001.sql",
    "scripts/ci-budget.mjs",
    "scripts/ci-cognitive-artifact.mjs",
    "scripts/cargo-reliable.sh",
    "web/remotion-company-console-ad/public/proof.json",
    "claudedocs/runtime-baseline.json",
  ];
  const omitted = [
    "web/remotion-company-console-ad/public/version/audio.wav",
    "claudedocs/zeron-pi-review-01a11964/verification/native-transport/transport-tests",
    "tasks/session-integration-recovery-01a134ae/human-inventory/fixture/migrations/001.sql",
  ];
  git("init", "-q");
  for (const file of [...requiredFiles, ...omitted]) {
    mkdirSync(join(directory, file, ".."), { recursive: true });
    writeFileSync(join(directory, file), file);
  }
  git("add", "--", ...requiredFiles, ...omitted);
  for (const id of producers) {
    const checkout = jobs[id].steps.find((step) => step.uses?.startsWith("actions/checkout@"));
    assert.equal(checkout.with["sparse-checkout-cone-mode"], false);
    assert.equal(checkout.with["sparse-checkout"], "${{ env.COGNITIVE_BUILD_CHECKOUT }}");
    git(
      "sparse-checkout",
      "set",
      "--no-cone",
      ...workflow.env.COGNITIVE_BUILD_CHECKOUT.trim().split("\n"),
    );
    for (const file of requiredFiles)
      assert.equal(readFileSync(join(directory, file), "utf8"), file);
    for (const file of omitted)
      assert.throws(() => readFileSync(join(directory, file)), { code: "ENOENT" });
  }
});

test("live jobs check out the verified binary consumers without the workspace build inputs", (t) => {
  const root = temporary(t);
  const git = (...args) => execFileSync("git", args, { cwd: root, encoding: "utf8" });
  const files = [
    ".gitignore",
    "scripts/ci-budget.mjs",
    "scripts/ci-cognitive-artifact.mjs",
    "scripts/ci-local-ollama.sh",
    "scripts/smoke_e2e.sh",
    "scripts/context_benchmark.sh",
  ];
  git("init", "-q");
  mkdirSync(join(root, "scripts"));
  for (const name of [...files, "Cargo.lock", "scripts/unrelated.mjs"]) {
    writeFileSync(join(root, name), name === ".gitignore" ? "target/\n" : name);
  }
  git("add", "--", ...files, "Cargo.lock", "scripts/unrelated.mjs");
  for (const id of ["smoke-provider-matrix", "context-benchmark"]) {
    const checkout = jobs[id].steps.find((step) => step.uses?.startsWith("actions/checkout@"));
    assert.equal(checkout.with["sparse-checkout"], "${{ env.COGNITIVE_LIVE_CHECKOUT }}");
    assert.equal(checkout.with["sparse-checkout-cone-mode"], false);
    git("sparse-checkout", "set", "--no-cone", ...workflow.env.COGNITIVE_LIVE_CHECKOUT.split("\n"));
    for (const name of files) assert.ok(readFileSync(join(root, name)).length);
    for (const name of ["Cargo.lock", "scripts/unrelated.mjs"]) {
      assert.throws(() => readFileSync(join(root, name)), { code: "ENOENT" });
    }
  }
});
