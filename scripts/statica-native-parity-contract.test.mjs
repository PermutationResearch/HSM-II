import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

const REPO = resolve(import.meta.dirname, "..");

function read(path) {
  return readFileSync(resolve(REPO, path), "utf8");
}

function assertIncludes(source, needles, label) {
  for (const needle of needles) {
    assert.match(
      source,
      new RegExp(needle.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")),
      `${label} missing ${needle}`,
    );
  }
}

test("Statica-native board runtime and dead-star routes are mounted and backed by schema", () => {
  const httpApi = read("src/company_os/http_api.rs");
  assertIncludes(
    httpApi,
    [".merge(families::radar_routes())", ".merge(runtime_daemons::router())"],
    "Company OS router",
  );
  const families = read("src/company_os/http_api/families.rs");
  const radar = families.match(
    /#\[cfg\(feature = "radars"\)\]\s+pub\(super\) fn radar_routes\(\)[^{]+\{([^}]+)\}/,
  );
  assert.ok(radar, "radars must have an enabled router");
  assertIncludes(
    radar[1],
    [".merge(os::board::router())", ".merge(os::dead_star::router())"],
    "radar routes",
  );

  const board = read("src/company_os/board.rs");
  assertIncludes(
    board,
    [
      "/api/company/companies/:company_id/board",
      "/api/company/companies/:company_id/board/columns",
      "/api/company/companies/:company_id/board/presence",
      "owner_persona",
      "checked_out_by",
    ],
    "board route",
  );

  const runtime = read("src/company_os/runtime_daemons.rs");
  assertIncludes(
    runtime,
    [
      "/api/company/companies/:company_id/runtime/daemons",
      "/api/company/companies/:company_id/runtime/daemons/register",
      "/api/company/companies/:company_id/runtime/daemons/:device_id/heartbeat",
      "/api/company/companies/:company_id/runtime/daemons/:device_id/deregister",
      "cli_inventory",
      "computed_status",
    ],
    "runtime daemon registry",
  );

  const daemon = read("src/bin/hsm_daemon.rs");
  // Presence-only daemon: registration + heartbeat survive; the poll/checkout/
  // note-posting execution lane is retired because it bypassed the governed
  // worker runtime. The contract now pins BOTH halves of that decision.
  assertIncludes(
    daemon,
    [
      "register_with_company_os",
      "send_heartbeat",
      "deregister",
      "presence_only",
      "execution_retired",
    ],
    "hsm_daemon presence lifecycle",
  );
  for (const retired of ["poll_once", "checkout_task", "post_stigmergic_note"]) {
    assert.doesNotMatch(
      daemon,
      new RegExp(`fn ${retired}\\b`),
      `hsm_daemon must not reintroduce retired execution lane function ${retired}`,
    );
  }

  const deadStar = read("src/company_os/dead_star.rs");
  assertIncludes(
    deadStar,
    [
      "/api/company/companies/:company_id/dead-star/contributors",
      "/api/company/companies/:company_id/dead-star/royalty-ledger",
      "compute_verdict",
      "dead_star_royalty_events",
    ],
    "dead-star route",
  );

  const migration = read("migrations/20260520120000__statica_runtime_and_dead_star.sql");
  assertIncludes(
    migration,
    [
      "CREATE TABLE IF NOT EXISTS runtime_daemons",
      "CREATE TABLE IF NOT EXISTS dead_star_contributors",
      "CREATE TABLE IF NOT EXISTS dead_star_royalty_events",
    ],
    "Statica parity migration",
  );
});

test("Company console API client keeps Statica hardening without depending on the submodule", () => {
  const client = read("web/company-console/app/api-adapter/client.ts");
  assertIncludes(
    client,
    [
      "MAX_JSON_RESPONSE_BYTES",
      "readLimitedText",
      "parseErrorBody",
      "X-Request-ID",
      "X-CSRF-Token",
      'credentials: "include"',
      "res.status === 204",
      "new TextDecoder()",
    ],
    "company console API client",
  );
});

test("Company console desktop keeps bounded local daemon bootstrap safeguards", () => {
  const desktop = read("web/company-console-desktop/src/main.ts");
  assertIncludes(
    desktop,
    [
      "MAX_HEALTH_RESPONSE_BYTES",
      "ALLOWED_LOCAL_HOSTS",
      "assertLocalHttpUrl",
      "responseTextLimited",
      "resolveListenPort",
      "assertPortFree",
      "HSM_CONSOLE_BIN",
      "--host",
      "127.0.0.1",
    ],
    "company console desktop bootstrap",
  );
});
