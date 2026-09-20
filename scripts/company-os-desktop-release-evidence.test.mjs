import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

import { buildSbom } from "./company-os-desktop-sbom.mjs";
import { buildDesktopReleaseManifest } from "./company-os-desktop-release-manifest.mjs";

function writeJson(path, value) { writeFileSync(path, `${JSON.stringify(value, null, 2)}\n`); }

test("SBOM inventories sorted Cargo components and exact app files", () => {
  const root = mkdtempSync(join(tmpdir(), "company-os-sbom-"));
  const app = join(root, "Company OS.app");
  mkdirSync(join(app, "Contents", "MacOS"), { recursive: true });
  writeFileSync(join(app, "Contents", "MacOS", "company-os-desktop"), "binary");
  const metadata = join(root, "metadata.json");
  writeJson(metadata, { packages: [
    { name: "z-last", version: "2.0.0", license: "MIT" },
    { name: "a-first", version: "1.0.0", license: "Apache-2.0" },
  ] });
  const sbom = buildSbom({ app, version: "0.2.1", metadata, timestamp: "2026-09-20T00:00:00.000Z" });
  const second = buildSbom({ app, version: "0.2.1", metadata, timestamp: "2026-09-20T00:00:00.000Z" });
  assert.equal(sbom.bomFormat, "CycloneDX");
  assert.equal(sbom.specVersion, "1.5");
  assert.deepEqual(sbom.components.map((component) => component.name), ["a-first", "z-last"]);
  assert.equal(sbom.components[0].licenses[0].expression, "Apache-2.0");
  const files = JSON.parse(sbom.properties.find((property) => property.name === "hsm:app-files").value);
  assert.equal(files[0].path, "Contents/MacOS/company-os-desktop");
  assert.match(files[0].sha256, /^[0-9a-f]{64}$/);
  assert.deepEqual(second, sbom, "the same frozen inputs must produce byte-stable SBOM data");
  assert.match(sbom.serialNumber, /^urn:uuid:[0-9a-f-]{36}$/);
});

test("release manifest binds candidate, lifecycle, SBOM, and source to one DMG", () => {
  const root = mkdtempSync(join(tmpdir(), "company-os-release-manifest-"));
  const digest = "a".repeat(64);
  const candidate = join(root, "candidate.json");
  const lifecycle = join(root, "lifecycle.json");
  const sbom = join(root, "sbom.json");
  const source = join(root, "source.json");
  writeJson(candidate, {
    schema: "hsm.company_os.desktop_arm64_release_candidate.v1", ok: true,
    version: "0.2.1", platform: "macos-arm64", team_id: "TEAM123456",
    verified_at: "2026-09-20T00:00:00Z",
    artifacts: { dmg: { file: "Company-OS.dmg", sha256: digest, size_bytes: 7 }, tarball: { file: "app.tar.gz", sha256: "b".repeat(64), size_bytes: 8 } },
  });
  writeJson(lifecycle, {
    schema: "hsm.company_os.desktop_lifecycle_evidence.v1", status: "passed", candidateId: "rc1",
    candidate: { sha256: digest },
    phases: ["clean_install", "launch", "guided_first_run", "proof_receipt", "restart", "provider_failure", "provider_recovery", "upgrade", "rollback", "uninstall", "purge_uninstall"].map((name) => ({
      name,
      status: "passed",
      ...(name === "upgrade" ? { details: { version: "0.2.1" } } : {}),
      ...(name === "rollback" ? { details: { version: "0.2.0" } } : {}),
    })),
  });
  writeJson(sbom, { bomFormat: "CycloneDX", specVersion: "1.5" });
  writeJson(source, {
    schema: "hsm.company_os.release_manifest.v1",
    source: {
      tree_digest: `sha256:${"c".repeat(64)}`,
      root: { commit: "1".repeat(40) },
      desktop: { commit: "2".repeat(40) },
    },
    contracts: {
      cargo_locks: {
        root: { path: "Cargo.lock", sha256: `sha256:${"3".repeat(64)}` },
        desktop: { path: "external/company-os-desktop/Cargo.lock", sha256: `sha256:${"4".repeat(64)}` },
      },
    },
  });
  const manifest = buildDesktopReleaseManifest({ candidate_evidence: candidate, lifecycle, sbom, source_manifest: source });
  assert.equal(manifest.status, "verified-not-published");
  assert.equal(manifest.createdAt, "2026-09-20T00:00:00Z");
  assert.equal(manifest.minimumMacOS, "11.0");
  assert.equal(manifest.rollback.predecessorVersion, "0.2.0");
  assert.equal(manifest.artifacts.dmg.sha256, digest);
  assert.equal(manifest.publication.published, false);
  assert.match(manifest.evidence.sbom.sha256, /^[0-9a-f]{64}$/);

  const wrong = JSON.parse(readFileSync(lifecycle, "utf8"));
  wrong.candidate.sha256 = "d".repeat(64);
  writeJson(lifecycle, wrong);
  assert.throws(
    () => buildDesktopReleaseManifest({ candidate_evidence: candidate, lifecycle, sbom, source_manifest: source }),
    /different DMG/,
  );
});
