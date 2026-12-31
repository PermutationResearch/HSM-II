// Only callers that independently verify generated fixture bytes may run this billable probe.
import { execFile } from "node:child_process";
import { writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import { promisify } from "node:util";

const run = promisify(execFile);
function check(ok, why) {
  if (!ok) throw Error(why);
}
function counters(phase) {
  const { usage, result, observations } = phase;
  check(result?.ok && usage && Array.isArray(observations), "Provider usage unavailable");
  const {
    inputTokens: fresh,
    cacheReadTokens: cached,
    cacheWriteTokens: writes,
    outputTokens: output,
  } = usage;
  check(
    [fresh, cached, writes, output].every((n) => Number.isSafeInteger(n) && n >= 0) &&
      fresh + cached + writes === result.inputTokens,
    "Inconsistent counts",
  );
  check(
    !observations.includes("response_cache_hit_observed") &&
      (!cached || observations.includes("prompt_cache_read_observed")),
    "Unverified prefix read",
  );
  return {
    fresh,
    cached,
    writes,
    output,
    input: result.inputTokens,
    ttftMs: result.ttftMs,
    durationMs: result.durationMs,
    estimatedCost: usage.cost,
  };
}

export async function bench(text, { home, empty, model, env, OMP_BIN }) {
  check(Buffer.byteLength(text) === 8192, "Unexpected benchmark prefix length");
  const file = join(home, "prefix.txt");
  writeFileSync(file, text, { mode: 0o600 });
  const start = performance.now();
  const request = await run(
    OMP_BIN,
    [
      "bench",
      model,
      "--cache",
      "--cache-prefix-file",
      file,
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
      cwd: empty,
      env: {
        PATH: "/usr/bin:/bin:/usr/sbin:/sbin",
        TMPDIR: env.TMPDIR,
        LANG: "en_US.UTF-8",
        NO_COLOR: "1",
        GIT_CONFIG_GLOBAL: "/dev/null",
        GIT_CONFIG_NOSYSTEM: "1",
        HOME: process.env.OMP_ACCOUNT_HOME || homedir(),
      },
      timeout: 90000,
    },
  ).catch((e) => ({ stdout: e.stdout }));
  let pair;
  try {
    pair = JSON.parse(request.stdout).models[0].cachePairs[0];
  } catch {
    throw Error("OMP did not produce a pair");
  }
  if (!pair?.cold?.result?.ok || !pair?.warm?.result?.ok) {
    const reason = [pair?.cold, pair?.warm].some((p) =>
      /balance|insufficient funds/i.test(p?.result?.error || ""),
    )
      ? "balance"
      : "unavailable";
    throw Error("Provider pair failed: " + reason);
  }
  check(
    pair.stablePrefix &&
      pair.suffixChanged &&
      pair.promptCacheKeyStable &&
      pair.statefulResponsesDisabled &&
      pair.freshProviderSessionState &&
      pair.payloadStructureStable,
    "Uncontrolled pair",
  );
  return {
    first: counters(pair.cold),
    calibration: counters(pair.warm),
    pairWallMs: Math.round(performance.now() - start),
  };
}
