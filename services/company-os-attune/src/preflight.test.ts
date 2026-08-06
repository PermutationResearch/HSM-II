import assert from "node:assert/strict";
import { test } from "node:test";
import { CompanyOsReadBridge, type BridgeConfig } from "./bridge.js";
import { companyIdCheck, formatReport, listCompanyIds, nodeVersionCheck, preflight } from "./preflight.js";

const COMPANY = "11111111-1111-1111-1111-111111111111";

function config(overrides: Partial<BridgeConfig> = {}): BridgeConfig {
  return { apiBase: "http://127.0.0.1:3847", defaultCompanyId: COMPANY, ...overrides };
}

/** Answers each allowlisted path with a supplied status/body, so failures can be staged. */
function fakeApi(handler: (path: string) => { status: number; body: unknown }) {
  return (async (input: string | URL) => {
    const { status, body } = handler(new URL(String(input)).pathname);
    return new Response(JSON.stringify(body), { status });
  }) as unknown as typeof fetch;
}

test("node version check rejects runtimes without global fetch/WebSocket", () => {
  assert.equal(nodeVersionCheck("22.16.0").ok, true);
  assert.equal(nodeVersionCheck("24.0.1").ok, true);
  const old = nodeVersionCheck("18.19.0");
  assert.equal(old.ok, false);
  assert.match(old.remedy ?? "", /Node 22\+/);
});

test("an unset company id fails with an actionable remedy", () => {
  const check = companyIdCheck(config({ defaultCompanyId: undefined }));
  assert.equal(check.ok, false);
  assert.match(check.remedy ?? "", /HSM_COMPANY_ID/);
});

test("a healthy API that serves reads passes", async () => {
  const bridge = new CompanyOsReadBridge(
    config(),
    fakeApi(() => ({ status: 200, body: { tasks: [{ id: "t1" }] } })),
  );
  const report = await preflight(bridge, config());
  assert.equal(report.ok, true, formatReport(report));
});

test("an unreachable API is reported as unreachable, not as a bad read", async () => {
  const bridge = new CompanyOsReadBridge(config(), (async () => {
    throw new TypeError("fetch failed");
  }) as unknown as typeof fetch);
  const report = await preflight(bridge, config());
  assert.equal(report.ok, false);
  const api = report.checks.find((check) => check.name === "api");
  assert.equal(api?.ok, false);
  assert.match(api?.remedy ?? "", /hsm_console/);
});

// The exact shape of the outage that produced a blank board: /health is green because it
// touches no table, while every real read 500s with a grant error from a stale binary.
test("health-green-but-reads-denied is diagnosed as a stale Company OS binary", async () => {
  const bridge = new CompanyOsReadBridge(
    config(),
    fakeApi((path) =>
      path.endsWith("/health")
        ? { status: 200, body: { ok: true } }
        : { status: 500, body: { error: "error returned from database: permission denied for table tasks" } },
    ),
  );
  const report = await preflight(bridge, config());
  assert.equal(report.ok, false);
  const read = report.checks.find((check) => check.name === "read");
  assert.equal(read?.ok, false);
  assert.match(read?.remedy ?? "", /older than the database's role separation/);
  assert.match(read?.remedy ?? "", /cargo build --bin hsm_console/);
});

test("a non-permission read failure does not claim the binary is stale", async () => {
  const bridge = new CompanyOsReadBridge(
    config(),
    fakeApi((path) =>
      path.endsWith("/health") ? { status: 200, body: { ok: true } } : { status: 404, body: { error: "no such company" } },
    ),
  );
  const report = await preflight(bridge, config());
  const read = report.checks.find((check) => check.name === "read");
  assert.equal(read?.ok, false);
  assert.doesNotMatch(read?.remedy ?? "", /role separation/);
  assert.match(read?.remedy ?? "", /company id exists/);
});

test("the rendered report shows every check and only failing remedies", async () => {
  const bridge = new CompanyOsReadBridge(config(), (async () => {
    throw new TypeError("fetch failed");
  }) as unknown as typeof fetch);
  const rendered = formatReport(await preflight(bridge, config()));
  assert.match(rendered, /ok {2}\s+node/);
  assert.match(rendered, /FAIL api/);
  assert.equal(rendered.match(/underlying error/g)?.length, 1);
});

test("a reachable API is reported as reachable, not merely by the absence of a failure", async () => {
  const bridge = new CompanyOsReadBridge(
    config({ defaultCompanyId: undefined }),
    fakeApi(() => ({ status: 200, body: { ok: true } })),
  );
  const report = await preflight(bridge, config({ defaultCompanyId: undefined }));
  const api = report.checks.find((check) => check.name === "api");
  assert.equal(api?.ok, true);
  assert.match(api?.detail ?? "", /reachable/);
  // ...and the read is skipped rather than reported as a spurious failure cause.
  const read = report.checks.find((check) => check.name === "read");
  assert.match(read?.detail ?? "", /no company id/);
});

test("an unreachable API does not also emit a redundant read failure", async () => {
  const bridge = new CompanyOsReadBridge(config(), (async () => {
    throw new TypeError("fetch failed");
  }) as unknown as typeof fetch);
  const report = await preflight(bridge, config());
  assert.equal(report.checks.filter((check) => !check.ok).length, 1);
});

test("company ids are listed for a first run, and never throw", async () => {
  const ok = new CompanyOsReadBridge(
    config(),
    fakeApi(() => ({ status: 200, body: { companies: [{ id: "c1", name: "alpha" }, { id: "c2", slug: "beta" }] } })),
  );
  assert.deepEqual(await listCompanyIds(ok), [
    { id: "c1", name: "alpha" },
    { id: "c2", name: "beta" },
  ]);

  const broken = new CompanyOsReadBridge(config(), (async () => {
    throw new TypeError("fetch failed");
  }) as unknown as typeof fetch);
  assert.deepEqual(await listCompanyIds(broken), []);
});
