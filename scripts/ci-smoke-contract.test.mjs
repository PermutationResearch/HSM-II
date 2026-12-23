import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

const script = readFileSync(
  process.env.HSM_CI_SMOKE_SCRIPT ?? new URL("./smoke_e2e.sh", import.meta.url),
  "utf8",
);
const externalCargo = String.raw`#!/usr/bin/env python3
import json, os, sys
from pathlib import Path
a = sys.argv[1:]
with open(os.environ["FAKE_TRACE"], "a") as log:
    log.write(json.dumps({"tool":"cargo", "args":a, "provider":os.environ.get("HSM_LLM_PROVIDER_ORDER"), "retries":os.environ.get("HSM_LLM_MAX_RETRIES"), "cache":os.environ.get("HSM_EVAL_CACHE_DIR")})+"\n")
if a[0] == "build": sys.exit(0)
if a[0] == "test": sys.exit(int(os.environ.get("FAKE_CANONICAL_EXIT", "0")))
binary = a[a.index("--bin")+1]
def flag(name): return a[a.index(name)+1]
if binary == "personal_agent":
    if a[-1] == "bootstrap": Path("world_state.ladybug.bincode").write_bytes(b"mock external schema")
    sys.exit(0)
if binary == "hsm_trace2skill":
    if "import-eval" in a: Path(flag("--out")).write_text('{"outcome":"Success"}\n')
    elif "merge" in a: Path(flag("--out")).write_text(json.dumps({"title":"fixture", "principle":"fixture", "trajectory_ids":["fixture-1"]}))
    elif "apply" in a:
        p = Path("world_state.ladybug.bincode")
        if not p.exists(): sys.exit(7)
        p.write_bytes(p.read_bytes()+b" applied")
    sys.exit(0)
if binary != "hsm-eval": sys.exit(9)
if "--json" in a:
    destination=Path(flag("--json")); suite=flag("--suite")
    report={"improvement":{"keyword_score_delta":0,"recall_score_delta":0,"rubric_composite_delta":0},"baseline":{"avg_latency_ms":1,"error_rate":0,"total_llm_calls":1},"hsm":{"avg_latency_ms":1,"error_rate":0,"total_llm_calls":1}}
    behavior=os.environ.get("FAKE_CONTEXT_BEHAVIOR", "success")
    for side in ("baseline","hsm"):
        if behavior==side+"-error": report[side]["error_rate"]=1
        if behavior==side+"-zero-calls": report[side]["total_llm_calls"]=0
    if behavior=="quality-regression": report["improvement"]["keyword_score_delta"]=-1
    if behavior=="latency-regression": report["hsm"]["avg_latency_ms"]=3
    destination.with_name(destination.stem+"_"+suite+".json").write_text(json.dumps(report))
    sys.exit(int(os.environ.get("FAKE_CONTEXT_EXIT","0")))
root=Path(flag("--artifacts")); root.mkdir(parents=True, exist_ok=True)
behavior=os.environ.get("FAKE_BEHAVIOR", "success")
suites=["memory","tool","council"]
if behavior=="missing-suite": suites.pop()
manifest={"suites":suites,"task_count":len(suites),"turn_count":len(suites)}
if behavior=="zero-turns": manifest["turn_count"]=0
if behavior=="bad-count": manifest["turn_count"]+=1
(root/"manifest.json").write_text(json.dumps(manifest))
for suite in suites:
    directory=root/suite; directory.mkdir()
    for side in ("baseline","hsm"):
        row={"task_id":suite+"-1","turn_index":0,"session":1,"response":"fixture response","error":None,"llm_calls":1}
        if behavior=="turn-error": row["error"]="provider refused request"
        rows=[] if behavior=="zero-turns" or (behavior=="missing-turn" and side=="baseline" and suite=="memory") else [row]
        (directory/("turns_"+side+".jsonl")).write_text("".join(json.dumps(row)+"\n" for row in rows))
        provider="unintended" if behavior=="wrong-provider" else os.environ.get("HSM_LLM_PROVIDER_ORDER","openai")
        if behavior!="cache-only": print("INFO hyper_stigmergy::llm::client: LLM request succeeded provider="+provider+" model=fixture")
`;
const externalCurl = String.raw`#!/usr/bin/env python3
import json, os, sys
with open(os.environ["FAKE_TRACE"], "a") as log: log.write(json.dumps({"tool":"curl","args":sys.argv[1:]})+"\n")
sys.exit(0 if sys.argv[-1] == os.environ.get("OLLAMA_URL", "").rstrip("/")+"/api/tags" and not os.environ.get("FAKE_CURL_FAIL") else 1)
`;

