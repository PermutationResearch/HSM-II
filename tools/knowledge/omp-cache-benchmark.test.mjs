// Only the local stand-in receives data, even if OMP_BIN points to a real account.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

const { AGENT_BIN, BLOOD_WEB_BIN } = process.env;
test(
  "live probe submits only the synthetic edit and distinguishes cache reads from response hits",
  {
    skip: !(AGENT_BIN && BLOOD_WEB_BIN) && "Set trusted local binary paths",
  },
  (t) => {
    const home = realpathSync.native(mkdtempSync(join(tmpdir(), "mock-omp-")));
    t.after(() => rmSync(home, { recursive: true, force: true }));
    const script = join(home, "fixture.cjs");
    mkdirSync(join(home, ".omp"));
    writeFileSync(
      script,
      "#!" +
        process.execPath +
        "\n" +
        `
    const fs = require("node:fs");
    const args = process.argv.slice(2);
    const text = fs.readFileSync(args[args.indexOf("--cache-prefix-file") + 1], "utf8");
    if (args[0] !== "bench" || !args.includes("--cache") || fs.readdirSync(".").length ||
        Buffer.byteLength(text) !== 8192 || !text.startsWith("# Sample inventory") ||
        process.env.BLOOD_KNOWLEDGE_URL || process.env.UNRELATED_SECRET) process.exit(2);
    const mode = args[1].split("/")[1];
    const phase = n => ({ result: { ok: true, inputTokens: 100 },
      usage: { inputTokens: 100 - n, cacheReadTokens: n, cacheWriteTokens: 0, outputTokens: 4 },
      observations: n ? [mode === "replay" ? "response_cache_hit_observed" : "prompt_cache_read_observed"] : [] });
    const pair = { cold: phase(0), warm: phase(mode === "unknown" ? 0 : 80), stablePrefix: true,
      suffixChanged: true, promptCacheKeyStable: true, statefulResponsesDisabled: true,
      freshProviderSessionState: true, payloadStructureStable: true, coldAlreadyWarm: mode === "warm" };
    console.log(JSON.stringify({ private: "NOT_FOR_LOGS", models: [{ cachePairs: [pair] }] }));
  `,
      { mode: 0o700 },
    );
    for (const kind of ["valid", "unknown", "replay", "warm"]) {
      const r = spawnSync(
        process.execPath,
        [join(import.meta.dirname, "omp-cache-benchmark.mjs"), "--live-omp", "fixture/" + kind],
        {
          cwd: home,
          encoding: "utf8",
          timeout: 15000,
          env: {
            HOME: home,
            TMPDIR: home,
            OMP_BIN: script,
            AGENT_BIN,
            BLOOD_WEB_BIN,
            UNRELATED_SECRET: "local",
          },
        },
      );
      assert.doesNotMatch(r.stdout + r.stderr, /NOT_FOR_LOGS/);
      if (kind === "valid") {
        assert.equal(r.status, 0, r.stderr);
        assert.equal(JSON.parse(r.stdout).fewerFreshTokens, 80);
      } else {
        assert.equal(r.status, 1);
        if (kind === "unknown") assert.equal(JSON.parse(r.stdout).verified, false);
        if (kind === "replay") assert.match(r.stderr, /Full response hit/);
        if (kind === "warm") assert.match(r.stderr, /independent cold/);
      }
    }
  },
);
