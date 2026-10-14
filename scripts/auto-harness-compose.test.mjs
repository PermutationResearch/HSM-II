import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { copyFileSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

const source = new URL("../external_integrations/auto-harness-hsm/docker-compose.yml", import.meta.url);

test("auto-harness Compose config works before a local .env is created", (t) => {
  const directory = mkdtempSync(join(tmpdir(), "auto-harness-compose-"));
  t.after(() => rmSync(directory, { recursive: true, force: true }));
  const manifest = join(directory, "docker-compose.yml");
  copyFileSync(source, manifest);
  const result = spawnSync("docker", ["compose", "-p", "papercut-fixture", "-f", manifest, "config", "--format", "json"], { encoding: "utf8" });
  assert.equal(result.status, 0, result.stderr);
  const config = JSON.parse(result.stdout);
  assert.equal(config.services.autoeval.environment.TAU2_DATA_DIR, "/tau2_data");
  // A supplied env file must continue to supply runtime values.
  writeFileSync(join(directory, ".env"), "PAPERCUT_FIXTURE_VALUE=provided\n");
  const configured = spawnSync("docker", ["compose", "-p", "papercut-fixture", "-f", manifest, "config", "--format", "json"], { encoding: "utf8" });
  assert.equal(configured.status, 0, configured.stderr);
  assert.equal(JSON.parse(configured.stdout).services.autoeval.environment.PAPERCUT_FIXTURE_VALUE, "provided");
});