function fixture(t) {
  const root = mkdtempSync(join(tmpdir(), "ci-smoke-contract-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  mkdirSync(join(root, "scripts"));
  mkdirSync(join(root, "bin"));
  writeFileSync(join(root, "scripts/smoke_e2e.sh"), script);
  writeFileSync(
    join(root, "scripts/context_benchmark.sh"),
    readFileSync(
      process.env.HSM_CI_CONTEXT_SCRIPT ?? new URL("./context_benchmark.sh", import.meta.url),
    ),
  );
  writeFileSync(
    join(root, "scripts/ci-cognitive-artifact.mjs"),
    readFileSync(new URL("./ci-cognitive-artifact.mjs", import.meta.url)),
  );
  writeFileSync(join(root, "scripts/cargo-reliable.sh"), 'exec cargo "$@"\n');
  for (const [name, body] of [
    ["cargo", externalCargo],
    ["curl", externalCurl],
  ]) {
    writeFileSync(join(root, "bin", name), body);
    chmodSync(join(root, "bin", name), 0o755);
  }
  // This opaque placeholder is consumed only by the fake external Rust CLI.
  // These shell tests do not claim a valid bincode schema or real persistence.
  const world = join(root, "synthetic-placeholder.bincode");
  writeFileSync(world, "mock external schema");
  const trace = join(root, "trace.jsonl");
  writeFileSync(trace, "");
  const clean = Object.fromEntries(
    Object.entries(process.env).filter(
      ([key]) =>
        !key.startsWith("GIT_") &&
        !/^(?:NODE_OPTIONS|NODE_TEST_CONTEXT|SMOKE_|OPENAI_|ANTHROPIC_|OPENROUTER_|XAI_|OLLAMA_|DEFAULT_LLM_MODEL|HSM_LLM_|HSM_EVAL_CACHE|HSM_CI_COGNITIVE_|CI_COGNITIVE_|RUST_LOG)/.test(
          key,
        ),
    ),
  );
  return {
    artifact() {
      writeFileSync(join(root, ".gitignore"), "target/\ntrace.jsonl\n");
      const git = (...args) =>
        execFileSync("git", args, { cwd: root, env: clean, encoding: "utf8" });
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
      const directory = join(root, "target", "prebuilt");
      mkdirSync(directory, { recursive: true });
      for (const name of ["hsm-eval", "hsm_trace2skill"]) {
        const body = externalCargo
          .replace("a = sys.argv[1:]", `a = ["run", "--bin", "${name}", "--", *sys.argv[1:]]`)
          .replace('"tool":"cargo"', '"tool":"native"');
        writeFileSync(join(directory, name), body);
        chmodSync(join(directory, name), 0o755);
      }
      writeFileSync(join(directory, "world.bincode"), "mock external schema");
      const result = spawnSync(
        process.execPath,
        [
          "scripts/ci-cognitive-artifact.mjs",
          "create",
          "--directory",
          directory,
          "--revision",
          revision,
          "--variant",
          "default",
          "--toolchain",
          "rustc fixture",
          "--target",
          "x86_64-unknown-linux-gnu",
          "--platform",
          "Linux/X64",
          "--run-id",
          "42",
          "--attempt",
          "1",
        ],
        { cwd: root, env: clean, encoding: "utf8" },
      );
      assert.equal(result.status, 0, result.stderr);
      return {
        HSM_CI_COGNITIVE_ARTIFACT_DIR: directory,
        GITHUB_SHA: revision,
        GITHUB_RUN_ID: "42",
        GITHUB_RUN_ATTEMPT: "1",
        CI_COGNITIVE_TOOLCHAIN: "rustc fixture",
        CI_COGNITIVE_TARGET: "x86_64-unknown-linux-gnu",
        RUNNER_OS: "Linux",
        RUNNER_ARCH: "X64",
      };
    },
    run(overrides = {}, entrypoint = "smoke_e2e.sh") {
      const child = spawnSync("bash", [`scripts/${entrypoint}`], {
        cwd: root,
        encoding: "utf8",
        env: {
          ...clean,
          PATH: `${join(root, "bin")}:${process.env.PATH}`,
          FAKE_TRACE: trace,
          SMOKE_WORLD_FIXTURE: world,
          SMOKE_RUN_LLM: "1",
          SMOKE_PROVIDER: "openai",
          OPENAI_API_KEY: "fixture-key",
          DEFAULT_LLM_MODEL: "fixture-model",
          ...overrides,
        },
      });
      assert.ifError(child.error);
      return {
        ...child,
        calls: readFileSync(trace, "utf8").split("\n").filter(Boolean).map(JSON.parse),
      };
    },
  };
}

test("prebuilt smoke and context execute verified native payloads without Cargo or fallback", (t) => {
  for (const entrypoint of ["smoke_e2e.sh", "context_benchmark.sh"]) {
    const repo = fixture(t);
    const artifact = repo.artifact();
    const result = repo.run(artifact, entrypoint);
    assert.equal(result.status, 0, result.stdout + result.stderr);
    assert.ok(result.calls.some(({ tool }) => tool === "native"));
    assert.ok(result.calls.every(({ tool }) => tool !== "cargo"));
  }
});

test("corrupt or foreign prebuilt artifacts fail before either native execution or a rebuild", (t) => {
  for (const entrypoint of ["smoke_e2e.sh", "context_benchmark.sh"]) {
    const repo = fixture(t);
    const artifact = repo.artifact();
    writeFileSync(join(artifact.HSM_CI_COGNITIVE_ARTIFACT_DIR, "hsm-eval"), "corrupt bytes");
    const result = repo.run(artifact, entrypoint);
    assert.notEqual(result.status, 0, result.stdout + result.stderr);
    assert.match(result.stderr, /hash\/size mismatch/);
    assert.equal(result.calls.length, 0);
  }
});

test("prebuilt context propagates native eval failures without retry", (t) => {
  const repo = fixture(t);
  const artifact = repo.artifact();
  const result = repo.run({ ...artifact, FAKE_CONTEXT_EXIT: "17" }, "context_benchmark.sh");
  assert.equal(result.status, 17, result.stdout + result.stderr);
  assert.equal(result.calls.length, 1);
  assert.equal(result.calls[0].tool, "native");
});

for (const side of ["baseline", "hsm"]) {
  for (const failure of ["error", "zero-calls"]) {
    test(`context refuses ${side} ${failure} even when quality deltas and latency pass`, (t) => {
      const result = fixture(t).run(
        { FAKE_CONTEXT_BEHAVIOR: `${side}-${failure}` },
        "context_benchmark.sh",
      );
      assert.notEqual(result.status, 0, result.stdout + result.stderr);
      assert.match(result.stdout, /context_benchmark FAILED/);
      assert.match(
        result.stdout,
        failure === "error" ? /error rate must be zero/ : /at least one LLM call/,
      );
      assert.equal(result.calls.length, 1, "benchmark must execute once without retry");
    });
  }
}

test("context preserves quality and latency regression thresholds after error checks", (t) => {
  for (const behavior of ["quality-regression", "latency-regression"]) {
    const result = fixture(t).run({ FAKE_CONTEXT_BEHAVIOR: behavior }, "context_benchmark.sh");
    assert.notEqual(result.status, 0, result.stdout + result.stderr);
    assert.match(result.stdout, /keyword delta|latency ratio/);
  }
});

test("standalone context overrides inherited cache replay and retry settings", (t) => {
  const result = fixture(t).run(
    { HSM_EVAL_CACHE_DIR: "/unused/inherited/cache", HSM_LLM_MAX_RETRIES: "9" },
    "context_benchmark.sh",
  );
  assert.equal(result.status, 0, result.stdout + result.stderr);
  assert.equal(result.calls.length, 1);
  assert.equal(result.calls[0].cache, "");
  assert.equal(result.calls[0].retries, "0");
});

test("prebuilt consumers refuse modes that would silently rebuild another profile or chat tests", (t) => {
  for (const flag of ["SMOKE_CHAT", "SMOKE_CHECK_LBUG"]) {
    const repo = fixture(t);
    const result = repo.run({ ...repo.artifact(), [flag]: "1" });
    assert.notEqual(result.status, 0, result.stdout + result.stderr);
    assert.match(result.stderr, /prebuilt consumers require|separate lbug compile gate/);
    assert.equal(
      result.calls.length,
      0,
      `${flag} must fail before any model call or Cargo fallback`,
    );
  }
});

test("XAI and OpenRouter credentials can execute their intended provider without unrelated keys", (t) => {
  for (const [provider, key] of [
    ["xai", "XAI_API_KEY"],
    ["openrouter", "OPENROUTER_API_KEY"],
  ]) {
    const result = fixture(t).run({
      SMOKE_PROVIDER: provider,
      OPENAI_API_KEY: "",
      [key]: "fixture-key",
    });
    assert.equal(result.status, 0, result.stdout + result.stderr);
    const evalCall = result.calls.find(({ args }) => args.includes("--artifacts"));
    assert.equal(evalCall.provider, provider);
    assert.equal(evalCall.retries, "0");
    assert.equal(evalCall.cache, "");
  }
});

test("Ollama preflight uses its configured endpoint exactly once", (t) => {
  const result = fixture(t).run({
    SMOKE_PROVIDER: "ollama",
    OPENAI_API_KEY: "",
    OLLAMA_MODEL: "fixture-model",
    OLLAMA_URL: "http://configured-ollama.invalid:1234",
  });
  assert.equal(result.status, 0, result.stdout + result.stderr);
  const calls = result.calls.filter(({ tool }) => tool === "curl");
  assert.equal(calls.length, 1);
  assert.equal(calls[0].args.at(-1), "http://configured-ollama.invalid:1234/api/tags");
});

test("provider pinning defeats an inherited fallback chain even when other credentials exist", (t) => {
  const result = fixture(t).run({
    SMOKE_PROVIDER: "anthropic",
    ANTHROPIC_API_KEY: "fixture-key",
    HSM_LLM_PROVIDER_ORDER: "openai,anthropic",
  });
  assert.equal(result.status, 0, result.stdout + result.stderr);
  assert.equal(result.calls.find(({ args }) => args.includes("--artifacts")).provider, "anthropic");
});

for (const behavior of [
  "turn-error",
  "missing-turn",
  "bad-count",
  "zero-turns",
  "missing-suite",
  "cache-only",
  "wrong-provider",
]) {
  test(`live eval stays red for ${behavior} despite nonempty trajectory artifacts`, (t) => {
    const result = fixture(t).run({ FAKE_BEHAVIOR: behavior });
    assert.notEqual(result.status, 0, `${behavior}: ${result.stdout}${result.stderr}`);
    assert.match(
      result.stderr,
      /failed or empty runtime turn|zero turns|zero tasks|every requested suite|dispatch evidence|expected \d+ turns/,
    );
  });
}

test("missing required credentials and an unavailable configured Ollama stay red before compilation", (t) => {
  const missing = fixture(t).run({ OPENAI_API_KEY: "" });
  assert.notEqual(missing.status, 0);
  assert.match(missing.stderr, /requires OPENAI_API_KEY/);
  assert.ok(missing.calls.every(({ tool }) => tool !== "cargo"));
  const unavailable = fixture(t).run({
    SMOKE_PROVIDER: "ollama",
    OLLAMA_MODEL: "fixture-model",
    OLLAMA_URL: "http://configured.invalid",
    FAKE_CURL_FAIL: "1",
  });
  assert.notEqual(unavailable.status, 0);
  assert.equal(unavailable.calls.filter(({ tool }) => tool === "curl").length, 1);
  assert.ok(unavailable.calls.every(({ tool }) => tool !== "cargo"));
});

test("retired bootstrap cannot turn into cosmetic help or omitted persistence checks", (t) => {
  const missing = fixture(t).run({ SMOKE_WORLD_FIXTURE: "", SMOKE_RUN_LLM: "0" });
  assert.notEqual(missing.status, 0);
  assert.match(missing.stderr, /verified synthetic World.*retired personal_agent bootstrap/);
  assert.equal(missing.calls.length, 0);
});

test("canonical chat invokes maintained runtime and actual CLI-process targets once without a help swap", (t) => {
  const result = fixture(t).run({ SMOKE_CHAT: "1" });
  assert.equal(result.status, 0, result.stdout + result.stderr);
  const tests = result.calls.filter(({ tool, args }) => tool === "cargo" && args[0] === "test");
  assert.deepEqual(
    tests.map(({ args }) => args),
    [
      [
        "test",
        "--locked",
        "-p",
        "hsm-agent-runtime",
        "--test",
        "conformance",
        "--",
        "--include-ignored",
      ],
      [
        "test",
        "--locked",
        "-p",
        "hsm-agent-cli",
        "--test",
        "headless_streaming_json",
        "--",
        "--include-ignored",
      ],
    ],
  );
  const failed = fixture(t).run({ SMOKE_CHAT: "1", FAKE_CANONICAL_EXIT: "17" });
  assert.equal(failed.status, 17, failed.stdout + failed.stderr);
  assert.equal(
    failed.calls.filter(({ args }) => args[0] === "test").length,
    1,
    "no retry or second target after failure",
  );
});

test("the public shell retains both eval/Trace2Skill feature variants and the real apply invocation", (t) => {
  const result = fixture(t).run();
  assert.equal(result.status, 0, result.stdout + result.stderr);
  assert.ok(
    result.calls.some(
      ({ tool, args }) =>
        tool === "cargo" &&
        args[0] === "build" &&
        args.includes("ollama-provider,tui-surfaces") &&
        args.includes("hsm-eval") &&
        args.includes("hsm_trace2skill"),
    ),
  );
  for (const binary of ["hsm-eval", "hsm_trace2skill"]) {
    assert.ok(
      result.calls.some(
        ({ tool, args }) =>
          tool === "cargo" &&
          args[0] === "run" &&
          args.includes(binary) &&
          !args.includes("--features"),
      ),
      binary,
    );
  }
  assert.ok(result.calls.some(({ args }) => args.includes("apply") && args.includes("--merged")));
});
