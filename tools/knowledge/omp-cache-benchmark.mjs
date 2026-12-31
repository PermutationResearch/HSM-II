// Optional live test. Only a generated, byte-checked fixture may be submitted.
// Use the operator's normal OMP launcher, never export credentials or raw responses.
import { execFile } from "node:child_process";
import { mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { isAbsolute, join } from "node:path";
import { promisify } from "node:util";
import { serve } from "./server.mjs";

const run = promisify(execFile);
const { AGENT_BIN, BLOOD_WEB_BIN, OMP_BIN } = process.env;
const [, , flag, model] = process.argv;
if (
  flag !== "--live-omp" ||
  process.argv.length !== 4 ||
  !/^[a-z0-9_-]+\/[A-Za-z0-9._-]+$/.test(model) ||
  ![AGENT_BIN, BLOOD_WEB_BIN, OMP_BIN].every((p) => p && isAbsolute(p))
) {
  throw new Error(
    "Set absolute AGENT_BIN, BLOOD_WEB_BIN and OMP_BIN. Use --live-omp provider/model for two billable requests.",
  );
}
if (model.startsWith("openai-codex/"))
  throw new Error("OMP cannot isolate cache pairs for Codex WebSocket sessions.");

function metrics(phase) {
  const { usage, result, observations } = phase;
  if (!result?.ok || !usage || !Array.isArray(observations))
    throw new Error("Incomplete provider pair");
  if (observations.includes("response_cache_hit_observed"))
    throw new Error("Full response hit invalidates this comparison");
  const {
    inputTokens: fresh,
    cacheReadTokens: cached,
    cacheWriteTokens: writes,
    outputTokens: output,
  } = usage;
  if (
    ![fresh, cached, writes, output].every((x) => Number.isSafeInteger(x) && x >= 0) ||
    fresh + cached + writes !== result.inputTokens
  )
    throw new Error("Missing or inconsistent token counts");
  return {
    fresh,
    cached,
    writes,
    output,
    prompt: result.inputTokens,
    ttftMs: Number.isFinite(result.ttftMs) ? result.ttftMs : null,
    durationMs: Number.isFinite(result.durationMs) ? result.durationMs : null,
    estimatedCost: Number.isFinite(usage.cost) ? usage.cost : null,
  };
}

const base = realpathSync.native(mkdtempSync(join(tmpdir(), "knowledge-omp-pair-")));
const root = join(base, "fixture");
const work = join(base, "empty");
const controller = new AbortController();
let running;
try {
  mkdirSync(work);
  mkdirSync(join(root, ".git"), { recursive: true });
  mkdirSync(join(root, "llm"));
  const page = join(root, "llm/fixture.md");
  const route = "/guide/fixture";
  writeFileSync(join(root, "route-to-llm.json"), JSON.stringify({ [route]: "/llm/fixture.md" }));
  writeFileSync(page, "# Initial draft\n");
  const ready = Promise.withResolvers();
  const launches = [];
  running = serve(
    {
      root,
      docsRoot: root,
      routes: [route],
      watchChanges: true,
      webBin: BLOOD_WEB_BIN,
      signal: controller.signal,
      onCache: (e) => {
        if (e.kind === "startup") launches.push(e.pid);
      },
    },
    ready.resolve,
  );
  const url = await Promise.race([running, ready.promise]);
  const expected =
    (
      "# Sample inventory\n" +
      Array.from(
        { length: 200 },
        (_, i) => "Storage bin " + i + " contains only simulated paper folders.\n",
      ).join("")
    ).slice(0, 8191) + "\n";
  writeFileSync(page, expected);
  const { stdout } = await run(AGENT_BIN, ["knowledge", route], {
    cwd: root,
    timeout: 10000,
    env: { PATH: "/usr/bin:/bin", HOME: base, TMPDIR: base, BLOOD_KNOWLEDGE_URL: url },
  });
  if (stdout !== expected || launches.length !== 1)
    throw new Error("Unexpected local page or server restart");
  controller.abort();
  await running;
  const prefix = join(base, "fixture.md");
  writeFileSync(prefix, stdout, { mode: 0o600, flag: "wx" });
  const request = await run(
    OMP_BIN,
    [
      "bench",
      model,
      "--cache",
      "--cache-prefix-file",
      prefix,
      "--cache-prefix-bytes",
      "8192",
      "--cache-pairs",
      "1",
      "--cache-concurrency",
      "1",
      "--par",
      "1",
      "--max-tokens",
      "16",
      "--service-tier",
      "none",
      "--json",
    ],
    {
      cwd: work,
      timeout: 90000,
      env: {
        HOME: homedir(),
        PATH: "/usr/bin:/bin:/usr/sbin:/sbin",
        TMPDIR: base + "/",
        LANG: "en_US.UTF-8",
        NO_COLOR: "1",
        GIT_CONFIG_GLOBAL: "/dev/null",
        GIT_CONFIG_NOSYSTEM: "1",
      },
    },
  ).catch(() => {
    throw new Error("OMP cache pair failed. No raw provider output retained.");
  });
  let pair;
  try {
    pair = JSON.parse(request.stdout).models[0].cachePairs[0];
  } catch {
    throw new Error("Unexpected OMP cache report");
  }
  if (
    !pair?.stablePrefix ||
    !pair.suffixChanged ||
    !pair.promptCacheKeyStable ||
    !pair.statefulResponsesDisabled ||
    !pair.freshProviderSessionState ||
    pair.payloadStructureStable !== true ||
    pair.coldAlreadyWarm
  )
    throw new Error("OMP could not establish an independent cold/warm pair");
  const cold = metrics(pair.cold);
  const warm = metrics(pair.warm);
  const verified =
    cold.cached === 0 &&
    warm.cached > 0 &&
    cold.prompt === warm.prompt &&
    pair.warm.observations.includes("prompt_cache_read_observed");
  console.log(
    JSON.stringify({
      model,
      fixtureBytes: Buffer.byteLength(stdout),
      launches: launches.length,
      verified,
      cold,
      warm,
      fewerFreshTokens: verified ? cold.fresh - warm.fresh : null,
    }),
  );
  if (!verified) process.exitCode = 1;
} finally {
  controller.abort();
  try {
    await running;
  } finally {
    rmSync(base, { recursive: true, force: true });
  }
}
