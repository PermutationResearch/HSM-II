import "./register-tsconfig-paths.mjs";
import assert from "node:assert/strict";
import test from "node:test";
const { parseSentinelReputation } = await import("../app/lib/sentinel-reputation.ts");
const payload = { combinedScore: 40, confidence: 0.8, evidenceStatus: "established", modelVersion: "v1", reasonCodes: [] };
test("missing, malformed and HTTP failures require review", () => {
  for (const value of [null, {}, { score: 1 }, { ...payload, combinedScore: 101 }, { ...payload, confidence: NaN }, { ...payload, evidenceStatus: "unknown" }]) {
    assert.equal(parseSentinelReputation(value).route, "review");
    assert.equal(parseSentinelReputation(value).available, false);
  }
  assert.equal(parseSentinelReputation(payload, false).route, "review");
});
test("confidence never substitutes for a score and immature identities require review", () => {
  for (const evidenceStatus of ["cold_start", "thin_file", "developing"]) assert.equal(parseSentinelReputation({ ...payload, evidenceStatus }).route, "review");
  assert.equal(parseSentinelReputation({ ...payload, confidence: 0.59 }).route, "review");
});
test("native score thresholds match evidence-aware Rust routing", () => {
  assert.equal(parseSentinelReputation(payload).route, "ready");
  assert.equal(parseSentinelReputation({ ...payload, combinedScore: -25 }).route, "approval");
  assert.equal(parseSentinelReputation({ ...payload, combinedScore: -60 }).verdict, "blocked");
  assert.equal(parseSentinelReputation({ ...payload, combinedScore: -60, evidenceStatus: "cold_start" }).route, "review");
});

test("server adapter uses native authenticated endpoint and requires credentials", async () => {
  const { readFile, mkdtemp, writeFile, rm } = await import("node:fs/promises");
  const { tmpdir } = await import("node:os");
  const { pathToFileURL } = await import("node:url");
  const { join } = await import("node:path");
  const directory = await mkdtemp(join(tmpdir(), "sentinel-adapter-test-"));
  const envBefore = { key: process.env.HSM_REPUTATION_API_KEY, url: process.env.HSM_REPUTATION_API_URL };
  try {
    const source = await readFile(new URL("../app/lib/sentinel-reputation-server.ts", import.meta.url), "utf8");
    assert.match(source, /import "server-only"/);
    const modulePath = join(directory, "adapter.ts");
    await writeFile(modulePath, source.replace('import "server-only";', ""));
    const { sentinelReputationRequest } = await import(pathToFileURL(modulePath).href);
    delete process.env.HSM_REPUTATION_API_KEY;
    assert.throws(() => sentinelReputationRequest("company:c:agent:a"), /not configured/);
    process.env.HSM_REPUTATION_API_KEY = "test-key";
    process.env.HSM_REPUTATION_API_URL = "https://sentinel.example/";
    const request = sentinelReputationRequest("company:c:agent:a/b");
    assert.equal(request.headers["x-api-key"], "test-key");
    assert.equal(new URL(request.url).pathname, "/api/sentinel/reputation");
    assert.equal(new URL(request.url).searchParams.get("query"), "company:c:agent:a/b");
  } finally {
    for (const [key, value] of [["HSM_REPUTATION_API_KEY", envBefore.key], ["HSM_REPUTATION_API_URL", envBefore.url]]) {
      if (value === undefined) delete process.env[key]; else process.env[key] = value;
    }
    await rm(directory, { recursive: true, force: true });
  }
});
