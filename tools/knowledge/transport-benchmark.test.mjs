// No live accounts. Exercise the real Rust binary and reject misleading usage.
import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { mkdtempSync, mkdirSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { promisify } from "node:util";
import { bench } from "./worker-pair.mjs";

function fixture(t) {
  const home = realpathSync(mkdtempSync(join(tmpdir(), "worker-proof-")));
  t.after(() => rmSync(home, { recursive: true, force: true }));
  const empty = join(home, "empty");
  mkdirSync(empty);
  return { home, empty, env: { HOME: home, TMPDIR: home, PATH: "/usr/bin:/bin" } };
}

test("independent initial reads count, replayed responses and inconsistent tokens do not", async (t) => {
  const f = fixture(t);
  const OMP_BIN = join(f.home, "fake-omp");
  const cold = {
    result: { ok: true, inputTokens: 100 },
    observations: ["prompt_cache_read_observed"],
    usage: { inputTokens: 10, cacheReadTokens: 90, cacheWriteTokens: 0, outputTokens: 2 },
  };
  const run = (phase) => {
    const pair = {
      cold: phase,
      warm: cold,
      stablePrefix: true,
      suffixChanged: true,
      promptCacheKeyStable: true,
      statefulResponsesDisabled: true,
      freshProviderSessionState: true,
      payloadStructureStable: true,
    };
    writeFileSync(
      OMP_BIN,
      "#!" +
        process.execPath +
        "\nconsole.log(JSON.stringify(" +
        JSON.stringify({ models: [{ cachePairs: [pair] }] }) +
        "));\n",
      { mode: 0o700 },
    );
    return bench("g".repeat(8192), { ...f, model: "fixture/model", OMP_BIN });
  };
  assert.equal((await run(cold)).first.cached, 90);
  await assert.rejects(
    run({ ...cold, observations: [...cold.observations, "response_cache_hit_observed"] }),
  );
  await assert.rejects(run({ ...cold, observations: [] }));
  await assert.rejects(run({ ...cold, result: { ok: true, inputTokens: 91 } }));
});

const { HSM_AGENT_BIN, AGENT_BIN, BLOOD_WEB_BIN } = process.env;
test(
  "native Blood reader to headless HSM transport keeps four independent tasks and one shared routing hint",
  {
    skip: !(HSM_AGENT_BIN && AGENT_BIN && BLOOD_WEB_BIN) && "Supply the trusted fixture binaries",
  },
  async (t) => {
    const { env } = fixture(t);
    const { stdout } = await promisify(execFile)(
      process.execPath,
      [join(import.meta.dirname, "transport-benchmark.mjs"), "--offline"],
      { env: { ...env, HSM_AGENT_BIN, AGENT_BIN, BLOOD_WEB_BIN }, timeout: 60000 },
    );
    const calls = stdout
      .trim()
      .split("\n")
      .map((s) => JSON.parse(s));
    for (const arm of ["before", "after"]) {
      assert.deepEqual(
        calls.filter((c) => c.arm === arm).map((c) => c.worker),
        [0, 1, 2, 3],
      );
    }
  },
);

test(
  "isolated HSM workers reject a reviewed file before opening a connection",
  {
    skip: !HSM_AGENT_BIN && "Supply trusted Rust binary",
  },
  async (t) => {
    const { home, env } = fixture(t);
    const file = join(home, "sample");
    writeFileSync(file, "synthetic reference");
    const binding = JSON.stringify({
      schema: "hsm.company_os.host_model_binding.v1",
      provider: "openrouter",
      model: "fake-model",
      source: "company_adopted_fallback",
      effective_model: "fake-model",
      attestation: { authority: "company_os", reference: "company_active_model:fake-model" },
      fallback_policy: "company_adopted",
      fallback_reason: "headless test fallback",
      requested_model: null,
    });
    await assert.rejects(
      promisify(execFile)(
        HSM_AGENT_BIN,
        [
          "--project-reference",
          file,
          "--model",
          "fake-model",
          "--prompt",
          "test",
          "--provider-base-url",
          "http://127.0.0.1:9/v1",
        ],
        {
          cwd: home,
          env: {
            ...env,
            HSM_AGENT_VERIFIED_HOST_MODEL_BINDING: binding,
            AGENT_PROJECT_MODE: "isolated",
          },
        },
      ),
      /project references are disabled in isolated jobs/,
    );
  },
);
