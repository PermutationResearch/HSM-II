import test from "node:test";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { resolve } from "node:path";

const REPO = resolve(import.meta.dirname, "..");

function read(path) {
  return readFileSync(resolve(REPO, path), "utf8");
}

test("endpoint telemetry docs define opt-in Windows macOS and Linux lanes", () => {
  const doc = read("docs/company-os/ENDPOINT_SECURITY_TELEMETRY.md");

  assert.match(doc, /opt-in/i);
  assert.match(doc, /not.*default.*dependency/i);
  ["Windows", "macOS", "Linux"].forEach((platform) => {
    assert.match(doc, new RegExp(platform), `missing ${platform} lane`);
  });
  ["Sysmon", "osquery", "Santa", "auditd", "Falco"].forEach((tool) => {
    assert.match(doc, new RegExp(tool, "i"), `missing ${tool} guidance`);
  });
  assert.match(doc, /runs\/security\/endpoint-telemetry-smoke\.json/);
});

test("posix endpoint telemetry smoke writes the shared evidence contract", () => {
  const dir = mkdtempSync(resolve(tmpdir(), "endpoint-telemetry-"));
  const output = resolve(dir, "endpoint-telemetry-smoke.json");

  try {
    execFileSync("bash", ["scripts/security-endpoint-telemetry-smoke.sh", "--output", output], {
      cwd: REPO,
      encoding: "utf8",
    });
    const evidence = JSON.parse(readFileSync(output, "utf8"));

    assert.equal(evidence.schema, "company-os.endpoint-telemetry-smoke.v1");
    assert.equal(typeof evidence.passed, "boolean");
    assert.equal(typeof evidence.generatedAt, "string");
    assert.ok(["darwin", "linux", "unsupported"].includes(evidence.platform.kind));
    assert.ok(Array.isArray(evidence.tools));
    assert.ok(evidence.tools.length >= 1);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("windows endpoint telemetry smoke is detect-only and uses the same contract", () => {
  const script = read("scripts/security-windows-endpoint-telemetry-smoke.ps1");

  assert.match(script, /company-os\.endpoint-telemetry-smoke\.v1/);
  assert.match(script, /Sysmon64/);
  assert.match(script, /osqueryi/);
  assert.match(script, /Get-Service/);
  assert.doesNotMatch(script, /Install-Service|New-Service|Start-Service|Set-Service/);
});
